//! Double-entry general ledger: manual posted journals and trial balance.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Query, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

/// Upper bound per manual journal line, far below BIGINT so that report totals cannot overflow.
const MAX_LINE_CENTS: i64 = 10_000_000_000_000;

#[derive(Serialize, FromRow)]
pub struct Account {
    id: i64,
    code: String,
    name: String,
    account_type: String,
    parent_id: Option<i64>,
    is_system: bool,
    active: bool,
}

#[derive(Deserialize)]
pub struct NewAccount {
    code: String,
    name: String,
    account_type: String,
    parent_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct NewJournal {
    entry_date: String,
    description: String,
    reference: Option<String>,
    lines: Vec<NewJournalLine>,
}

#[derive(Deserialize)]
pub struct NewJournalLine {
    account_id: i64,
    description: Option<String>,
    debit_cents: i64,
    credit_cents: i64,
}

#[derive(Deserialize)]
pub struct JournalQuery {
    from: Option<String>,
    to: Option<String>,
    limit: Option<i64>,
}

#[derive(Serialize, FromRow)]
pub struct JournalRow {
    id: i64,
    entry_date: String,
    description: String,
    reference: Option<String>,
    created_by: i64,
    username: String,
    debit_cents: i64,
    credit_cents: i64,
    created_at: String,
}

/// A single side of a system-generated journal entry.
pub struct SystemJournalLine {
    pub account_code: &'static str,
    pub description: Option<String>,
    pub debit_cents: i64,
    pub credit_cents: i64,
}

/// Post an operational event once, in the same transaction as its source record.
/// The unique source key makes retries harmless and keeps operational events auditable.
pub async fn post_system_journal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    created_by: i64,
    source_type: &str,
    source_id: i64,
    description: &str,
    reference: Option<&str>,
    lines: Vec<SystemJournalLine>,
) -> Result<()> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM journal_entries WHERE source_type=$1 AND source_id=$2 AND business_id=(SELECT business_id FROM users WHERE id=$3)",
    )
    .bind(source_type)
    .bind(source_id)
    .bind(created_by)
    .fetch_optional(&mut **tx)
    .await?;
    if existing.is_some() {
        return Ok(());
    }
    if lines.len() < 2 || lines.len() > 100 {
        return Err(AppError::BadRequest("system journal must contain between 2 and 100 lines".into()));
    }
    let mut debits = 0_i64;
    let mut credits = 0_i64;
    for line in &lines {
        if line.debit_cents < 0 || line.credit_cents < 0
            || (line.debit_cents == 0) == (line.credit_cents == 0) {
            return Err(AppError::BadRequest("invalid system journal line".into()));
        }
        debits = debits.checked_add(line.debit_cents)
            .ok_or_else(|| AppError::BadRequest("system journal debit total is too large".into()))?;
        credits = credits.checked_add(line.credit_cents)
            .ok_or_else(|| AppError::BadRequest("system journal credit total is too large".into()))?;
    }
    if debits == 0 || debits != credits {
        return Err(AppError::BadRequest("system journal is not balanced".into()));
    }
    let entry_id: i64 = sqlx::query_scalar(
        "INSERT INTO journal_entries(entry_date,description,reference,created_by,source_type,source_id)
         VALUES(CURRENT_DATE,$1,$2,$3,$4,$5) RETURNING id",
    )
    .bind(description)
    .bind(reference)
    .bind(created_by)
    .bind(source_type)
    .bind(source_id)
    .fetch_one(&mut **tx)
    .await?;
    for line in lines {
        let account_id: i64 = sqlx::query_scalar(
            "SELECT id FROM gl_accounts WHERE code=$1 AND active=TRUE AND business_id=(SELECT business_id FROM users WHERE id=$2)",
        )
        .bind(line.account_code)
        .bind(created_by)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::BadRequest(format!("required ledger account {} is missing or inactive", line.account_code)))?;
        sqlx::query(
            "INSERT INTO journal_lines(journal_entry_id,account_id,description,debit_cents,credit_cents)
             VALUES($1,$2,$3,$4,$5)",
        )
        .bind(entry_id)
        .bind(account_id)
        .bind(line.description)
        .bind(line.debit_cents)
        .bind(line.credit_cents)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn clean(value: Option<String>, max: usize) -> Option<String> {
    value.map(|s| s.trim().chars().take(max).collect::<String>())
        .filter(|s| !s.is_empty())
}

