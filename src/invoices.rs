//! Customer invoices and receipts for payments, including partial settlement.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Path, Query, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct NewInvoice { sale_id: i64, due_date: String }

#[derive(Deserialize)]
pub struct NewPayment { amount_cents: i64, payment_method: String, reference: Option<String> }

#[derive(Deserialize)]
pub struct InvoiceQuery { status: Option<String>, customer_id: Option<i64> }

#[derive(Serialize, FromRow)]
pub struct InvoiceRow {
    id: i64, sale_id: i64, customer_id: i64, customer_name: String,
    due_date: String, total_cents: i64, paid_cents: i64, balance_cents: i64,
    status: String, created_at: String,
}

const SELECT_INVOICES: &str = "SELECT i.id, i.sale_id, i.customer_id, c.name AS customer_name, \
 to_char(i.due_date, 'YYYY-MM-DD') AS due_date, i.total_cents, \
 COALESCE(SUM(p.amount_cents),0)::BIGINT AS paid_cents, \
 GREATEST(i.total_cents-COALESCE(SUM(p.amount_cents),0)-(SELECT COALESCE(SUM(r.refund_cents),0) FROM sale_returns r WHERE r.sale_id=i.sale_id AND r.business_id=i.business_id),0)::BIGINT AS balance_cents, \
 CASE WHEN COALESCE(SUM(p.amount_cents),0)+(SELECT COALESCE(SUM(r.refund_cents),0) FROM sale_returns r WHERE r.sale_id=i.sale_id AND r.business_id=i.business_id)>=i.total_cents THEN 'paid' \
      WHEN i.due_date < CURRENT_DATE THEN 'overdue' ELSE 'unpaid' END AS status, \
 to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS') AS created_at \
 FROM invoices i JOIN customers c ON c.id=i.customer_id AND c.business_id=i.business_id LEFT JOIN invoice_payments p ON p.invoice_id=i.id AND p.business_id=i.business_id";

