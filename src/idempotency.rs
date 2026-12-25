//! Makes retries safe: a request repeated with the same Idempotency-Key is applied only once.
use crate::error::{AppError, Result};
use axum::{
    body::{to_bytes, Body},
    extract::Request,
    middleware::Next,
    response::{IntoResponse, Response},
    Extension,
};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

#[derive(Clone)]
pub struct Idem {
    key: String,
    hash: String,
}
pub type Key = Option<Extension<Idem>>;

/// Fingerprints requests that carry a key, so that a key reused for something else is refused.
pub async fn capture(req: Request, next: Next) -> Response {
    let Some(key) = req.headers().get("idempotency-key") else {
        return next.run(req).await;
    };
    let key = match key.to_str() {
        Ok(k) if (8..=100).contains(&k.len()) => k.to_string(),
        _ => return AppError::BadRequest("invalid Idempotency-Key".into()).into_response(),
    };
    let (mut parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 256 * 1024).await else {
        return AppError::BadRequest("request body is too large".into()).into_response();
    };
    let mut h = Sha256::new();
    h.update(parts.method.as_str());
    h.update(parts.uri.path());
    h.update(&bytes);
    let hash = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    parts.extensions.insert(Idem { key, hash });
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}

/// Call first inside the transaction. `Ok(Some(id))` means this request already succeeded and created `id`.
/// A simultaneous duplicate waits here until the first one commits or rolls back.
pub async fn claim(conn: &mut PgConnection, user_id: i64, idem: &Key) -> Result<Option<i64>> {
    let Some(Extension(i)) = idem else {
        return Ok(None);
    };
    let fresh = sqlx::query(
        "INSERT INTO idempotency_keys(user_id,key,request_hash) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(&i.key)
    .bind(&i.hash)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if fresh == 1 {
        return Ok(None);
    }
    let (hash, ref_id): (String, Option<i64>) = sqlx::query_as(
        "SELECT request_hash, ref_id FROM idempotency_keys WHERE user_id=$1 AND key=$2",
    )
    .bind(user_id)
    .bind(&i.key)
    .fetch_one(conn)
    .await?;
    match ref_id {
        Some(id) if hash == i.hash => Ok(Some(id)),
        _ => Err(already_recorded()),
    }
}

/// For actions that do not replay a result.
pub async fn once(conn: &mut PgConnection, user_id: i64, idem: &Key) -> Result<()> {
    match claim(conn, user_id, idem).await? {
        Some(_) => Err(already_recorded()),
        None => Ok(()),
    }
}

pub async fn remember(conn: &mut PgConnection, user_id: i64, idem: &Key, ref_id: i64) -> Result<()> {
    if let Some(Extension(i)) = idem {
        sqlx::query("UPDATE idempotency_keys SET ref_id=$3 WHERE user_id=$1 AND key=$2")
            .bind(user_id)
            .bind(&i.key)
            .bind(ref_id)
            .execute(conn)
            .await?;
    }
    Ok(())
}

fn already_recorded() -> AppError {
    AppError::Conflict("this was already recorded; refresh to see it".into())
}