pub async fn accounts(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<Account>>> {
    let rows = sqlx::query_as::<_, Account>(
        "SELECT id,code,name,account_type,parent_id,is_system,active
         FROM gl_accounts WHERE business_id=$1 ORDER BY code")
        .bind(me.business_id)
        .fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn create_account(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(req): Json<NewAccount>,
) -> Result<Json<Account>> {
    let code = req.code.trim();
    let name = req.name.trim();
    if code.is_empty() || code.chars().count() > 20 || name.is_empty() || name.chars().count() > 120 {
        return Err(AppError::BadRequest("account code must be 1–20 characters and name 1–120 characters".into()));
    }
    if !["asset","liability","equity","income","expense"].contains(&req.account_type.as_str()) {
        return Err(AppError::BadRequest("account_type must be asset, liability, equity, income or expense".into()));
    }
    let mut tx = db.begin().await?;
    if let Some(parent_id) = req.parent_id {
        let parent_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM gl_accounts WHERE id=$1 AND business_id=$2)"
        ).bind(parent_id).bind(me.business_id).fetch_one(&mut *tx).await?;
        if !parent_exists {
            return Err(AppError::BadRequest("parent account does not exist in this business".into()));
        }
    }
    let row = sqlx::query_as::<_, Account>(
        "INSERT INTO gl_accounts(business_id,code,name,account_type,parent_id)
         VALUES($1,$2,$3,$4,$5)
         RETURNING id,code,name,account_type,parent_id,is_system,active")
        .bind(me.business_id).bind(code).bind(name).bind(&req.account_type).bind(req.parent_id)
        .fetch_one(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "ledger.account.create", "gl_account", Some(row.id),
        json!({"code":row.code,"name":row.name,"account_type":row.account_type})).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn journals(
    State(db): State<Db>,
    Query(q): Query<JournalQuery>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Vec<JournalRow>>> {
    let from = clean(q.from, 10);
    let to = clean(q.to, 10);
    for d in [&from, &to].into_iter().flatten() {
        if !crate::reports::valid_date(d) {
            return Err(AppError::BadRequest("dates must be real calendar dates like 2026-12-31".into()));
        }
    }
    if let (Some(a), Some(b)) = (&from, &to) {
        if a > b { return Err(AppError::BadRequest("'from' must not be after 'to'".into())); }
    }
    let after: Option<String> = match &to {
        Some(t) => Some(sqlx::query_scalar("SELECT to_char($1::date + 1,'YYYY-MM-DD')").bind(t).fetch_one(&db).await?),
        None => None,
    };
    let rows = sqlx::query_as::<_, JournalRow>(
        "SELECT j.id,to_char(j.entry_date,'YYYY-MM-DD') AS entry_date,j.description,j.reference,
                j.created_by,u.username,
                COALESCE(SUM(l.debit_cents),0)::BIGINT AS debit_cents,
                COALESCE(SUM(l.credit_cents),0)::BIGINT AS credit_cents,
                j.created_at
         FROM journal_entries j
         JOIN users u ON u.id=j.created_by
         JOIN journal_lines l ON l.journal_entry_id=j.id
         WHERE ($1::text IS NULL OR j.entry_date >= $1::date)
           AND ($2::text IS NULL OR j.entry_date < $2::date)
           AND j.business_id=$4 AND u.business_id=$4 AND l.business_id=$4
         GROUP BY j.id,u.username
         ORDER BY j.entry_date DESC,j.id DESC LIMIT $3")
        .bind(from).bind(after).bind(q.limit.unwrap_or(200).clamp(1,500)).bind(me.business_id)
        .fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn create_journal(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    idem: crate::idempotency::Key, Json(req): Json<NewJournal>,
) -> Result<Json<JournalRow>> {
    let description = req.description.trim();
    if !crate::reports::valid_date(&req.entry_date) {
        return Err(AppError::BadRequest("entry_date must be a real calendar date (YYYY-MM-DD)".into()));
    }
    if description.is_empty() || description.chars().count() > 500 {
        return Err(AppError::BadRequest("description must be 1–500 characters".into()));
    }
    if req.lines.len() < 2 || req.lines.len() > 100 {
        return Err(AppError::BadRequest("a journal entry must contain between 2 and 100 lines".into()));
    }
    let reference = clean(req.reference, 120);
    let mut debit_total = 0_i64;
    let mut credit_total = 0_i64;
    for line in &req.lines {
        if line.account_id <= 0 || line.debit_cents < 0 || line.credit_cents < 0
            || (line.debit_cents == 0) == (line.credit_cents == 0) {
            return Err(AppError::BadRequest("each line must have a valid account and exactly one positive debit or credit".into()));
        }
        if line.debit_cents > MAX_LINE_CENTS || line.credit_cents > MAX_LINE_CENTS {
            return Err(AppError::BadRequest("journal line amount is too large".into()));
        }
        debit_total = debit_total.checked_add(line.debit_cents)
            .ok_or_else(|| AppError::BadRequest("journal debit total is too large".into()))?;
        credit_total = credit_total.checked_add(line.credit_cents)
            .ok_or_else(|| AppError::BadRequest("journal credit total is too large".into()))?;
    }
    if debit_total == 0 || debit_total != credit_total {
        return Err(AppError::BadRequest("journal entry is not balanced: total debits must equal total credits".into()));
    }

    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    for line in &req.lines {
        let active: bool = sqlx::query_scalar("SELECT active FROM gl_accounts WHERE id=$1 AND business_id=$2")
            .bind(line.account_id).bind(me.business_id).fetch_optional(&mut *tx).await?
            .ok_or_else(|| AppError::BadRequest(format!("account {} does not exist", line.account_id)))?;
        if !active {
            return Err(AppError::BadRequest(format!("account {} is inactive", line.account_id)));
        }
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO journal_entries(entry_date,description,reference,created_by)
         VALUES($1::date,$2,$3,$4) RETURNING id")
        .bind(&req.entry_date).bind(description).bind(&reference).bind(me.id)
        .fetch_one(&mut *tx).await?;
    for line in &req.lines {
        let line_description = clean(line.description.clone(), 250);
        sqlx::query(
            "INSERT INTO journal_lines(journal_entry_id,account_id,description,debit_cents,credit_cents)
             VALUES($1,$2,$3,$4,$5)")
            .bind(id).bind(line.account_id).bind(line_description)
            .bind(line.debit_cents).bind(line.credit_cents)
            .execute(&mut *tx).await?;
    }
    audit::log(&mut tx, Some(&me), "ledger.journal.post", "journal_entry", Some(id),
        json!({"entry_date":req.entry_date,"debit_cents":debit_total,"credit_cents":credit_total,"line_count":req.lines.len()})).await?;
    let row = sqlx::query_as::<_, JournalRow>(
        "SELECT j.id,to_char(j.entry_date,'YYYY-MM-DD') AS entry_date,j.description,j.reference,
                j.created_by,u.username,
                COALESCE(SUM(l.debit_cents),0)::BIGINT AS debit_cents,
                COALESCE(SUM(l.credit_cents),0)::BIGINT AS credit_cents,j.created_at
         FROM journal_entries j JOIN users u ON u.id=j.created_by
         JOIN journal_lines l ON l.journal_entry_id=j.id
         WHERE j.id=$1 AND j.business_id=$2 AND u.business_id=$2 AND l.business_id=$2 GROUP BY j.id,u.username")
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn journal_detail(
    State(db): State<Db>,
    axum::extract::Path(id): axum::extract::Path<i64>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<serde_json::Value>> {
    let entry = sqlx::query_as::<_, JournalRow>(
        "SELECT j.id,to_char(j.entry_date,'YYYY-MM-DD') AS entry_date,j.description,j.reference,
                j.created_by,u.username,
                COALESCE(SUM(l.debit_cents),0)::BIGINT AS debit_cents,
                COALESCE(SUM(l.credit_cents),0)::BIGINT AS credit_cents,j.created_at
         FROM journal_entries j JOIN users u ON u.id=j.created_by
         JOIN journal_lines l ON l.journal_entry_id=j.id
         WHERE j.id=$1 AND j.business_id=$2 AND u.business_id=$2 AND l.business_id=$2 GROUP BY j.id,u.username")
        .bind(id).bind(me.business_id).fetch_one(&db).await?;
    let lines: Vec<serde_json::Value> = sqlx::query_as::<_, (i64,i64,String,String,Option<String>,i64,i64)>(
        "SELECT l.id,l.account_id,a.code,a.name,l.description,l.debit_cents,l.credit_cents
         FROM journal_lines l JOIN gl_accounts a ON a.id=l.account_id
         WHERE l.journal_entry_id=$1 AND l.business_id=$2 AND a.business_id=$2 ORDER BY l.id")
        .bind(id).bind(me.business_id).fetch_all(&db).await?
        .into_iter().map(|(id,account_id,code,account_name,description,debit_cents,credit_cents)| {
            json!({"id":id,"account_id":account_id,"account_code":code,"account_name":account_name,
                   "description":description,"debit_cents":debit_cents,"credit_cents":credit_cents})
        }).collect();
    Ok(Json(json!({"entry":entry,"lines":lines})))
}

pub async fn trial_balance(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<serde_json::Value>>> {
    let rows: Vec<(i64,String,String,String,i64,i64)> = sqlx::query_as(
        "SELECT a.id,a.code,a.name,a.account_type,
                COALESCE(SUM(l.debit_cents),0)::BIGINT AS debits,
                COALESCE(SUM(l.credit_cents),0)::BIGINT AS credits
         FROM gl_accounts a
         LEFT JOIN journal_lines l ON l.account_id=a.id
         LEFT JOIN journal_entries j ON j.id=l.journal_entry_id AND j.status='posted' AND j.business_id=$1
         WHERE a.business_id=$1
         GROUP BY a.id ORDER BY a.code")
        .bind(me.business_id)
        .fetch_all(&db).await?;
    let result: Vec<_> = rows.into_iter().map(|(id,code,name,account_type,debits,credits)| {
        let balance = match account_type.as_str() {
            "asset" | "expense" => debits - credits,
            _ => credits - debits,
        };
        json!({"account_id":id,"code":code,"name":name,"account_type":account_type,
               "debits_cents":debits,"credits_cents":credits,"balance_cents":balance})
    }).collect();
    Ok(Json(result))
}


#[derive(Deserialize)]
pub struct BalanceSheetQuery {
    as_of: Option<String>,
}

#[derive(Deserialize)]
pub struct IncomeStatementQuery {
    from: Option<String>,
    to: Option<String>,
}

fn statement_date(value: Option<String>, fallback: String) -> Result<String> {
    let value = value.filter(|s| !s.trim().is_empty()).unwrap_or(fallback);
    if !crate::reports::valid_date(&value) {
        return Err(AppError::BadRequest("dates must be real calendar dates like 2026-12-31".into()));
    }
    Ok(value)
}

/// Balance sheet at a date. Current earnings are shown separately in equity;
/// this is a management report, not a period-close or statutory statement.
pub async fn balance_sheet(
    State(db): State<Db>,
    Query(q): Query<BalanceSheetQuery>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<serde_json::Value>> {
    let today: String = sqlx::query_scalar(
        "SELECT to_char((now() AT TIME ZONE 'UTC')::date,'YYYY-MM-DD')",
    ).fetch_one(&db).await?;
    let as_of = statement_date(q.as_of, today)?;
    let rows: Vec<(i64,String,String,String,i64,i64)> = sqlx::query_as(
        "SELECT a.id,a.code,a.name,a.account_type,
                COALESCE(SUM(l.debit_cents),0)::BIGINT,
                COALESCE(SUM(l.credit_cents),0)::BIGINT
         FROM gl_accounts a
         LEFT JOIN (
             SELECT l.account_id,l.debit_cents,l.credit_cents,l.business_id
             FROM journal_lines l
             JOIN journal_entries j ON j.id=l.journal_entry_id
             WHERE j.status='posted' AND j.entry_date <= $1::date AND j.business_id=$2 AND l.business_id=$2
         ) l ON l.account_id=a.id AND l.business_id=a.business_id
         WHERE a.business_id=$2
         GROUP BY a.id ORDER BY a.code",
    ).bind(&as_of).bind(me.business_id).fetch_all(&db).await?;

    let mut assets = Vec::new();
    let mut liabilities = Vec::new();
    let mut equity = Vec::new();
    let mut income_cents = 0_i64;
    let mut expenses_cents = 0_i64;
    let mut assets_cents = 0_i64;
    let mut liabilities_cents = 0_i64;
    let mut equity_cents = 0_i64;
    for (id,code,name,kind,debits,credits) in rows {
        let balance = match kind.as_str() {
            "asset" | "expense" => debits - credits,
            _ => credits - debits,
        };
        let item = json!({"account_id":id,"code":code,"name":name,"balance_cents":balance});
        match kind.as_str() {
            "asset" => { assets_cents += balance; assets.push(item); }
            "liability" => { liabilities_cents += balance; liabilities.push(item); }
            "equity" => { equity_cents += balance; equity.push(item); }
            "income" => { income_cents += balance; }
            "expense" => { expenses_cents += balance; }
            _ => {}
        }
    }
    let current_earnings = income_cents - expenses_cents;
    let total_equity = equity_cents + current_earnings;
    Ok(Json(json!({
        "as_of":as_of,
        "assets":assets,
        "liabilities":liabilities,
        "equity":equity,
        "current_earnings_cents":current_earnings,
        "totals":{
            "assets_cents":assets_cents,
            "liabilities_cents":liabilities_cents,
            "equity_cents":equity_cents,
            "current_earnings_cents":current_earnings,
            "total_equity_cents":total_equity,
            "liabilities_and_equity_cents":liabilities_cents + total_equity,
            "difference_cents":assets_cents - liabilities_cents - total_equity
        }
    })))
}

/// Income statement over an inclusive UTC date range.
pub async fn income_statement(
    State(db): State<Db>,
    Query(q): Query<IncomeStatementQuery>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<serde_json::Value>> {
    let (default_from,default_to):(String,String) = sqlx::query_as(
        "SELECT to_char(date_trunc('month',now() AT TIME ZONE 'UTC')::date,'YYYY-MM-DD'),
                to_char((now() AT TIME ZONE 'UTC')::date,'YYYY-MM-DD')",
    ).fetch_one(&db).await?;
    let from = statement_date(q.from,default_from)?;
    let to = statement_date(q.to,default_to)?;
    if from > to {
        return Err(AppError::BadRequest("'from' must not be after 'to'".into()));
    }
    let rows: Vec<(i64,String,String,String,i64,i64)> = sqlx::query_as(
        "SELECT a.id,a.code,a.name,a.account_type,
                COALESCE(SUM(l.debit_cents),0)::BIGINT,
                COALESCE(SUM(l.credit_cents),0)::BIGINT
         FROM gl_accounts a
         LEFT JOIN (
             SELECT l.account_id,l.debit_cents,l.credit_cents,l.business_id
             FROM journal_lines l
             JOIN journal_entries j ON j.id=l.journal_entry_id
             WHERE j.status='posted' AND j.entry_date >= $1::date AND j.entry_date < ($2::date + 1) AND j.business_id=$3 AND l.business_id=$3
         ) l ON l.account_id=a.id AND l.business_id=a.business_id
         WHERE a.business_id=$3 AND a.account_type IN ('income','expense')
         GROUP BY a.id ORDER BY a.account_type,a.code",
    ).bind(&from).bind(&to).bind(me.business_id).fetch_all(&db).await?;
    let mut income = Vec::new();
    let mut expenses = Vec::new();
    let mut revenue_cents = 0_i64;
    let mut expenses_cents = 0_i64;
    for (id,code,name,kind,debits,credits) in rows {
        let balance = if kind == "income" { credits - debits } else { debits - credits };
        let item = json!({"account_id":id,"code":code,"name":name,"amount_cents":balance});
        if kind == "income" {
            revenue_cents += balance;
            income.push(item);
        } else {
            expenses_cents += balance;
            expenses.push(item);
        }
    }
    Ok(Json(json!({
        "from":from,"to":to,"income":income,"expenses":expenses,
        "totals":{"revenue_cents":revenue_cents,"expenses_cents":expenses_cents,
                  "net_profit_cents":revenue_cents-expenses_cents}
    })))
}