pub async fn create(State(db): State<Db>, Extension(me): Extension<AuthUser>, Json(req): Json<NewInvoice>) -> Result<Json<InvoiceRow>> {
    if req.sale_id <= 0 || !crate::reports::valid_date(&req.due_date) {
        return Err(AppError::BadRequest("provide a valid sale_id and due_date (YYYY-MM-DD)".into()));
    }
    let mut tx = db.begin().await?;
    let sale: Option<(Option<i64>, i64, String)> = sqlx::query_as("SELECT customer_id,total_cents,payment_method FROM sales WHERE id=$1 AND business_id=$2 FOR UPDATE")
        .bind(req.sale_id).bind(me.business_id).fetch_optional(&mut *tx).await?;
    let (customer_id, total, payment_method) = sale.ok_or_else(|| AppError::NotFound("sale not found".into()))?;
    if payment_method != "credit" {
        return Err(AppError::BadRequest("only credit sales can be invoiced; paid cash/card/mobile sales are already settled".into()));
    }
    let customer_id = customer_id.ok_or_else(|| AppError::BadRequest("an invoice requires a sale linked to a customer".into()))?;
    let invoice_id: i64 = sqlx::query_scalar(
        "INSERT INTO invoices (sale_id,customer_id,due_date,total_cents,created_by) VALUES ($1,$2,$3::date,$4,$5) RETURNING id")
        .bind(req.sale_id).bind(customer_id).bind(&req.due_date).bind(total).bind(me.id)
        .fetch_one(&mut *tx).await?;
    let row = sqlx::query_as::<_, InvoiceRow>(&format!("{SELECT_INVOICES} WHERE i.id=$1 AND i.business_id=$2 GROUP BY i.id,c.name"))
        .bind(invoice_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "invoice.create", "invoice", Some(row.id),
        json!({"sale_id": row.sale_id, "customer_id": row.customer_id, "total_cents": row.total_cents, "due_date": row.due_date})).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn list(State(db): State<Db>, Extension(me): Extension<AuthUser>, Query(q): Query<InvoiceQuery>) -> Result<Json<Vec<InvoiceRow>>> {
    if q.status.as_deref().is_some_and(|s| !["paid","unpaid","overdue"].contains(&s)) {
        return Err(AppError::BadRequest("status must be paid, unpaid or overdue".into()));
    }
    // Aggregate filtering belongs in HAVING, not WHERE; build the query with a HAVING predicate.
    let sql = format!("{SELECT_INVOICES} WHERE i.business_id=$3 AND ($2::bigint IS NULL OR i.customer_id=$2) GROUP BY i.id,c.name HAVING ($1::text IS NULL OR CASE WHEN COALESCE(SUM(p.amount_cents),0)+(SELECT COALESCE(SUM(r.refund_cents),0) FROM sale_returns r WHERE r.sale_id=i.sale_id AND r.business_id=i.business_id)>=i.total_cents THEN 'paid' WHEN i.due_date<CURRENT_DATE THEN 'overdue' ELSE 'unpaid' END=$1) ORDER BY i.id DESC LIMIT 500");
    let rows = sqlx::query_as::<_, InvoiceRow>(&sql).bind(q.status).bind(q.customer_id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn detail(State(db): State<Db>, Extension(me): Extension<AuthUser>, Path(id): Path<i64>) -> Result<Json<serde_json::Value>> {
    let invoice = sqlx::query_as::<_, InvoiceRow>(&format!("{SELECT_INVOICES} WHERE i.id=$1 GROUP BY i.id,c.name"))
        .bind(id).bind(me.business_id).fetch_one(&db).await?;
    let payments: Vec<(i64,i64,String,Option<String>,String)> = sqlx::query_as(
        "SELECT id,amount_cents,payment_method,reference,to_char(received_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS') FROM invoice_payments WHERE invoice_id=$1 AND business_id=$2 ORDER BY id")
        .bind(id).bind(me.business_id).fetch_all(&db).await?;
    let payments: Vec<_> = payments.into_iter().map(|(id,amount_cents,payment_method,reference,received_at)| json!({
        "id":id,"amount_cents":amount_cents,"payment_method":payment_method,"reference":reference,"received_at":received_at
    })).collect();
    Ok(Json(json!({"invoice":invoice,"payments":payments})))
}

pub async fn add_payment(State(db): State<Db>, Extension(me): Extension<AuthUser>, Path(id): Path<i64>, idem: crate::idempotency::Key, Json(req): Json<NewPayment>) -> Result<Json<InvoiceRow>> {
    if req.amount_cents <= 0 { return Err(AppError::BadRequest("amount_cents must be greater than zero".into())); }
    if !["cash","card","mobile","bank"].contains(&req.payment_method.as_str()) {
        return Err(AppError::BadRequest("payment_method must be cash, card, mobile or bank".into()));
    }
    let reference = req.reference.map(|s| s.trim().chars().take(120).collect::<String>()).filter(|s| !s.is_empty());
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    let branch_id: Option<i64> = sqlx::query_scalar("SELECT s.branch_id FROM invoices i JOIN sales s ON s.id=i.sale_id WHERE i.id=$1 AND i.business_id=$2 FOR UPDATE")
        .bind(id).bind(me.business_id).fetch_optional(&mut *tx).await?;
    let branch_id = branch_id.ok_or_else(|| AppError::NotFound("invoice not found".into()))?;
    crate::auth::ensure_branch_access(&mut *tx, &me, branch_id).await?;
    let paid: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_cents),0)::BIGINT FROM invoice_payments WHERE invoice_id=$1 AND business_id=$2")
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let total: i64 = sqlx::query_scalar("SELECT total_cents FROM invoices WHERE id=$1 AND business_id=$2").bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let credited: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(r.refund_cents),0)::BIGINT FROM sale_returns r JOIN invoices i ON i.sale_id=r.sale_id WHERE i.id=$1 AND i.business_id=$2")
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let balance = (total - paid - credited).max(0);
    if req.amount_cents > balance { return Err(AppError::BadRequest(format!("payment exceeds outstanding balance of {balance} cents"))); }
    let cash_session_id = if req.payment_method == "cash" {
        Some(crate::till::open_session_id_for_branch_shared(&mut tx, me.id, branch_id).await?
            .ok_or_else(|| AppError::Conflict("open a till before recording a cash invoice payment".into()))?)
    } else { None };
    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO invoice_payments (invoice_id,amount_cents,payment_method,reference,received_by)
         VALUES ($1,$2,$3,$4,$5) RETURNING id")
        .bind(id).bind(req.amount_cents).bind(&req.payment_method).bind(&reference).bind(me.id)
        .fetch_one(&mut *tx).await?;
    if let Some(session_id) = cash_session_id {
        sqlx::query("INSERT INTO cash_movements (session_id,user_id,amount_cents,reason) VALUES ($1,$2,$3,$4)")
            .bind(session_id).bind(me.id).bind(req.amount_cents).bind(format!("Invoice #{} payment", id))
            .execute(&mut *tx).await?;
    }
    let payment_account = match req.payment_method.as_str() {
        "cash" => "1000",
        "card" | "mobile" | "bank" => "1010",
        _ => unreachable!("payment method validated above"),
    };
    let reference_key = format!("invoice-payment:{payment_id}");
    crate::accounting::post_system_journal(
        &mut tx, me.id, "invoice_payment", payment_id,
        &format!("Payment for customer invoice #{id}"), Some(&reference_key), vec![
            crate::accounting::SystemJournalLine {
                account_code: payment_account, description: Some("Customer payment".into()),
                debit_cents: req.amount_cents, credit_cents: 0,
            },
            crate::accounting::SystemJournalLine {
                account_code: "1100", description: Some("Accounts receivable settled".into()),
                debit_cents: 0, credit_cents: req.amount_cents,
            },
        ],
    ).await?;
    audit::log(&mut tx, Some(&me), "invoice.payment", "invoice", Some(id),
        json!({"amount_cents":req.amount_cents,"payment_method":req.payment_method,"reference":reference})).await?;
    let row = sqlx::query_as::<_, InvoiceRow>(&format!("{SELECT_INVOICES} WHERE i.id=$1 AND i.business_id=$2 GROUP BY i.id,c.name"))
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(row))
}
