//! Branch management and atomic stock transfers.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Path, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
pub struct Branch {
    id: i64,
    code: String,
    name: String,
    address: Option<String>,
    active: bool,
    created_at: String,
}
#[derive(Deserialize)]
pub struct NewBranch {
    code: String,
    name: String,
    address: Option<String>,
}
pub async fn list(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<Branch>>> {
    let rows = sqlx::query_as::<_, Branch>(
        "SELECT b.id, b.code, b.name, b.address, b.active, b.created_at FROM branches b
         WHERE b.business_id=$3 AND ($1 IN ('business_owner','administrator','admin')
            OR EXISTS (SELECT 1 FROM user_branch_memberships m WHERE m.user_id=$2 AND m.branch_id=b.id AND m.business_id=$3)
            OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=b.id AND u.business_id=$3))
         ORDER BY b.id"
    ).bind(me.role.as_str()).bind(me.id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}
pub async fn create(
    State(db): State<Db>, Extension(me): Extension<AuthUser>, Json(req): Json<NewBranch>
) -> Result<Json<Branch>> {
    let code = req.code.trim().to_uppercase();
    let name = req.name.trim();
    if code.is_empty() || code.len() > 24 || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::BadRequest("branch code must be 1–24 letters, numbers or hyphens".into()));
    }
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AppError::BadRequest("branch name is required (maximum 100 characters)".into()));
    }
    let mut tx = db.begin().await?;
    let row = sqlx::query_as::<_, Branch>(
        "INSERT INTO branches (code,name,address,business_id) VALUES ($1,$2,$3,$4) RETURNING id,code,name,address,active,created_at"
    ) .bind(code).bind(name).bind(req.address.as_deref().map(str::trim).filter(|s| !s.is_empty())).bind(me.business_id)
     .fetch_one(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "branch.create", "branch", Some(row.id),
        json!({"code": row.code, "name": row.name})).await?;
    tx.commit().await?;
    Ok(Json(row))
}
#[derive(Serialize, FromRow)]
pub struct BranchStock {
    product_id: i64,
    sku: String,
    name: String,
    reorder_level: i64,
    on_hand: i64,
}
pub async fn stock(State(db): State<Db>, Extension(me): Extension<AuthUser>, Path(id): Path<i64>) -> Result<Json<Vec<BranchStock>>> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)")
        .bind(id).bind(me.business_id).fetch_one(&db).await?;
    if !exists { return Err(AppError::NotFound("branch not found".into())); }
    crate::auth::ensure_branch_access(&mut *db.acquire().await?, &me, id).await?;
    let rows = sqlx::query_as::<_, BranchStock>(
        "SELECT p.id AS product_id,p.sku,p.name,p.reorder_level,COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
         FROM products p LEFT JOIN stock_balances m ON m.product_id=p.id AND m.branch_id=$1 AND m.business_id=$2
         WHERE p.active AND p.business_id=$2 GROUP BY p.id ORDER BY p.name"
    ).bind(id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}
