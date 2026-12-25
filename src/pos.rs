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
    /// True when this is the answer to a repeated request: no new sale was made.
    replayed: bool,
}

const SALE_COLS: &str = "id, customer_id, user_id, subtotal_cents, discount_cents, total_cents, payment_method, created_at";

/// MAX_CASHIER_DISCOUNT_PERCENT (0-100). Unset means no extra limit.
fn max_cashier_discount() -> i64 {
    std::env::var("MAX_CASHIER_DISCOUNT_PERCENT")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| (0..=100).contains(v))
        .unwrap_or(100)
}

async fn load(db: &Db, id: i64, business_id: i64) -> Result<Receipt> {
    let sale = sqlx::query_as::<_, Sale>(&format!("SELECT {SALE_COLS} FROM sales WHERE id=$1 AND business_id=$2"))
        .bind(id).bind(business_id)
        .fetch_one(db)
        .await?;
    let lines = sqlx::query_as::<_, SaleLine>(
        "SELECT product_id, qty, unit_price_cents FROM sale_lines WHERE sale_id=$1 AND business_id=$2",
    )
    .bind(id).bind(business_id)
    .fetch_all(db)
    .await?;
    Ok(Receipt { sale, lines, replayed: false })
}

/// Load a receipt only after checking the sale's owning branch. Cashier ownership
/// checks remain an additional restriction in get_one.
async fn load_authorized(db: &Db, id: i64, user: &AuthUser) -> Result<Receipt> {
    let mut conn = db.acquire().await?;
    let branch_id: i64 = sqlx::query_scalar("SELECT branch_id FROM sales WHERE id=$1 AND business_id=$2")
        .bind(id).bind(user.business_id)
        .fetch_one(&mut *conn)
        .await?;
    crate::auth::ensure_branch_access(&mut conn, user, branch_id).await?;
    drop(conn);
    load(db, id, user.business_id).await
}

pub async fn checkout(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    idem: crate::idempotency::Key, Json(req): Json<Checkout>,
) -> Result<Json<Receipt>> {
    if req.lines.is_empty() {
        return Err(AppError::BadRequest("cart is empty".into()));
    }
    if req.lines.len() > 200 {
        return Err(AppError::BadRequest("a sale can have at most 200 lines".into()));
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
    if let Some(id) = crate::idempotency::claim(&mut tx, user.id, &idem).await? {
        drop(tx);
        let mut receipt = load_authorized(&db, id, &user).await?;
        receipt.replayed = true;
        return Ok(Json(receipt));
    }
    let assigned: Option<i64> = sqlx::query_scalar("SELECT branch_id FROM users WHERE id=$1 AND business_id=$2")
        .bind(user.id).bind(user.business_id).fetch_one(&mut *tx).await?;
    let assigned = assigned.filter(|_| user.role == crate::auth::Role::Cashier);
    let branch_id = match req.branch_id.or(assigned) { Some(id) => id, None => sqlx::query_scalar::<_, Option<i64>>("SELECT MIN(id) FROM branches WHERE active AND business_id=$1").bind(user.business_id).fetch_one(&mut *tx).await?.ok_or_else(|| AppError::BadRequest("no active branch is available".into()))? };
    if assigned.is_some_and(|b| b != branch_id) {
        return Err(AppError::Forbidden);
    }
    let branch_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)")
        .bind(branch_id).bind(user.business_id).fetch_one(&mut *tx).await?;
    if !branch_active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    crate::auth::ensure_branch_access(&mut *tx, &user, branch_id).await?;
    // Link the sale to the cashier's open till (shared lock: closing the till waits for us).
    let session_id = crate::till::open_session_id_for_branch_shared(&mut tx, user.id, branch_id).await?;
    if session_id.is_none() && crate::till::required() {
        return Err(AppError::Conflict("open your till before selling".into()));
    }
    let sale_id: i64 = sqlx::query_scalar(
        "INSERT INTO sales (customer_id, user_id, session_id, branch_id, subtotal_cents, discount_cents, total_cents, payment_method) \
         VALUES ($1,$2,$3,$4,0,0,0,$5) RETURNING id")
        .bind(req.customer_id).bind(user.id).bind(session_id).bind(branch_id).bind(&req.payment_method)
        .fetch_one(&mut *tx).await?;

    let mut subtotal = 0i64;
    let mut cogs_total = 0i64;
    // Lock products in a stable order so concurrent checkouts cannot deadlock or oversell.
    let mut ordered: Vec<&CartLine> = req.lines.iter().collect();
    ordered.sort_by_key(|l| l.product_id);
    for l in ordered {
        if l.qty <= 0 {
            return Err(AppError::BadRequest("line qty must be > 0".into()));
        }
        let (name, price, cost): (String, i64, i64) = sqlx::query_as(
            "SELECT name, price_cents, cost_cents FROM products WHERE id=$1 AND active AND business_id=$2 FOR UPDATE",
        )
        .bind(l.product_id).bind(user.business_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::BadRequest(format!("unknown product {}", l.product_id)))?;
        // Counts earlier lines of this cart too, since their movements are already inserted.
        let on_hand: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT qty FROM stock_balances WHERE product_id=$1 AND branch_id=$2 AND business_id=$3),0)",
        )
        .bind(l.product_id)
        .bind(branch_id).bind(user.business_id)
        .fetch_one(&mut *tx)
        .await?;
        if on_hand < l.qty {
            return Err(AppError::Conflict(format!(
                "insufficient stock for {name}: {on_hand} available"
            )));
        }
        sqlx::query("INSERT INTO sale_lines (sale_id, product_id, qty, unit_price_cents, unit_cost_cents) VALUES ($1,$2,$3,$4,$5)")
            .bind(sale_id).bind(l.product_id).bind(l.qty).bind(price).bind(cost).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO stock_movements (product_id, branch_id, qty, kind, ref_id) VALUES ($1,$2,$3, 'sale', $4)")
            .bind(l.product_id).bind(branch_id).bind(-l.qty).bind(sale_id).execute(&mut *tx).await?;
        let line_cost = cost.checked_mul(l.qty)
            .and_then(|amount| cogs_total.checked_add(amount))
            .ok_or_else(|| AppError::BadRequest("cost of goods sold exceeds the supported limit".into()))?;
        cogs_total = line_cost;
        let line_total = price.checked_mul(l.qty)
            .and_then(|amount| subtotal.checked_add(amount))
            .ok_or_else(|| AppError::BadRequest("sale amount exceeds the supported limit".into()))?;
        subtotal = line_total;
    }
    if req.discount_cents > subtotal {
        return Err(AppError::BadRequest("discount exceeds subtotal".into()));
    }
    if user.role == crate::auth::Role::Cashier
        && i128::from(req.discount_cents) * 100 > i128::from(subtotal) * i128::from(max_cashier_discount())
    {
        return Err(AppError::BadRequest(format!(
            "cashiers can give at most {}% discount; ask a manager",
            max_cashier_discount()
        )));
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

    // Revenue and inventory cost are recorded atomically with the completed sale.
    let total = subtotal - req.discount_cents;
    let payment_account = match req.payment_method.as_str() {
        "cash" => "1000",
        "credit" => "1100",
        "card" | "mobile" => "1010",
        _ => unreachable!("payment method validated above"),
    };
    let mut journal_lines = Vec::new();
    if total > 0 {
        journal_lines.push(crate::accounting::SystemJournalLine {
            account_code: payment_account,
            description: Some("Sale proceeds".into()),
            debit_cents: total,
            credit_cents: 0,
        });
        journal_lines.push(crate::accounting::SystemJournalLine {
            account_code: "4000",
            description: Some("Sales revenue".into()),
            debit_cents: 0,
            credit_cents: total,
        });
    }
    if cogs_total > 0 {
        journal_lines.push(crate::accounting::SystemJournalLine {
            account_code: "5000",
            description: Some("Cost of goods sold".into()),
            debit_cents: cogs_total,
            credit_cents: 0,
        });
        journal_lines.push(crate::accounting::SystemJournalLine {
            account_code: "1200",
            description: Some("Inventory relieved".into()),
            debit_cents: 0,
            credit_cents: cogs_total,
        });
    }
    if journal_lines.len() >= 2 {
        let reference = format!("sale:{sale_id}");
        crate::accounting::post_system_journal(
            &mut tx, user.id, "sale", sale_id, &format!("Sale #{sale_id}"),
            Some(&reference), journal_lines,
        ).await?;
    }
    crate::idempotency::remember(&mut tx, user.id, &idem, sale_id).await?;
    tx.commit().await?; // dropping tx on any early return rolls everything back
    Ok(Json(load(&db, sale_id, user.business_id).await?))
}

