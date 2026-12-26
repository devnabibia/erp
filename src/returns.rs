//! Sales returns: restock returned items and compute the refund.
//! Refund per line = unit price * qty, scaled by (total / subtotal) so a sale-level discount is shared proportionally,
//! rounded on the running total of the sale's returns.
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
pub struct NewReturn {
    reason: Option<String>,
    /// How to hand back money already paid on a credit sale. Defaults to the latest payment's method.
    refund_method: Option<String>,
    lines: Vec<RetLine>,
}
#[derive(Deserialize)]
pub struct RetLine {
    product_id: i64,
    qty: i64,
}

#[derive(Serialize, FromRow)]
pub struct Ret {
    id: i64,
    sale_id: i64,
    user_id: Option<i64>,
    refund_cents: i64,
    reason: Option<String>,
    created_at: String,
    paid_back_cents: i64,
    paid_back_method: Option<String>,
}
#[derive(Serialize, FromRow)]
pub struct RetLineOut {
    product_id: i64,
    qty: i64,
    refund_cents: i64,
}
#[derive(Serialize)]
pub struct ReturnDetail {
    #[serde(flatten)]
    ret: Ret,
    lines: Vec<RetLineOut>,
}

const RET_COLS: &str = "id, sale_id, user_id, refund_cents, reason, created_at, paid_back_cents, paid_back_method";

async fn load(db: &Db, id: i64, business_id: i64) -> Result<ReturnDetail> {
    let ret = sqlx::query_as::<_, Ret>(&format!("SELECT {RET_COLS} FROM sale_returns WHERE id=$1 AND business_id=$2"))
        .bind(id).bind(business_id)
        .fetch_one(db)
        .await?;
    let lines = sqlx::query_as::<_, RetLineOut>(
        "SELECT product_id, qty, refund_cents FROM sale_return_lines WHERE return_id=$1 AND business_id=$2",
    )
    .bind(id).bind(business_id)
    .fetch_all(db)
    .await?;
    Ok(ReturnDetail { ret, lines })
}

