//! Till sessions: open with a float, record cash paid in/out, close with a count.
//! Expected cash = float + cash sales - cash refunds + paid in - paid out. Variance = counted - expected.
//! Sales/returns/movements take a shared lock on the open session and closing takes an exclusive one, so a
//! sale can never slip into a till after it has been counted.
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
use serde_json::{json, Value};
use sqlx::{FromRow, PgConnection};

/// "Now" as UTC text, taken when the statement runs. `now()` would be the transaction's start time, i.e. before
/// closing had waited for in-flight sales, and could be earlier than sales that are included in the count.
const CLOCK: &str = "to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')";

/// Set REQUIRE_TILL=1 to refuse sales (and cash refunds) when the user has no open till.
pub fn required() -> bool {
    std::env::var("REQUIRE_TILL")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

#[derive(Serialize, FromRow)]
pub struct Session {
    id: i64,
    user_id: i64,
    branch_id: Option<i64>,
    opened_at: String,
    opening_float_cents: i64,
    closed_at: Option<String>,
    counted_cash_cents: Option<i64>,
    expected_cash_cents: Option<i64>,
    variance_cents: Option<i64>,
    note: Option<String>,
}
const SCOLS: &str = "id, user_id, branch_id, opened_at, opening_float_cents, closed_at, counted_cash_cents, expected_cash_cents, variance_cents, note";

#[derive(Serialize, FromRow)]
pub struct SessionRow {
    id: i64,
    user_id: i64,
    branch_id: Option<i64>,
    username: String,
    opened_at: String,
    opening_float_cents: i64,
    closed_at: Option<String>,
    counted_cash_cents: Option<i64>,
    expected_cash_cents: Option<i64>,
    variance_cents: Option<i64>,
}
const ROW_SQL: &str = "SELECT s.id, s.user_id, s.branch_id, u.username, s.opened_at, s.opening_float_cents, s.closed_at, \
    s.counted_cash_cents, s.expected_cash_cents, s.variance_cents FROM cash_sessions s JOIN users u ON u.id = s.user_id";

#[derive(Serialize)]
pub struct Totals {
    sales_count: i64,
    cash_sales_cents: i64,
    card_sales_cents: i64,
    mobile_sales_cents: i64,
    credit_sales_cents: i64,
    cash_refunds_cents: i64,
    other_refunds_cents: i64,
    paid_in_cents: i64,
    paid_out_cents: i64,
    expected_cash_cents: i64,
}

async fn totals(conn: &mut PgConnection, s: &Session) -> Result<Totals> {
    let by: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT payment_method, COUNT(*), COALESCE(SUM(total_cents),0)::BIGINT FROM sales WHERE session_id=$1 GROUP BY 1")
        .bind(s.id).fetch_all(&mut *conn).await?;
    let refunds: Vec<(String, i64)> = sqlx::query_as(
        "SELECT s.payment_method, COALESCE(SUM(r.refund_cents),0)::BIGINT FROM sale_returns r \
         JOIN sales s ON s.id = r.sale_id WHERE r.session_id=$1 GROUP BY 1",
    )
    .bind(s.id)
    .fetch_all(&mut *conn)
    .await?;
    let (paid_in, paid_out): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(CASE WHEN amount_cents > 0 THEN amount_cents END),0)::BIGINT, \
                COALESCE(-SUM(CASE WHEN amount_cents < 0 THEN amount_cents END),0)::BIGINT \
         FROM cash_movements WHERE session_id=$1",
    )
    .bind(s.id)
    .fetch_one(&mut *conn)
    .await?;
    let sales = |m: &str| by.iter().find(|x| x.0 == m).map(|x| x.2).unwrap_or(0);
    let cash_refunds = refunds
        .iter()
        .find(|x| x.0 == "cash")
        .map(|x| x.1)
        .unwrap_or(0);
    let other_refunds = refunds.iter().filter(|x| x.0 != "cash").try_fold(0_i64, |sum, x| {
        sum.checked_add(x.1)
            .ok_or_else(|| AppError::BadRequest("till refund total exceeds the supported limit".into()))
    })?;
    let sales_count = by.iter().try_fold(0_i64, |sum, x| {
        sum.checked_add(x.1)
            .ok_or_else(|| AppError::BadRequest("till sales count exceeds the supported limit".into()))
    })?;
    let expected_cash_cents = s.opening_float_cents
        .checked_add(sales("cash"))
        .and_then(|v| v.checked_sub(cash_refunds))
        .and_then(|v| v.checked_add(paid_in))
        .and_then(|v| v.checked_sub(paid_out))
        .ok_or_else(|| AppError::BadRequest("expected till cash exceeds the supported limit".into()))?;
    Ok(Totals { 
        sales_count,
        cash_sales_cents: sales("cash"),
        card_sales_cents: sales("card"),
        mobile_sales_cents: sales("mobile"),
        credit_sales_cents: sales("credit"),
        cash_refunds_cents: cash_refunds,
        other_refunds_cents: other_refunds,
        paid_in_cents: paid_in,
        paid_out_cents: paid_out,
        expected_cash_cents,
    })
}

