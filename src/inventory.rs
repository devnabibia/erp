//! Inventory: stock levels derived from an append-only movement ledger.
use crate::{
    audit,
    auth::AuthUser,
    db::Db,
    error::{AppError, Result},
};
use axum::{extract::State, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
pub struct StockRow {
    id: i64,
    sku: String,
    name: String,
    reorder_level: i64,
    on_hand: i64,
}

const STOCK_SELECT: &str = "SELECT p.id, p.sku, p.name, p.reorder_level, \
    COALESCE(SUM(m.qty),0)::BIGINT AS on_hand \
    FROM products p LEFT JOIN stock_movements m ON m.product_id = p.id AND m.branch_id = $1";

pub async fn stock_levels(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Vec<StockRow>>> {
    let rows = sqlx::query_as::<_, StockRow>(&format!(
        "{STOCK_SELECT} WHERE p.active GROUP BY p.id ORDER BY p.name"
    ))
    .bind(me.branch_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn low_stock(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Vec<StockRow>>> {
    let rows = sqlx::query_as::<_, StockRow>(&format!(
        "{STOCK_SELECT} WHERE p.active GROUP BY p.id HAVING COALESCE(SUM(m.qty),0) <= p.reorder_level ORDER BY on_hand"))
        .bind(me.branch_id)
        .fetch_all(&db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct Adjust {
    product_id: i64,
    qty: i64,
    note: Option<String>,
}

/// Manual adjustment (stock take, damage, opening balance). qty may be negative.
pub async fn adjust(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(a): Json<Adjust>,
) -> Result<Json<StockRow>> {
    if a.qty == 0 {
        return Err(AppError::BadRequest("qty must be non-zero".into()));
    }
    let mut tx = db.begin().await?;
    // Lock the product row so concurrent stock changes for it are serialised.
    sqlx::query("SELECT id FROM products WHERE id=$1 FOR UPDATE")
        .bind(a.product_id)
        .fetch_one(&mut *tx)
        .await?;
    let on_hand: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(qty),0)::BIGINT FROM stock_movements WHERE product_id=$1 AND branch_id=$2",
    )
    .bind(a.product_id)
    .bind(me.branch_id)
    .fetch_one(&mut *tx)
    .await?;
    if on_hand + a.qty < 0 {
        return Err(AppError::Conflict(format!(
            "adjustment would make stock negative (on hand: {on_hand})"
        )));
    }
    sqlx::query("INSERT INTO stock_movements (product_id, qty, kind, note, branch_id) VALUES ($1,$2, 'adjustment', $3, $4)")
        .bind(a.product_id).bind(a.qty).bind(&a.note).bind(me.branch_id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "stock.adjust", "product", Some(a.product_id),
        json!({"qty": a.qty, "note": a.note, "on_hand_before": on_hand, "on_hand_after": on_hand + a.qty})).await?;
    tx.commit().await?;
    let row =
        sqlx::query_as::<_, StockRow>(&format!("{STOCK_SELECT} WHERE p.id = $2 GROUP BY p.id"))
            .bind(me.branch_id)
            .bind(a.product_id)
            .fetch_one(&db)
            .await?;
    Ok(Json(row))
}
