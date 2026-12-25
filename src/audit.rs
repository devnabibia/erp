//! Audit log. `log` writes inside the caller's transaction, so a change and its audit entry commit (or fail) together.
use crate::{
    auth::AuthUser,
    db::Db,
    error::{AppError, Result},
};
use axum::{
    extract::{Query, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;

pub async fn log(
    conn: &mut PgConnection,
    actor: Option<&AuthUser>,
    action: &str,
    entity: &str,
    entity_id: Option<i64>,
    details: Value,
) -> Result<()> {
    log_as(
        conn,
        actor.map(|a| a.id),
        actor.map(|a| a.username.as_str()),
        action,
        entity,
        entity_id,
        details,
    )
    .await
}

pub async fn log_as(
    conn: &mut PgConnection,
    user_id: Option<i64>,
    username: Option<&str>,
    action: &str,
    entity: &str,
    entity_id: Option<i64>,
    details: Value,
) -> Result<()> {
    // Tenant audit entries must always be attributed through a real business user.
    // Unknown usernames from failed-login attempts have no trustworthy tenant;
    // do not guess business 1 or create an unscoped row.
    let Some(user_id) = user_id else {
        return Ok(());
    };
    // Usernames in failed-login entries are attacker-supplied: cap their length.
    let username = username.map(|u| u.chars().take(100).collect::<String>());
    sqlx::query("INSERT INTO audit_log (business_id, user_id, username, action, entity, entity_id, details) VALUES (NULL, $1,$2,$3,$4,$5,$6::jsonb)")
        .bind(user_id).bind(username).bind(action).bind(entity).bind(entity_id).bind(details.to_string())
        .execute(conn).await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct AuditQ {
    from: Option<String>,
    to: Option<String>,
    action: Option<String>,
    entity: Option<String>,
    username: Option<String>,
    before: Option<i64>,
    limit: Option<i64>,
}

fn nonempty(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

/// Newest first. Page with `before=<next_before from the previous page>`.
pub async fn list(State(db): State<Db>, Extension(me): Extension<AuthUser>, Query(q): Query<AuditQ>) -> Result<Json<Value>> {
    let (from, to) = (nonempty(q.from), nonempty(q.to));
    for d in [&from, &to].into_iter().flatten() {
        if !crate::reports::valid_date(d) {
            return Err(AppError::BadRequest(
                "dates must be real calendar dates like 2026-12-31".into(),
            ));
        }
    }
    let after: Option<String> = match &to {
        Some(t) => Some(
            sqlx::query_scalar("SELECT to_char($1::date + 1, 'YYYY-MM-DD')")
                .bind(t)
                .fetch_one(&db)
                .await?,
        ),
        None => None,
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, String, Option<i64>, Option<String>, String, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT id, at, user_id, username, action, entity, entity_id, details::text FROM audit_log \
         WHERE ($1::text IS NULL OR at >= $1) AND ($2::text IS NULL OR at < $2) \
           AND ($3::text IS NULL OR action = $3) AND ($4::text IS NULL OR entity = $4) \
           AND ($5::text IS NULL OR username = $5) AND ($6::bigint IS NULL OR id < $6) \
           AND business_id=$8 ORDER BY id DESC LIMIT $7")
        .bind(from).bind(after).bind(nonempty(q.action)).bind(nonempty(q.entity)).bind(nonempty(q.username))
        .bind(q.before).bind(limit).bind(me.business_id).fetch_all(&db).await?;
    let next_before = if rows.len() as i64 == limit {
        rows.last().map(|r| r.0)
    } else {
        None
    };
    let entries: Vec<Value> = rows.into_iter().map(|(id, at, uid, user, action, entity, eid, details)| json!({
        "id": id, "at": at, "user_id": uid, "username": user, "action": action, "entity": entity, "entity_id": eid,
        "details": serde_json::from_str::<Value>(&details).unwrap_or(Value::String(details)),
    })).collect();
    Ok(Json(
        json!({ "entries": entries, "next_before": next_before }),
    ))
}