#[derive(Deserialize)]
pub struct TransferRequest {
    from_branch_id: i64,
    to_branch_id: i64,
    product_id: i64,
    qty: i64,
    note: Option<String>,
}
#[derive(Serialize)]
pub struct TransferResult {
    id: i64,
    from_branch_id: i64,
    to_branch_id: i64,
    product_id: i64,
    qty: i64,
    created_at: String,
}
pub async fn transfer(
    State(db): State<Db>, Extension(me): Extension<AuthUser>, idem: crate::idempotency::Key, Json(req): Json<TransferRequest>
) -> Result<Json<TransferResult>> {
    if req.from_branch_id == req.to_branch_id {
        return Err(AppError::BadRequest("choose two different branches".into()));
    }
    if req.qty <= 0 { return Err(AppError::BadRequest("transfer quantity must be greater than zero".into())); }
    crate::masters::check_len("note", req.note.as_deref(), 500)?;
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    crate::auth::ensure_branch_access(&mut *tx, &me, req.from_branch_id).await?;
    crate::auth::ensure_branch_access(&mut *tx, &me, req.to_branch_id).await?;
    let branches: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM branches WHERE id = ANY($1) AND active AND business_id=$2"
    ).bind(vec![req.from_branch_id, req.to_branch_id]).bind(me.business_id).fetch_one(&mut *tx).await?;
    if branches != 2 { return Err(AppError::BadRequest("both branches must exist and be active".into())); }
    sqlx::query("SELECT id FROM products WHERE id=$1 AND active AND business_id=$2 FOR UPDATE")
        .bind(req.product_id).bind(me.business_id).fetch_optional(&mut *tx).await?
        .ok_or_else(|| AppError::NotFound("product not found".into()))?;
    let on_hand: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT qty FROM stock_balances WHERE product_id=$1 AND branch_id=$2 AND business_id=$3),0)"
    ).bind(req.product_id).bind(req.from_branch_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    if on_hand < req.qty {
        return Err(AppError::Conflict(format!("not enough stock at source branch (available: {on_hand})")));
    }
    let transfer_id: i64 = sqlx::query_scalar(
        "INSERT INTO stock_transfers (from_branch_id,to_branch_id,note,created_by,business_id) VALUES ($1,$2,$3,$4,$5) RETURNING id"
    ).bind(req.from_branch_id).bind(req.to_branch_id)
     .bind(req.note.as_deref().map(str::trim).filter(|s| !s.is_empty()))
     .bind(me.id).bind(me.business_id).fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO stock_movements (product_id,branch_id,qty,kind,ref_id,note,business_id) VALUES ($1,$2,$3,'transfer_out',$4,$5,$6)")
        .bind(req.product_id) .bind(req.from_branch_id).bind(-req.qty).bind(transfer_id).bind(&req.note).bind(me.business_id)
        .execute(&mut *tx).await?;
    sqlx::query("INSERT INTO stock_movements (product_id,branch_id,qty,kind,ref_id,note,business_id) VALUES ($1,$2,$3,'transfer_in',$4,$5,$6)")
        .bind(req.product_id) .bind(req.to_branch_id).bind(req.qty).bind(transfer_id).bind(&req.note).bind(me.business_id)
        .execute(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "stock.transfer", "stock_transfer", Some(transfer_id),
        json!({"product_id": req.product_id, "qty": req.qty, "from_branch_id": req.from_branch_id,
               "to_branch_id": req.to_branch_id})).await?;
    let created_at: String = sqlx::query_scalar("SELECT created_at FROM stock_transfers WHERE id=$1 AND business_id=$2")
        .bind(transfer_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(TransferResult { id: transfer_id, from_branch_id: req.from_branch_id,
        to_branch_id: req.to_branch_id, product_id: req.product_id, qty: req.qty, created_at }))
}
#[derive(Serialize, FromRow)]
pub struct TransferRow {
    id: i64,
    from_branch: String,
    to_branch: String,
    product: String,
    sku: String,
    qty: i64,
    note: Option<String>,
    created_at: String,
}
pub async fn transfers(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<TransferRow>>> {
    let rows = sqlx::query_as::<_, TransferRow>(
        "SELECT t.id,f.name AS from_branch,b.name AS to_branch,p.name AS product,p.sku,
                ABS(m.qty)::BIGINT AS qty,t.note,t.created_at
         FROM stock_transfers t JOIN branches f ON f.id=t.from_branch_id
         JOIN branches b ON b.id=t.to_branch_id
         JOIN stock_movements m ON m.ref_id=t.id AND m.kind='transfer_out'
         JOIN products p ON p.id=m.product_id
         WHERE t.business_id=$3 AND f.business_id=$3 AND b.business_id=$3 AND p.business_id=$3
           AND ($1 IN ('business_owner','administrator','admin')
            OR (EXISTS (SELECT 1 FROM user_branch_memberships x WHERE x.user_id=$2 AND x.branch_id=t.from_branch_id AND x.business_id=$3)
                AND EXISTS (SELECT 1 FROM user_branch_memberships y WHERE y.user_id=$2 AND y.branch_id=t.to_branch_id AND y.business_id=$3))
            OR (EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=t.from_branch_id AND u.business_id=$3)
                AND EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=t.to_branch_id AND u.business_id=$3)))
         ORDER BY t.id DESC LIMIT 100"
    ).bind(me.role.as_str()).bind(me.id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}
