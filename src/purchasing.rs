//! Purchasing: purchase orders; receiving a PO books stock in.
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
use serde_json::json;
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct NewPo {
    supplier_id: i64,
    lines: Vec<NewPoLine>,
}
#[derive(Deserialize)]
pub struct NewPoLine {
    product_id: i64,
    qty: i64,
    unit_cost_cents: i64,
}

#[derive(Serialize, FromRow)]
pub struct Po {
    id: i64,
    supplier_id: i64,
    status: String,
    created_at: String,
    received_at: Option<String>,
}
#[derive(Serialize, FromRow)]
pub struct PoLine {
    id: i64,
    po_id: i64,
    product_id: i64,
    qty: i64,
    unit_cost_cents: i64,
}
#[derive(Serialize)]
pub struct PoDetail {
    #[serde(flatten)]
    po: Po,
    lines: Vec<PoLine>,
    total_cents: i64,
}

async fn load(db: impl sqlx::PgExecutor<'_> + Copy, id: i64) -> Result<PoDetail> {
    let po = sqlx::query_as::<_, Po>(
        "SELECT id,supplier_id,status,created_at,received_at FROM purchase_orders WHERE id=$1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    let lines = sqlx::query_as::<_, PoLine>(
        "SELECT id,po_id,product_id,qty,unit_cost_cents FROM purchase_order_lines WHERE po_id=$1",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    let total_cents = lines.iter().map(|l| l.qty * l.unit_cost_cents).sum();
    Ok(PoDetail {
        po,
        lines,
        total_cents,
    })
}

pub async fn create(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(req): Json<NewPo>,
) -> Result<Json<PoDetail>> {
    if req.lines.is_empty() {
        return Err(AppError::BadRequest(
            "a purchase order needs at least one line".into(),
        ));
    }
    if req
        .lines
        .iter()
        .any(|l| l.qty <= 0 || l.unit_cost_cents < 0)
    {
        return Err(AppError::BadRequest("qty must be > 0 and cost >= 0".into()));
    }
    let mut tx = db.begin().await?;
    let id: i64 =
        sqlx::query_scalar("INSERT INTO purchase_orders (supplier_id) VALUES ($1) RETURNING id")
            .bind(req.supplier_id)
            .fetch_one(&mut *tx)
            .await?;
    for l in &req.lines {
        sqlx::query("INSERT INTO purchase_order_lines (po_id, product_id, qty, unit_cost_cents) VALUES ($1,$2,$3,$4)")
            .bind(id).bind(l.product_id).bind(l.qty).bind(l.unit_cost_cents)
            .execute(&mut *tx).await?;
    }
    let total: i64 = req.lines.iter().map(|l| l.qty * l.unit_cost_cents).sum();
    audit::log(
        &mut tx,
        Some(&me),
        "po.create",
        "purchase_order",
        Some(id),
        json!({"supplier_id": req.supplier_id, "lines": req.lines.len(), "total_cents": total}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(load(&db, id).await?))
}

pub async fn list(State(db): State<Db>) -> Result<Json<Vec<Po>>> {
    let rows = sqlx::query_as::<_, Po>(
        "SELECT id,supplier_id,status,created_at,received_at FROM purchase_orders ORDER BY id DESC",
    )
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn get_one(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<PoDetail>> {
    Ok(Json(load(&db, id).await?))
}

#[derive(Deserialize)]
pub struct ReceiveRequest { branch_id: Option<i64> }

pub async fn receive(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(req): Json<ReceiveRequest>,
) -> Result<Json<PoDetail>> {
    let mut tx = db.begin().await?;
    let branch_id = req.branch_id.unwrap_or(1);
    let branch_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active)")
        .bind(branch_id).fetch_one(&mut *tx).await?;
    if !branch_active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    let status: String =
        sqlx::query_scalar("SELECT status FROM purchase_orders WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if status != "open" {
        return Err(AppError::Conflict(format!(
            "purchase order is already {status}"
        )));
    }
    let lines = sqlx::query_as::<_, PoLine>(
        "SELECT id,po_id,product_id,qty,unit_cost_cents FROM purchase_order_lines WHERE po_id=$1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for l in &lines {
        sqlx::query("INSERT INTO stock_movements (product_id, branch_id, qty, kind, ref_id) VALUES ($1,$2,$3, 'purchase', $4)")
            .bind(l.product_id).bind(branch_id).bind(l.qty).bind(id).execute(&mut *tx).await?;
        // last-purchase cost
        sqlx::query("UPDATE products SET cost_cents=$1 WHERE id=$2")
            .bind(l.unit_cost_cents)
            .bind(l.product_id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(&format!(
        "UPDATE purchase_orders SET status='received', received_at={} WHERE id=$1",
        crate::db::NOW
    ))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let total: i64 = lines.iter().map(|l| l.qty * l.unit_cost_cents).sum();
    let units: i64 = lines.iter().map(|l| l.qty).sum();
    audit::log(
        &mut tx,
        Some(&me),
        "po.receive",
        "purchase_order",
        Some(id),
        json!({"lines": lines.len(), "units": units, "total_cents": total}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(load(&db, id).await?))
}