pub async fn create(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(sale_id): Path<i64>,
    idem: crate::idempotency::Key, Json(req): Json<NewReturn>,
) -> Result<Json<ReturnDetail>> {
    if req.lines.is_empty() || req.lines.iter().any(|l| l.qty <= 0) {
        return Err(AppError::BadRequest(
            "return needs lines with qty > 0".into(),
        ));
    }
    if req.lines.len() > 200 {
        return Err(AppError::BadRequest("a return can have at most 200 lines".into()));
    }
    crate::masters::check_len("reason", req.reason.as_deref(), 500)?;
    if req.refund_method.as_deref().is_some_and(|m| !["cash", "card", "mobile", "bank"].contains(&m)) {
        return Err(AppError::BadRequest("refund_method must be cash, card, mobile or bank".into()));
    }
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, user.id, &idem).await?;
    let (subtotal, total, method, branch_id): (i64, i64, String, i64) = sqlx::query_as(
        "SELECT subtotal_cents, total_cents, payment_method, branch_id FROM sales WHERE id=$1 AND business_id=$2 FOR UPDATE",
    )
    .bind(sale_id).bind(user.business_id)
    .fetch_one(&mut *tx)
    .await?;
    crate::auth::ensure_branch_access(&mut *tx, &user, branch_id).await?;
    // Cash refunds come out of the refunding user's open till.
    let session_id = crate::till::open_session_id_for_branch_shared(&mut tx, user.id, branch_id).await?;
    if session_id.is_none() && method == "cash" && crate::till::required() {
        return Err(AppError::Conflict(
            "open your till before giving a cash refund".into(),
        ));
    }
    let ret_id: i64 = sqlx::query_scalar(
        "INSERT INTO sale_returns (sale_id, user_id, session_id, refund_cents, reason) VALUES ($1,$2,$3,0,$4) RETURNING id")
        .bind(sale_id).bind(user.id).bind(session_id).bind(&req.reason).fetch_one(&mut *tx).await?;

    let mut refund_total = 0i64;
    let mut returned_cost = 0i64;
    let mut ordered: Vec<&RetLine> = req.lines.iter().collect();
    ordered.sort_by_key(|l| l.product_id);
    for l in ordered {
        let (sold, price, unit_cost): (i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(qty),0)::BIGINT, COALESCE(MAX(unit_price_cents),0)::BIGINT, COALESCE(MAX(unit_cost_cents),0)::BIGINT FROM sale_lines WHERE sale_id=$1 AND product_id=$2 AND business_id=$3")
            .bind(sale_id).bind(l.product_id).bind(user.business_id).fetch_one(&mut *tx).await?;
        if sold == 0 {
            return Err(AppError::BadRequest(format!(
                "product {} was not on this sale",
                l.product_id
            )));
        }
        // Includes earlier lines of this same request, which are already inserted.
        let returned: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(rl.qty),0)::BIGINT FROM sale_return_lines rl JOIN sale_returns r ON r.id=rl.return_id \
             WHERE r.sale_id=$1 AND rl.product_id=$2 AND r.business_id=$3 AND rl.business_id=$3")
            .bind(sale_id).bind(l.product_id).bind(user.business_id).fetch_one(&mut *tx).await?;
        if l.qty > sold - returned {
            return Err(AppError::Conflict(format!(
                "product {}: only {} left to return (sold {sold}, already returned {returned})",
                l.product_id,
                sold - returned
            )));
        }
        // Round on the running total, not per line, so that returning a whole sale in pieces
        // refunds exactly what was paid.
        let (returned_gross, refunded): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(rl.qty * (SELECT MAX(sl.unit_price_cents) FROM sale_lines sl \
                     WHERE sl.sale_id=r.sale_id AND sl.product_id=rl.product_id)),0)::BIGINT, \
                    COALESCE(SUM(rl.refund_cents),0)::BIGINT \
             FROM sale_return_lines rl JOIN sale_returns r ON r.id=rl.return_id WHERE r.sale_id=$1")
            .bind(sale_id).fetch_one(&mut *tx).await?;
        let refund = if subtotal > 0 {
            price.checked_mul(l.qty)
                .and_then(|amount| returned_gross.checked_add(amount))
                .and_then(|gross| i64::try_from(i128::from(gross) * i128::from(total) / i128::from(subtotal)).ok())
                .and_then(|due| due.checked_sub(refunded))
                .ok_or_else(|| AppError::BadRequest("refund amount exceeds the supported limit".into()))?
        } else {
            0
        };
        let line_cost = unit_cost.checked_mul(l.qty)
            .and_then(|amount| returned_cost.checked_add(amount))
            .ok_or_else(|| AppError::BadRequest("returned inventory cost exceeds the supported limit".into()))?;
        returned_cost = line_cost;
        sqlx::query("INSERT INTO sale_return_lines (return_id, product_id, qty, refund_cents) VALUES ($1,$2,$3,$4)")
            .bind(ret_id).bind(l.product_id).bind(l.qty).bind(refund).execute(&mut *tx).await?;
        crate::inventory::blend_cost(&mut tx, l.product_id, l.qty, unit_cost).await?;
        sqlx::query("INSERT INTO stock_movements (product_id, branch_id, qty, kind, ref_id) VALUES ($1,$2,$3, 'return', $4)")
            .bind(l.product_id).bind(branch_id).bind(l.qty).bind(ret_id).execute(&mut *tx).await?;
        refund_total = refund_total.checked_add(refund)
            .ok_or_else(|| AppError::BadRequest("total refund exceeds the supported limit".into()))?;
    }
    sqlx::query("UPDATE sale_returns SET refund_cents=$1 WHERE id=$2")
        .bind(refund_total)
        .bind(ret_id)
        .execute(&mut *tx)
        .await?;
    let refund_account = match method.as_str() {
        "cash" => "1000", "credit" => "1100", "card" | "mobile" => "1010",
        other => return Err(AppError::BadRequest(format!("unsupported original payment method: {other}"))),
    };
    // Credit sales: whatever has been paid beyond what is still owed goes back to the customer.
    let mut paid_back = 0i64;
    let mut paid_back_method: Option<String> = None;
    if method == "credit" {
        let (paid, returned, already_back, latest): (i64, i64, i64, Option<String>) = sqlx::query_as(
            "SELECT \
               (SELECT COALESCE(SUM(p.amount_cents),0)::BIGINT FROM invoice_payments p JOIN invoices i ON i.id=p.invoice_id WHERE i.sale_id=$1), \
               (SELECT COALESCE(SUM(refund_cents),0)::BIGINT FROM sale_returns WHERE sale_id=$1), \
               (SELECT COALESCE(SUM(paid_back_cents),0)::BIGINT FROM sale_returns WHERE sale_id=$1), \
               (SELECT p.payment_method FROM invoice_payments p JOIN invoices i ON i.id=p.invoice_id WHERE i.sale_id=$1 ORDER BY p.id DESC LIMIT 1)")
            .bind(sale_id).fetch_one(&mut *tx).await?;
        // `returned` already includes this return.
        paid_back = (paid - (total - returned) - already_back).max(0);
        if paid_back > 0 {
            let how = req.refund_method.clone().or(latest)
                .ok_or_else(|| AppError::BadRequest("choose a refund_method".into()))?;
            if how == "cash" {
                let till = session_id
                    .ok_or_else(|| AppError::Conflict("open your till before giving a cash refund".into()))?;
                sqlx::query("INSERT INTO cash_movements (session_id,user_id,amount_cents,reason) VALUES ($1,$2,$3,$4)")
                    .bind(till).bind(user.id).bind(-paid_back).bind(format!("Refund for return #{ret_id}"))
                    .execute(&mut *tx).await?;
            }
            sqlx::query("UPDATE sale_returns SET paid_back_cents=$1, paid_back_method=$2 WHERE id=$3")
                .bind(paid_back).bind(&how).bind(ret_id).execute(&mut *tx).await?;
            paid_back_method = Some(how);
        }
    }
    let mut journal = Vec::new();
    if refund_total > 0 {
        journal.push(crate::accounting::SystemJournalLine {
            account_code: "4000", description: Some("Sales return".into()),
            debit_cents: refund_total, credit_cents: 0,
        });
        journal.push(crate::accounting::SystemJournalLine {
            account_code: refund_account, description: Some("Customer refund".into()),
            debit_cents: 0, credit_cents: refund_total,
        });
    }
    if let Some(how) = &paid_back_method {
        journal.push(crate::accounting::SystemJournalLine {
            account_code: "1100", description: Some("Overpayment returned".into()),
            debit_cents: paid_back, credit_cents: 0,
        });
        journal.push(crate::accounting::SystemJournalLine {
            account_code: if how == "cash" { "1000" } else { "1010" },
            description: Some("Money paid back to customer".into()),
            debit_cents: 0, credit_cents: paid_back,
        });
    }
    if returned_cost > 0 {
        journal.push(crate::accounting::SystemJournalLine {
            account_code: "1200", description: Some("Returned inventory restored".into()),
            debit_cents: returned_cost, credit_cents: 0,
        });
        journal.push(crate::accounting::SystemJournalLine {
            account_code: "5000", description: Some("Reverse cost of returned goods".into()),
            debit_cents: 0, credit_cents: returned_cost,
        });
    }
    if !journal.is_empty() {
        crate::accounting::post_system_journal(
            &mut tx, user.id, "sale_return", ret_id,
            &format!("Return #{ret_id} for sale #{sale_id}"),
            Some(&format!("sale-return:{ret_id}")), journal,
        ).await?;
    }
    audit::log(&mut tx, Some(&user), "sale.return", "sale_return", Some(ret_id), json!({
        "sale_id": sale_id, "refund_cents": refund_total, "returned_cost_cents": returned_cost, "reason": req.reason, "payment_method": method,
        "paid_back_cents": paid_back, "paid_back_method": paid_back_method,
        "lines": req.lines.iter().map(|l| json!({"product_id": l.product_id, "qty": l.qty})).collect::<Vec<_>>(),
    })).await?;
    tx.commit().await?;
    Ok(Json(load(&db, ret_id, user.business_id).await?))
}

pub async fn list_for_sale(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(sale_id): Path<i64>,
) -> Result<Json<Vec<Ret>>> {
    let mut conn = db.acquire().await?;
    let branch_id: i64 = sqlx::query_scalar("SELECT branch_id FROM sales WHERE id=$1 AND business_id=$2")
        .bind(sale_id).bind(user.business_id)
        .fetch_one(&mut *conn)
        .await?;
    crate::auth::ensure_branch_access(&mut conn, &user, branch_id).await?;
    let rows = sqlx::query_as::<_, Ret>(&format!(
        "SELECT {RET_COLS} FROM sale_returns WHERE sale_id=$1 AND business_id=$2 ORDER BY id"
    ))
    .bind(sale_id).bind(user.business_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Json(rows))
}
