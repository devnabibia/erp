//! Inventory: stock levels derived from an append-only movement ledger.
use crate::{
    audit,
    auth::AuthUser,
    db::Db,
    error::{AppError, Result},
};
use axum::{extract::{Query, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

/// Weighted average cost: blend incoming units into `products.cost_cents`.
/// Call before inserting their stock movement. Locks the product row.
pub async fn blend_cost(conn: &mut sqlx::PgConnection, product_id: i64, qty: i64, unit_cost: i64) -> Result<()> {
    let (cost, business_id): (i64, i64) = sqlx::query_as("SELECT cost_cents,business_id FROM products WHERE id=$1 FOR UPDATE")
        .bind(product_id).fetch_one(&mut *conn).await?;
    let on_hand: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(qty),0)::BIGINT FROM stock_balances WHERE product_id=$1 AND business_id=$2")
        .bind(product_id).bind(business_id).fetch_one(&mut *conn).await?;
    sqlx::query("UPDATE products SET cost_cents=$1 WHERE id=$2 AND business_id=$3")
        .bind(average_cost(on_hand, cost, qty, unit_cost)).bind(product_id).bind(business_id)
        .execute(&mut *conn).await?;
    Ok(())
}

/// Rounded to the nearest cent. The result lies between the two input costs, so it fits in i64.
fn average_cost(on_hand: i64, cost: i64, qty: i64, unit_cost: i64) -> i64 {
    let (held, added) = (i128::from(on_hand.max(0)), i128::from(qty));
    let units = held + added;
    if units <= 0 {
        return unit_cost;
    }
    ((held * i128::from(cost) + added * i128::from(unit_cost) + units / 2) / units) as i64
}

#[cfg(test)]
mod tests {
    use super::average_cost;

    #[test]
    fn average_cost_weights_by_quantity_and_rounds() {
        assert_eq!(average_cost(9, 100, 1, 900), 180);
        assert_eq!(average_cost(0, 500, 3, 100), 100);
        assert_eq!(average_cost(1, 100, 2, 101), 101);
    }
}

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
    FROM products p LEFT JOIN stock_balances m ON m.product_id = p.id AND m.business_id=$3";

pub async fn stock_levels(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<StockRow>>> {
    let rows = sqlx::query_as::<_, StockRow>(&format!(
        "{STOCK_SELECT}
         AND ($1 IN ('business_owner','administrator','admin')
              OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$2 AND mb.branch_id=m.branch_id)
              OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=m.branch_id AND u.business_id=$3))
         WHERE p.active AND p.business_id=$3 GROUP BY p.id ORDER BY p.name"
    ))
    .bind(me.role.as_str()).bind(me.id).bind(me.business_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct LowStockQuery {
    branch_id: Option<i64>,
}

pub async fn low_stock(State(db): State<Db>, Extension(me): Extension<AuthUser>, Query(q): Query<LowStockQuery>) -> Result<Json<Vec<StockRow>>> {
    if let Some(id) = q.branch_id {
        crate::auth::ensure_branch_access(&mut *db.acquire().await?, &me, id).await?;
        let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)")
            .bind(id).bind(me.business_id).fetch_one(&db).await?;
        if !active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    }
    let rows = sqlx::query_as::<_, StockRow>(
        "SELECT p.id,p.sku,p.name,p.reorder_level,COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
         FROM products p LEFT JOIN stock_balances m ON m.product_id=p.id
           AND ($1::BIGINT IS NULL OR m.branch_id=$1)
           AND m.business_id=$4
           AND ($2 IN ('business_owner','administrator','admin')
                OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$3 AND mb.branch_id=m.branch_id AND mb.business_id=$4)
                OR EXISTS (SELECT 1 FROM users u WHERE u.id=$3 AND u.branch_id=m.branch_id AND u.business_id=$4))
         WHERE p.active AND p.business_id=$4 GROUP BY p.id
         HAVING COALESCE(SUM(m.qty),0) <= p.reorder_level ORDER BY on_hand"
    ) .bind(q.branch_id).bind(me.role.as_str()).bind(me.id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct Adjust {
    product_id: i64,
    qty: i64,
    branch_id: Option<i64>,
    note: Option<String>,
}

/// Manual adjustment (stock take, damage, opening balance). qty may be negative.
pub async fn adjust(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    idem: crate::idempotency::Key, Json(a): Json<Adjust>,
) -> Result<Json<StockRow>> {
    if a.qty == 0 {
        return Err(AppError::BadRequest("qty must be non-zero".into()));
    }
    crate::masters::check_len("note", a.note.as_deref(), 500)?;
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    let branch_id = a.branch_id.unwrap_or(1);
    let branch_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)")
        .bind(branch_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    if !branch_active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    crate::auth::ensure_branch_access(&mut *tx, &me, branch_id).await?;
    // Lock the product row so concurrent stock changes for it are serialised.
    let cost: i64 = sqlx::query_scalar("SELECT cost_cents FROM products WHERE id=$1 AND business_id=$2 FOR UPDATE")
        .bind(a.product_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let on_hand: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT qty FROM stock_balances WHERE product_id=$1 AND branch_id=$2 AND business_id=$3),0)",
    )
    .bind(a.product_id)
    .bind(branch_id)
    .bind(me.business_id)
    .fetch_one(&mut *tx)
    .await?;
    let adjusted = on_hand.checked_add(a.qty)
        .ok_or_else(|| AppError::BadRequest("stock quantity exceeds the supported limit".into()))?;
    if adjusted < 0 {
        return Err(AppError::Conflict(format!(
            "adjustment would make stock negative (on hand: {on_hand})"
        )));
    }
    let amount = cost.checked_mul(a.qty.checked_abs()
        .ok_or_else(|| AppError::BadRequest("adjustment quantity exceeds the supported limit".into()))?)
        .ok_or_else(|| AppError::BadRequest("adjustment value exceeds the supported limit".into()))?;
    let movement_id: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements (product_id, branch_id, qty, kind, note, business_id) VALUES ($1,$2,$3,'adjustment',$4,$5) RETURNING id"
    ) .bind(a.product_id).bind(branch_id).bind(a.qty).bind(&a.note).bind(me.business_id).fetch_one(&mut *tx).await?;
    if amount > 0 {
        let (debit, credit) = if a.qty < 0 { ("6100", "1200") } else { ("1200", "4100") };
        crate::accounting::post_system_journal(
            &mut tx, me.id, "stock_adjustment", movement_id,
            &format!("Stock adjustment #{movement_id}"),
            Some(&format!("stock-adjustment:{movement_id}")),
            vec![
                crate::accounting::SystemJournalLine {
                    account_code: debit,
                    description: Some(if a.qty < 0 { "Inventory shrinkage" } else { "Inventory gain" }.into()),
                    debit_cents: amount, credit_cents: 0,
                },
                crate::accounting::SystemJournalLine {
                    account_code: credit, description: Some("Inventory adjustment".into()),
                    debit_cents: 0, credit_cents: amount,
                },
            ],
        ).await?;
    }
    audit::log(&mut tx, Some(&me), "stock.adjust", "product", Some(a.product_id),
        json!({"qty": a.qty, "branch_id": branch_id, "note": a.note, "movement_id": movement_id, "value_cents": amount, "on_hand_before": on_hand, "on_hand_after": adjusted})).await?;
    tx.commit().await?;
    let row = sqlx::query_as::<_, StockRow>(
        "SELECT p.id,p.sku,p.name,p.reorder_level,COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
         FROM products p LEFT JOIN stock_balances m ON m.product_id=p.id AND m.branch_id=$2 AND m.business_id=$3
         WHERE p.id=$1 AND p.business_id=$3 GROUP BY p.id"
    ).bind(a.product_id).bind(branch_id).bind(me.business_id).fetch_one(&db).await?;
    Ok(Json(row))
}


#[derive(Serialize, FromRow)]
pub struct MovementRow {
    id: i64,
    product_id: i64,
    sku: String,
    name: String,
    branch: String,
    qty: i64,
    kind: String,
    ref_id: Option<i64>,
    note: Option<String>,
    created_at: String,
}

/// Latest stock ledger entries. This endpoint is mounted in the manager-only router.
pub async fn movements(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<MovementRow>>> {
    let rows = sqlx::query_as::<_, MovementRow>(
        "SELECT m.id, m.product_id, p.sku, p.name, b.name AS branch, m.qty, m.kind, m.ref_id, m.note, m.created_at \
         FROM stock_movements m JOIN products p ON p.id = m.product_id JOIN branches b ON b.id=m.branch_id
         WHERE m.business_id=$3 AND p.business_id=$3 AND b.business_id=$3 AND ($1 IN ('business_owner','administrator','admin')
            OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$2 AND mb.branch_id=m.branch_id AND mb.business_id=$3)
            OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=m.branch_id AND u.business_id=$3))
         ORDER BY m.id DESC LIMIT 100",
    )
    .bind(me.role.as_str()).bind(me.id).bind(me.business_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}