/// The user's open till, locked in shared mode (held until the transaction ends).
pub async fn open_session_id_for_branch_shared(conn: &mut PgConnection, user_id: i64, branch_id: i64) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM cash_sessions WHERE user_id=$1 AND branch_id=$2 AND closed_at IS NULL FOR SHARE",
    )
    .bind(user_id).bind(branch_id)
    .fetch_optional(conn)
    .await?)
}

/// The user's active till for business-level cash entries that do not belong to a sale branch.
pub async fn open_session_id_shared(conn: &mut PgConnection, user_id: i64) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT id FROM cash_sessions WHERE user_id=$1 AND closed_at IS NULL FOR SHARE")
        .bind(user_id).fetch_optional(conn).await?)
}

#[derive(Deserialize)]
pub struct OpenReq {
    opening_float_cents: i64,
    branch_id: i64,
}

pub async fn open(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
    Json(b): Json<OpenReq>,
) -> Result<Json<Session>> {
    if b.opening_float_cents < 0 {
        return Err(AppError::BadRequest("opening float must be >= 0".into()));
    }
    let mut tx = db.begin().await?;
    crate::auth::ensure_branch_access(&mut tx, &u, b.branch_id).await?;
    let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active)")
        .bind(b.branch_id).fetch_one(&mut *tx).await?;
    if !active { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); }
    let s = sqlx::query_as::<_, Session>(&format!(
        "INSERT INTO cash_sessions (user_id, branch_id, opening_float_cents) VALUES ($1,$2,$3) RETURNING {SCOLS}"
    ))
    .bind(u.id)
    .bind(b.branch_id)
    .bind(b.opening_float_cents)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::Conflict("you already have an open till".into())
        }
        _ => e.into(),
    })?;
    audit::log(
        &mut tx,
        Some(&u),
        "till.open",
        "till_session",
        Some(s.id),
        json!({"opening_float_cents": b.opening_float_cents}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(s))
}

pub async fn current(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
) -> Result<Json<Value>> {
    let mut c = db.acquire().await?;
    let s = sqlx::query_as::<_, Session>(&format!(
        "SELECT {SCOLS} FROM cash_sessions WHERE user_id=$1 AND closed_at IS NULL"
    ))
    .bind(u.id)
    .fetch_optional(&mut *c)
    .await?;
    match s {
        None => Ok(Json(json!({ "open": false }))),
        Some(s) => {
            let t = totals(&mut c, &s).await?;
            Ok(Json(json!({ "open": true, "session": s, "totals": t })))
        }
    }
}

#[derive(Deserialize)]
pub struct MoveReq {
    direction: String,
    amount_cents: i64,
    reason: String,
}

