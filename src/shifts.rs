//! Staff clock-in / clock-out shifts. One open shift per user; all state changes are audited.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Path, State}, Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(FromRow, serde::Serialize)]
pub struct Shift {
    id: i64, user_id: i64, username: String, started_at: String, ended_at: Option<String>,
    start_note: Option<String>, end_note: Option<String>, duration_seconds: Option<i64>,
}
const SELECT: &str = "SELECT s.id,s.user_id,u.username,s.started_at,s.ended_at,s.start_note,s.end_note,  CASE WHEN s.ended_at IS NULL THEN NULL ELSE GREATEST(0,  EXTRACT(EPOCH FROM (s.ended_at::timestamp - s.started_at::timestamp))::BIGINT) END AS duration_seconds  FROM staff_shifts s JOIN users u ON u.id=s.user_id";

#[derive(Deserialize)]
pub struct NoteReq { note: Option<String> }

pub async fn current(State(db): State<Db>, Extension(u): Extension<AuthUser>) -> Result<Json<Value>> {
    let row = sqlx::query_as::<_, Shift>(&format!("{SELECT} WHERE s.user_id=$1 AND s.ended_at IS NULL"))
        .bind(u.id).fetch_optional(&db).await?;
    Ok(Json(json!({"open": row.is_some(), "shift": row})))
}
pub async fn start(State(db): State<Db>, Extension(u): Extension<AuthUser>, Json(b): Json<NoteReq>) -> Result<Json<Shift>> {
    crate::masters::check_len("note", b.note.as_deref(), 500)?;
    let note = b.note.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut tx = db.begin().await?;
    let row = sqlx::query_as::<_, Shift>("INSERT INTO staff_shifts(user_id,start_note) VALUES($1,$2) RETURNING id,user_id,(SELECT username FROM users WHERE id=$1) AS username,started_at,ended_at,start_note,end_note,NULL::BIGINT AS duration_seconds")
        .bind(u.id).bind(&note).fetch_one(&mut *tx).await.map_err(|e| match &e {
            sqlx::Error::Database(d) if d.is_unique_violation() => AppError::Conflict("you already have an active shift".into()),
            _ => e.into(),
        })?;
    audit::log(&mut tx, Some(&u), "shift.start", "staff_shift", Some(row.id), json!({"note":note})).await?;
    tx.commit().await?;
    Ok(Json(row))
}
pub async fn end(State(db): State<Db>, Extension(u): Extension<AuthUser>, Json(b): Json<NoteReq>) -> Result<Json<Shift>> {
    crate::masters::check_len("note", b.note.as_deref(), 500)?;
    let note = b.note.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut tx = db.begin().await?;
    let row = sqlx::query_as::<_, Shift>("UPDATE staff_shifts s SET ended_at=to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS'),end_note=$2          FROM users u WHERE s.user_id=$1 AND s.user_id=u.id AND s.ended_at IS NULL          RETURNING s.id,s.user_id,u.username,s.started_at,s.ended_at,s.start_note,s.end_note,          GREATEST(0,EXTRACT(EPOCH FROM (s.ended_at::timestamp-s.started_at::timestamp))::BIGINT) AS duration_seconds")
        .bind(u.id).bind(&note).fetch_optional(&mut *tx).await?
        .ok_or_else(|| AppError::Conflict("you have no active shift to end".into()))?;
    audit::log(&mut tx, Some(&u), "shift.end", "staff_shift", Some(row.id), json!({"note":note,"duration_seconds":row.duration_seconds})).await?;
    tx.commit().await?;
    Ok(Json(row))
}
pub async fn mine(State(db): State<Db>, Extension(u): Extension<AuthUser>) -> Result<Json<Vec<Shift>>> {
    let rows=sqlx::query_as::<_,Shift>(&format!("{SELECT} WHERE s.user_id=$1 ORDER BY s.id DESC LIMIT 50"))
        .bind(u.id).fetch_all(&db).await?;
    Ok(Json(rows))
}
pub async fn all(State(db): State<Db>) -> Result<Json<Vec<Shift>>> {
    Ok(Json(sqlx::query_as::<_,Shift>(&format!("{SELECT} ORDER BY s.id DESC LIMIT 200")).fetch_all(&db).await?))
}
pub async fn detail(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<Shift>> {
    Ok(Json(sqlx::query_as::<_,Shift>(&format!("{SELECT} WHERE s.id=$1")).bind(id).fetch_one(&db).await?))
}
