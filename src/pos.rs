//! Point of sale: checkout is one transaction that prices lines, checks stock,
//! records the sale and books stock out.
use crate::auth::AuthUser;
use crate::{
    db::Db,
    error::{AppError, Result},
};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct Checkout {
    customer_id: Option<i64>,
    branch_id: Option<i64>,
    payment_method: String,
    #[serde(default)]
    discount_cents: i64,
    lines: Vec<CartLine>,
}
#[derive(Deserialize)]
pub struct CartLine {
    product_id: i64,
    qty: i64,
}

#[derive(Serialize, FromRow)]
pub struct Sale {
    id: i64,
    customer_id: Option<i64>,
    user_id: Option<i64>,
    subtotal_cents: i64,
    discount_cents: i64,
    total_cents: i64,
    payment_method: String,
    created_at: String,
}
#[derive(Serialize, FromRow)]
pub struct SaleLine {
    product_id: i64,
    qty: i64,
    unit_price_cents: i64,
}
#[derive(Serialize)]
pub struct Receipt {
    #[serde(flatten)]
    sale: Sale,
    lines: Vec<SaleLine>,
}

const SALE_COLS: &str = "id, customer_id, user_id, subtotal_cents, discount_cents, total_cents, payment_method, created_at";

async fn load(db: &Db, id: i64) -> Result<Receipt> {
    let sale = sqlx::query_as::<_, Sale>(&format!("SELECT {SALE_COLS} FROM sales WHERE id=$1"))
        .bind(id)
        .fetch_one(db)
        .await?;
    let lines = sqlx::query_as::<_, SaleLine>(
        "SELECT product_id, qty, unit_price_cents FROM sale_lines WHERE sale_id=$1",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(Receipt { sale, lines })
}

pub async fn checkout(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Json(req): Json<Checkout>,
) -> Result<Json<Receipt>> {
    if req.lines.is_empty() {
        return Err(AppError::BadRequest("cart is empty".into()));
    }
    if !["cash", "card", "mobile", "credit"].contains(&req.payment_method.as_str()) {
        return Err(AppError::BadRequest(
            "payment_method must be cash, card, mobile or credit".into(),
        ));
    }
    if req.payment_method == "credit" && req.customer_id.is_none() {
        return Err(AppError::BadRequest("credit sales must be linked to a customer".into()));
    }
    if req.discount_cents < 0 {
        return Err(AppError::BadRequest("discount must be >= 0".into()));
    }

    let mut tx = db.begin().await?;
    let branch_id = req.branch_id.unwrap_or(1);
    let branch_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active)")
        .bind(branch_id).fetch_one(&mut *tx).await?;
    if !branch_active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    // Link the sale to the cashier's open till (shared lock: closing the till waits for us).
    let session_id = crate::till::open_session_id_shared(&mut tx, user.id).await?;
    if session_id.is_none() && crate::till::required() {
        return Err(AppError::Conflict("open your till before selling".into()));
    }
    let sale_id: i64 = sqlx::query_scalar(
        "INSERT INTO sales (customer_id, user_id, session_id, branch_id, subtotal_cents, discount_cents, total_cents, payment_method) \
         VALUES ($1,$2,$3,$4,0,0,0,$5) RETURNING id")
        .bind(req.customer_id).bind(user.id).bind(session_id).bind(branch_id).bind(&req.payment_method)
        .fetch_one(&mut *tx).await?;

    let mut subtotal = 0i64;
    // Lock products in a stable order so concurrent checkouts cannot deadlock or oversell.
    let mut ordered: Vec<&CartLine> = req.lines.iter().collect();
    ordered.sort_by_key(|l| l.product_id);
    for l in ordered {
        if l.qty <= 0 {
            return Err(AppError::BadRequest("line qty must be > 0".into()));
        }
        let (name, price): (String, i64) = sqlx::query_as(
            "SELECT name, price_cents FROM products WHERE id=$1 AND active FOR UPDATE",
        )
        .bind(l.product_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::BadRequest(format!("unknown product {}", l.product_id)))?;
        // Counts earlier lines of this cart too, since their movements are already inserted.
        let on_hand: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(qty),0)::BIGINT FROM stock_movements WHERE product_id=$1 AND branch_id=$2",
        )
        .bind(l.product_id)
        .bind(branch_id)
        .fetch_one(&mut *tx)
        .await?;
        if on_hand < l.qty {
            return Err(AppError::Conflict(format!(
                "insufficient stock for {name}: {on_hand} available"
            )));
        }
        sqlx::query("INSERT INTO sale_lines (sale_id, product_id, qty, unit_price_cents) VALUES ($1,$2,$3,$4)")
            .bind(sale_id).bind(l.product_id).bind(l.qty).bind(price).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO stock_movements (product_id, branch_id, qty, kind, ref_id) VALUES ($1,$2,$3, 'sale', $4)")
            .bind(l.product_id).bind(branch_id).bind(-l.qty).bind(sale_id).execute(&mut *tx).await?;
        let line_total = price.checked_mul(l.qty)
            .and_then(|amount| subtotal.checked_add(amount))
            .ok_or_else(|| AppError::BadRequest("sale amount exceeds the supported limit".into()))?;
        subtotal = line_total;
    }
    if req.discount_cents > subtotal {
        return Err(AppError::BadRequest("discount exceeds subtotal".into()));
    }
    sqlx::query(
        "UPDATE sales SET subtotal_cents=$1, discount_cents=$2, total_cents=$3 WHERE id=$4",
    )
    .bind(subtotal)
    .bind(req.discount_cents)
    .bind(subtotal - req.discount_cents)
    .bind(sale_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?; // dropping tx on any early return rolls everything back
    Ok(Json(load(&db, sale_id).await?))
}

pub async fn list(State(db): State<Db>) -> Result<Json<Vec<Sale>>> {
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "SELECT {SALE_COLS} FROM sales ORDER BY id DESC LIMIT 100"
    ))
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

/// Cashiers can review only the sales they personally processed.
pub async fn list_mine(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
) -> Result<Json<Vec<Sale>>> {
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "SELECT {SALE_COLS} FROM sales WHERE user_id=$1 ORDER BY id DESC LIMIT 100"
    ))
    .bind(user.id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn get_one(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<Receipt>> {
    let receipt = load(&db, id).await?;
    // Cashiers may open only their own receipts; managers and admins can inspect any sale.
    if user.role == crate::auth::Role::Cashier && receipt.sale.user_id != Some(user.id) {
        return Err(AppError::NotFound("sale not found".into()));
    }
    Ok(Json(receipt))
}

/// A customer's purchase history (newest first).
pub async fn list_by_customer(
    State(db): State<Db>,
    Path(cid): Path<i64>,
) -> Result<Json<Vec<Sale>>> {
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "SELECT {SALE_COLS} FROM sales WHERE customer_id=$1 ORDER BY id DESC LIMIT 100"
    ))
    .bind(cid)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}