pub async fn movement(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
    idem: crate::idempotency::Key, Json(b): Json<MoveReq>,
) -> Result<Json<Value>> {
    if b.amount_cents <= 0 {
        return Err(AppError::BadRequest("amount must be > 0".into()));
    }
    if b.reason.trim().is_empty() {
        return Err(AppError::BadRequest("a reason is required".into()));
    }
    crate::masters::check_len("reason", Some(&b.reason), 500)?;
    let signed = match b.direction.as_str() {
        "in" => b.amount_cents,
        "out" => -b.amount_cents,
        _ => {
            return Err(AppError::BadRequest(
                "direction must be 'in' or 'out'".into(),
            ))
        }
    };
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, u.id, &idem).await?;
    let branch_id: Option<i64> = sqlx::query_scalar("SELECT branch_id FROM cash_sessions WHERE user_id=$1 AND closed_at IS NULL")
        .bind(u.id).fetch_one(&mut *tx).await?;
    let branch_id = branch_id.ok_or_else(|| AppError::Conflict("your open till is a legacy unassigned session; close it and open a new till for a branch".into()))?;
    let sid = open_session_id_for_branch_shared(&mut tx, u.id, branch_id)
        .await?
        .ok_or_else(|| AppError::Conflict("open a till first".into()))?;
    sqlx::query("INSERT INTO cash_movements (session_id, user_id, amount_cents, reason) VALUES ($1,$2,$3,$4)")
        .bind(sid).bind(u.id).bind(signed).bind(b.reason.trim()).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(&u), "till.movement", "till_session", Some(sid),
        json!({"direction": b.direction, "amount_cents": b.amount_cents, "reason": b.reason.trim()})).await?;
    tx.commit().await?;
    current(State(db), Extension(u)).await
}

#[derive(Deserialize)]
pub struct CloseReq {
    counted_cash_cents: i64,
    note: Option<String>,
}

/// Close and count. Variance > 0 means over (more cash than expected), < 0 means short.
pub async fn close(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
    Json(b): Json<CloseReq>,
) -> Result<Json<Value>> {
    if b.counted_cash_cents < 0 {
        return Err(AppError::BadRequest("counted cash must be >= 0".into()));
    }
    let mut tx = db.begin().await?;
    // Do not wait forever behind a continuous stream of sales; the client can simply retry.
    sqlx::query("SET LOCAL lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    // Exclusive lock: waits for in-flight sales on this till, and makes later ones see it closed.
    let s = sqlx::query_as::<_, Session>(&format!(
        "SELECT {SCOLS} FROM cash_sessions WHERE user_id=$1 AND closed_at IS NULL FOR UPDATE"
    ))
    .bind(u.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::Conflict("you have no open till".into()))?;
    let t = totals(&mut tx, &s).await?;
    let note = b
        .note
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());
    let variance = b.counted_cash_cents.checked_sub(t.expected_cash_cents)
        .ok_or_else(|| AppError::BadRequest("till variance exceeds the supported limit".into()))?;
    let closed = sqlx::query_as::<_, Session>(&format!(
        "UPDATE cash_sessions SET closed_at = {CLOCK}, counted_cash_cents=$1, expected_cash_cents=$2, variance_cents=$3, note=$4, closed_by=$6 \
         WHERE id=$5 RETURNING {SCOLS}"))
        .bind(b.counted_cash_cents).bind(t.expected_cash_cents).bind(variance)
        .bind(note).bind(s.id).bind(u.id).fetch_one(&mut *tx).await?;
    audit::log(
        &mut tx,
        Some(&u),
        "till.close",
        "till_session",
        Some(s.id),
        json!({
        "expected_cash_cents": t.expected_cash_cents, "counted_cash_cents": b.counted_cash_cents,
        "variance_cents": variance}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "session": closed, "totals": t })))
}

#[derive(Deserialize)]
pub struct ForceCloseReq {
    counted_cash_cents: i64,
    reason: String,
}

