//! Operational expense records. Expenses are auditable and separate from till cash movements.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Query, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct NewExpense {
    category: String,
    description: String,
    amount_cents: i64,
    payment_method: String,
    reference: Option<String>,
}
#[derive(Deserialize)]
pub struct ExpenseQuery { from: Option<String>, to: Option<String>, category: Option<String>, limit: Option<i64> }
#[derive(Serialize, FromRow)]
pub struct Expense {
    id: i64, user_id: i64, username: String, category: String, description: String,
    amount_cents: i64, payment_method: String, reference: Option<String>, created_at: String,
}
const COLS: &str = "e.id,e.user_id,u.username,e.category,e.description,e.amount_cents,e.payment_method,e.reference,e.created_at";

fn clean(v: Option<String>, max: usize) -> Option<String> {
    v.map(|s| s.trim().chars().take(max).collect::<String>()).filter(|s| !s.is_empty())
}
fn date_ok(s: &str) -> bool { crate::reports::valid_date(s) }

pub async fn create(State(db): State<Db>, Extension(u): Extension<AuthUser>, idem: crate::idempotency::Key, Json(b): Json<NewExpense>) -> Result<Json<Expense>> {
    let category = b.category.trim();
    let description = b.description.trim();
    if category.is_empty() || category.chars().count() > 80 { return Err(AppError::BadRequest("category must be 1–80 characters".into())); }
    if description.is_empty() || description.chars().count() > 500 { return Err(AppError::BadRequest("description must be 1–500 characters".into())); }
    if b.amount_cents <= 0 { return Err(AppError::BadRequest("amount must be greater than zero".into())); }
    if !["cash","card","mobile","bank"].contains(&b.payment_method.as_str()) {
        return Err(AppError::BadRequest("payment_method must be cash, card, mobile or bank".into()));
    }
    let reference = clean(b.reference, 120);
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, u.id, &idem).await?;
    let cash_session_id = if b.payment_method == "cash" {
        Some(crate::till::open_session_id_shared(&mut tx, u.id).await?
            .ok_or_else(|| AppError::Conflict("open a till before recording a cash expense".into()))?)
    } else { None };
    let e = sqlx::query_as::<_, Expense>("INSERT INTO business_expenses(user_id,category,description,amount_cents,payment_method,reference)          VALUES($1,$2,$3,$4,$5,$6) RETURNING id,user_id,(SELECT username FROM users WHERE id=$1) AS username,category,description,amount_cents,payment_method,reference,created_at")
        .bind(u.id).bind(category).bind(description).bind(b.amount_cents).bind(&b.payment_method).bind(&reference)
        .fetch_one(&mut *tx).await?;
    if let Some(session_id) = cash_session_id {
        sqlx::query("INSERT INTO cash_movements (session_id,user_id,amount_cents,reason) VALUES ($1,$2,$3,$4)")
            .bind(session_id).bind(u.id).bind(-b.amount_cents).bind(format!("Expense: {}", description))
            .execute(&mut *tx).await?;
    }
    let payment_account = match b.payment_method.as_str() {
        "cash" => "1000",
        "card" | "mobile" | "bank" => "1010",
        _ => unreachable!("payment method validated above"),
    };
    let reference_key = format!("expense:{}", e.id);
    crate::accounting::post_system_journal(
        &mut tx, u.id, "business_expense", e.id, &format!("Expense: {}", e.description),
        Some(&reference_key), vec![
            crate::accounting::SystemJournalLine {
                account_code: "6000", description: Some(e.category.clone()),
                debit_cents: e.amount_cents, credit_cents: 0,
            },
            crate::accounting::SystemJournalLine {
                account_code: payment_account, description: Some("Expense payment".into()),
                debit_cents: 0, credit_cents: e.amount_cents,
            },
        ],
    ).await?;
    audit::log(&mut tx, Some(&u), "expense.create", "business_expense", Some(e.id), json!({
        "category":e.category,"amount_cents":e.amount_cents,"payment_method":e.payment_method,"reference":e.reference
    })).await?;
    tx.commit().await?;
    Ok(Json(e))
}

pub async fn list(State(db): State<Db>, Extension(me): Extension<AuthUser>, Query(q): Query<ExpenseQuery>) -> Result<Json<Vec<Expense>>> {
    let from=clean(q.from,10); let to=clean(q.to,10);
    for d in [&from,&to].into_iter().flatten() {
        if !date_ok(d) { return Err(AppError::BadRequest("dates must be real calendar dates like 2026-12-31".into())); }
    }
    if let (Some(a),Some(b))=(&from,&to) { if a>b { return Err(AppError::BadRequest("'from' must not be after 'to'".into())); } }
    let after: Option<String> = match &to {
        Some(t)=>Some(sqlx::query_scalar("SELECT to_char($1::date + 1,'YYYY-MM-DD')").bind(t).fetch_one(&db).await?),
        None=>None
    };
    let category=clean(q.category,80);
    let limit=q.limit.unwrap_or(200).clamp(1,500);
    let rows=sqlx::query_as::<_,Expense>(&format!("SELECT {COLS} FROM business_expenses e JOIN users u ON u.id=e.user_id         WHERE ($1::text IS NULL OR e.created_at >= $1) AND ($2::text IS NULL OR e.created_at < $2)         AND ($3::text IS NULL OR e.category=$3) AND e.business_id=$5 ORDER BY e.id DESC LIMIT $4"))
         .bind(from).bind(after).bind(category).bind(limit).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}

/// Compact expense totals for the manager dashboard.
pub async fn summary(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<serde_json::Value>> {
    let (today,total,count):(i64,i64,i64)=sqlx::query_as(
        "SELECT COALESCE(SUM(amount_cents) FILTER (WHERE LEFT(created_at,10)=to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD')),0)::BIGINT,          COALESCE(SUM(amount_cents),0)::BIGINT, COUNT(*)::BIGINT FROM business_expenses WHERE business_id=$1")
        .bind(me.business_id).fetch_one(&db).await?;
    Ok(Json(serde_json::json!({"expenses_today_cents":today,"expenses_total_cents":total,"expense_count":count})))
}