pub async fn list(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
) -> Result<Json<Vec<Sale>>> {
    // This handler also serves /transactions, which cashiers can reach.
    if user.role == crate::auth::Role::Cashier {
        return list_mine(State(db), Extension(user)).await;
    }
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "SELECT {SALE_COLS} FROM sales s WHERE s.business_id=$3 AND
         ($1 IN ('business_owner','administrator','admin')
          OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$2 AND mb.branch_id=s.branch_id AND mb.business_id=$3 AND mb.business_id=$3)
          OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=s.branch_id AND u.business_id=$3 AND u.business_id=$3))
         ORDER BY s.id DESC LIMIT 100"
    ))
    .bind(user.role.as_str())
    .bind(user.id)
    .bind(user.business_id)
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
        "SELECT {SALE_COLS} FROM sales s WHERE s.user_id=$2 AND s.business_id=$3 AND
         ($1 IN ('business_owner','administrator','admin')
          OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$2 AND mb.branch_id=s.branch_id)
          OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=s.branch_id))
         ORDER BY s.id DESC LIMIT 100"
    ))
    .bind(user.role.as_str())
    .bind(user.id)
    .bind(user.business_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn get_one(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<Receipt>> {
    let receipt = load_authorized(&db, id, &user).await?;
    // Cashiers may open only their own receipts; managers and admins can inspect any sale.
    if user.role == crate::auth::Role::Cashier && receipt.sale.user_id != Some(user.id) {
        return Err(AppError::NotFound("sale not found".into()));
    }
    Ok(Json(receipt))
}

/// A customer's purchase history (newest first).
pub async fn list_by_customer(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(cid): Path<i64>,
) -> Result<Json<Vec<Sale>>> {
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "SELECT {SALE_COLS} FROM sales s WHERE s.customer_id=$1 AND s.business_id=$4 AND
         ($2 IN ('business_owner','administrator','admin')
          OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$3 AND mb.branch_id=s.branch_id AND mb.business_id=$4)
          OR EXISTS (SELECT 1 FROM users u WHERE u.id=$3 AND u.branch_id=s.branch_id AND u.business_id=$4))
         ORDER BY s.id DESC LIMIT 100"
    ))
    .bind(cid)
    .bind(user.role.as_str())
    .bind(user.id)
    .bind(user.business_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}