/// A manager closes someone else's open till (e.g. the cashier left). Needs a count and a written reason; always audited.
pub async fn force_close(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(b): Json<ForceCloseReq>,
) -> Result<Json<Value>> {
    if b.counted_cash_cents < 0 {
        return Err(AppError::BadRequest("counted cash must be >= 0".into()));
    }
    let reason = b.reason.trim().to_string();
    if reason.is_empty() {
        return Err(AppError::BadRequest("a reason is required".into()));
    }
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    let s = sqlx::query_as::<_, Session>(&format!(
        "SELECT {SCOLS} FROM cash_sessions WHERE id=$1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    match s.branch_id {
        Some(branch_id) => crate::auth::ensure_branch_access(&mut tx, &me, branch_id).await?,
        None if matches!(me.role, crate::auth::Role::BusinessOwner | crate::auth::Role::Administrator | crate::auth::Role::Admin) => {},
        None => return Err(AppError::Forbidden),
    }
    if s.closed_at.is_some() {
        return Err(AppError::Conflict("that till is already closed".into()));
    }
    if s.user_id == me.id {
        return Err(AppError::Conflict(
            "use Close till for your own till".into(),
        ));
    }
    let t = totals(&mut tx, &s).await?;
    let variance = b.counted_cash_cents.checked_sub(t.expected_cash_cents)
        .ok_or_else(|| AppError::BadRequest("till variance exceeds the supported limit".into()))?;
    let note = format!("Force-closed by {}: {}", me.username, reason);
    let closed = sqlx::query_as::<_, Session>(&format!(
        "UPDATE cash_sessions SET closed_at = {CLOCK}, counted_cash_cents=$1, expected_cash_cents=$2, variance_cents=$3, note=$4, closed_by=$6 \
         WHERE id=$5 RETURNING {SCOLS}"))
        .bind(b.counted_cash_cents).bind(t.expected_cash_cents).bind(variance)
        .bind(&note).bind(s.id).bind(me.id).fetch_one(&mut *tx).await?;
    audit::log(&mut tx, Some(&me), "till.force_close", "till_session", Some(s.id), json!({
        "till_owner_id": s.user_id, "expected_cash_cents": t.expected_cash_cents, "counted_cash_cents": b.counted_cash_cents,
        "variance_cents": variance, "reason": reason})).await?;
    tx.commit().await?;
    Ok(Json(json!({ "session": closed, "totals": t })))
}

pub async fn mine(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
) -> Result<Json<Vec<SessionRow>>> {
    let rows = sqlx::query_as::<_, SessionRow>(&format!(
        "{ROW_SQL} WHERE s.user_id=$1 ORDER BY s.id DESC LIMIT 20"
    ))
    .bind(u.id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn all(State(db): State<Db>, Extension(u): Extension<AuthUser>) -> Result<Json<Vec<SessionRow>>> {
    let rows = sqlx::query_as::<_, SessionRow>(&format!("{ROW_SQL}
        WHERE (s.branch_id IS NOT NULL AND (
            EXISTS(SELECT 1 FROM user_branch_memberships m WHERE m.user_id=$1 AND m.branch_id=s.branch_id)
            OR EXISTS(SELECT 1 FROM users me WHERE me.id=$1 AND me.branch_id=s.branch_id)
            OR $2 IN ('admin','business_owner','administrator')
        )) OR (s.branch_id IS NULL AND $2 IN ('admin','business_owner','administrator'))
        ORDER BY s.id DESC LIMIT 100"))
        .bind(u.id).bind(u.role.as_str()).fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn detail(State(db): State<Db>, Extension(u): Extension<AuthUser>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let mut c = db.acquire().await?;
    let s = sqlx::query_as::<_, Session>(&format!("SELECT {SCOLS} FROM cash_sessions WHERE id=$1"))
        .bind(id)
        .fetch_one(&mut *c)
        .await?;
    match s.branch_id {
        Some(branch_id) => crate::auth::ensure_branch_access(&mut c, &u, branch_id).await?,
        None if matches!(u.role, crate::auth::Role::BusinessOwner | crate::auth::Role::Administrator | crate::auth::Role::Admin) => {},
        None => return Err(AppError::Forbidden),
    }
    let t = totals(&mut c, &s).await?;
    let username: String = sqlx::query_scalar("SELECT username FROM users WHERE id=$1")
        .bind(s.user_id)
        .fetch_one(&mut *c)
        .await?;
    let closed_by: Option<String> = sqlx::query_scalar(
        "SELECT u.username FROM cash_sessions s JOIN users u ON u.id = s.closed_by WHERE s.id=$1",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await?;
    let moves: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT m.amount_cents, m.reason, m.created_at, u.username FROM cash_movements m \
         JOIN users u ON u.id = m.user_id WHERE m.session_id=$1 ORDER BY m.id",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await?;
    Ok(Json(json!({
        "session": s, "username": username, "closed_by": closed_by, "totals": t,
        "movements": moves.into_iter().map(|(a, r, at, by)| json!({"amount_cents": a, "reason": r, "at": at, "by": by})).collect::<Vec<_>>(),
    })))
}
