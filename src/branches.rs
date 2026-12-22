//! Shop branches: each has its own stock; every user works in one branch.
use crate::{
    audit,
    auth::AuthUser,
    db::Db,
    error::{AppError, Result},
};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
pub struct Branch {
    id: i64,
    name: String,
    address: Option<String>,
    active: bool,
}

pub async fn list(State(db): State<Db>) -> Result<Json<Vec<Branch>>> {
    let rows = sqlx::query_as("SELECT id, name, address, active FROM branches ORDER BY id")
        .fetch_all(&db)
        .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct Save {
    name: String,
    address: Option<String>,
    #[serde(default = "yes")]
    active: bool,
}
fn yes() -> bool {
    true
}
fn clean_name(n: &str) -> Result<&str> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 80 {
        return Err(AppError::BadRequest(
            "branch name must be 1 to 80 characters".into(),
        ));
    }
    Ok(n)
}

pub async fn create(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(b): Json<Save>,
) -> Result<Json<Branch>> {
    let name = clean_name(&b.name)?;
    let mut tx = db.begin().await?;
    let row: Branch = sqlx::query_as(
        "INSERT INTO branches (name, address) VALUES ($1,$2) ON CONFLICT (name) DO NOTHING RETURNING id, name, address, active")
        .bind(name).bind(&b.address).fetch_optional(&mut *tx).await?
        .ok_or_else(|| AppError::Conflict("a branch with that name already exists".into()))?;
    audit::log(
        &mut tx,
        Some(&me),
        "branch.create",
        "branch",
        Some(row.id),
        json!({"name": name}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn update(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(b): Json<Save>,
) -> Result<Json<Branch>> {
    let name = clean_name(&b.name)?;
    let mut tx = db.begin().await?;
    // Blocks transfers into, and staff moves to, this branch while we check it is empty.
    sqlx::query("SELECT id FROM branches WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("branch not found".into()))?;
    if !b.active {
        let in_use: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM users WHERE branch_id=$1 AND active) \
             OR EXISTS (SELECT 1 FROM stock_movements WHERE branch_id=$1 GROUP BY product_id HAVING SUM(qty) <> 0) \
             OR EXISTS (SELECT 1 FROM purchase_orders WHERE branch_id=$1 AND status='open')")
            .bind(id).fetch_one(&mut *tx).await?;
        if in_use {
            return Err(AppError::Conflict(
                "move its staff and stock, and receive its open orders, before closing this branch"
                    .into(),
            ));
        }
    }
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM branches WHERE name=$1 AND id<>$2)")
            .bind(name)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if taken {
        return Err(AppError::Conflict(
            "a branch with that name already exists".into(),
        ));
    }
    let row: Branch = sqlx::query_as(
        "UPDATE branches SET name=$1, address=$2, active=$3 WHERE id=$4 RETURNING id, name, address, active")
        .bind(name).bind(&b.address).bind(b.active).bind(id).fetch_one(&mut *tx).await?;
    audit::log(
        &mut tx,
        Some(&me),
        "branch.update",
        "branch",
        Some(id),
        json!({"name": name, "active": b.active}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}

async fn require_open(tx: &mut sqlx::PgConnection, id: i64) -> Result<()> {
    sqlx::query("SELECT id FROM branches WHERE id=$1 AND active FOR SHARE")
        .bind(id)
        .fetch_optional(tx)
        .await?
        .ok_or_else(|| AppError::BadRequest("choose an open branch".into()))?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Assign {
    branch_id: i64,
}

pub async fn assign_user(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(uid): Path<i64>,
    Json(a): Json<Assign>,
) -> Result<Json<Value>> {
    let mut tx = db.begin().await?;
    require_open(&mut tx, a.branch_id).await?;
    let open_till: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM cash_sessions WHERE user_id=$1 AND closed_at IS NULL)",
    )
    .bind(uid)
    .fetch_one(&mut *tx)
    .await?;
    if open_till {
        return Err(AppError::Conflict(
            "close this user's till before moving them".into(),
        ));
    }
    let n = sqlx::query("UPDATE users SET branch_id=$1 WHERE id=$2")
        .bind(a.branch_id)
        .bind(uid)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("user not found".into()));
    }
    audit::log(
        &mut tx,
        Some(&me),
        "user.branch",
        "user",
        Some(uid),
        json!({"branch_id": a.branch_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Transfer {
    product_id: i64,
    to_branch: i64,
    qty: i64,
}

/// Moves stock from the signed-in user's branch to another one.
pub async fn transfer(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(t): Json<Transfer>,
) -> Result<Json<Value>> {
    if t.qty <= 0 || t.to_branch == me.branch_id {
        return Err(AppError::BadRequest(
            "enter a quantity above 0 and a different branch".into(),
        ));
    }
    let mut tx = db.begin().await?;
    require_open(&mut tx, t.to_branch).await?;
    sqlx::query("SELECT id FROM products WHERE id=$1 FOR UPDATE")
        .bind(t.product_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("product not found".into()))?;
    let on_hand: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(qty),0)::BIGINT FROM stock_movements WHERE product_id=$1 AND branch_id=$2")
        .bind(t.product_id).bind(me.branch_id).fetch_one(&mut *tx).await?;
    if on_hand < t.qty {
        return Err(AppError::Conflict(format!(
            "only {on_hand} available in your branch"
        )));
    }
    for (branch, qty) in [(me.branch_id, -t.qty), (t.to_branch, t.qty)] {
        sqlx::query("INSERT INTO stock_movements (product_id, qty, kind, branch_id) VALUES ($1,$2,'transfer',$3)")
            .bind(t.product_id).bind(qty).bind(branch).execute(&mut *tx).await?;
    }
    audit::log(
        &mut tx,
        Some(&me),
        "stock.transfer",
        "product",
        Some(t.product_id),
        json!({"qty": t.qty, "from": me.branch_id, "to": t.to_branch}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}
