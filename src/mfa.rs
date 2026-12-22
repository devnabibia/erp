//! Two-factor authentication endpoints and helpers, plus the idle-timeout setting.
//!   REQUIRE_MFA=admin,manager   roles that must enrol (they can only reach the enrolment endpoints until they do); "all" for everyone
//!   IDLE_TIMEOUT_SECS=7200      sessions end after this long without any request
use crate::{
    audit,
    auth::{self, AuthUser},
    db::Db,
    error::{AppError, Result},
    totp,
};
use axum::{
    extract::{ConnectInfo, Path, State},
    http::HeaderMap,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn required_for(role: &str) -> bool {
    std::env::var("REQUIRE_MFA")
        .unwrap_or_default()
        .split(',')
        .map(|r| r.trim().to_lowercase())
        .any(|r| !r.is_empty() && (r == role || r == "all"))
}
pub fn idle_secs() -> i64 {
    std::env::var("IDLE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(7200)
        .max(1)
}
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct MfaState {
    pub enabled: bool,
    pub secret: Option<String>,
    pub last_step: i64,
}

/// Reads the user's MFA state and locks the row, so two simultaneous sign-ins cannot both use the same code.
pub async fn lock_state(conn: &mut PgConnection, uid: i64) -> Result<MfaState> {
    let (enabled, secret, last_step): (bool, Option<String>, i64) = sqlx::query_as(
        "SELECT totp_enabled, totp_secret, totp_last_step FROM users WHERE id=$1 FOR UPDATE",
    )
    .bind(uid)
    .fetch_one(conn)
    .await?;
    Ok(MfaState {
        enabled,
        secret,
        last_step,
    })
}

/// Accepts a 6-digit authenticator code or a recovery code, and consumes it. The user's row must be locked in `conn`.
pub async fn consume_otp(
    conn: &mut PgConnection,
    uid: i64,
    st: &MfaState,
    otp: &str,
) -> Result<bool> {
    let o: String = otp
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_uppercase();
    if o.len() == 6 && o.bytes().all(|b| b.is_ascii_digit()) {
        let Some(secret) = &st.secret else {
            return Ok(false);
        };
        let Some(step) = totp::verify(secret, &o, now_secs(), st.last_step) else {
            return Ok(false);
        };
        sqlx::query("UPDATE users SET totp_last_step=$1 WHERE id=$2")
            .bind(step)
            .bind(uid)
            .execute(conn)
            .await?;
        return Ok(true);
    }
    if o.len() == 10 {
        let n = sqlx::query("UPDATE mfa_recovery_codes SET used_at = now() WHERE user_id=$1 AND code_hash=$2 AND used_at IS NULL")
            .bind(uid).bind(auth::token_hash(&o)).execute(conn).await?.rows_affected();
        return Ok(n == 1);
    }
    Ok(false)
}

/// Step 1 of enrolment: a fresh secret for the user's authenticator app. Nothing is enforced until `enable` proves it works.
pub async fn setup(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Value>> {
    let mut tx = db.begin().await?;
    let st = lock_state(&mut tx, me.id).await?;
    if st.enabled {
        return Err(AppError::Conflict(
            "two-factor authentication is already on; turn it off first".into(),
        ));
    }
    let secret = totp::new_secret();
    sqlx::query("UPDATE users SET totp_secret=$1, totp_last_step=0 WHERE id=$2")
        .bind(&secret)
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(
        json!({ "secret": secret, "otpauth_uri": totp::otpauth_uri(&secret, &me.username) }),
    ))
}

#[derive(Deserialize)]
pub struct CodeReq {
    code: String,
}

/// Step 2: the user types a code from the app; if it matches, 2FA turns on and ten recovery codes are shown once.
pub async fn enable(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(b): Json<CodeReq>,
) -> Result<Json<Value>> {
    let mut tx = db.begin().await?;
    let st = lock_state(&mut tx, me.id).await?;
    if st.enabled {
        return Err(AppError::Conflict(
            "two-factor authentication is already on".into(),
        ));
    }
    let secret = st
        .secret
        .ok_or_else(|| AppError::Conflict("start the setup first".into()))?;
    let code: String = b.code.chars().filter(|c| !c.is_whitespace()).collect();
    let step = totp::verify(&secret, &code, now_secs(), 0).ok_or_else(|| {
        AppError::BadRequest("that code is not right; check the app and try again".into())
    })?;
    sqlx::query("UPDATE users SET totp_enabled=TRUE, totp_last_step=$1 WHERE id=$2")
        .bind(step)
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM mfa_recovery_codes WHERE user_id=$1")
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    let codes = totp::new_recovery_codes();
    for c in &codes {
        let norm: String = c.chars().filter(|x| *x != '-').collect();
        sqlx::query("INSERT INTO mfa_recovery_codes (user_id, code_hash) VALUES ($1,$2)")
            .bind(me.id)
            .bind(auth::token_hash(&norm))
            .execute(&mut *tx)
            .await?;
    }
    audit::log(
        &mut tx,
        Some(&me),
        "mfa.enable",
        "user",
        Some(me.id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "recovery_codes": codes })))
}

#[derive(Deserialize)]
pub struct DisableReq {
    password: String,
    code: String,
}

/// Turning 2FA off needs the password AND a current code (or recovery code), so a stolen session alone cannot remove it.
pub async fn disable(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<DisableReq>,
) -> Result<Json<Value>> {
    let ip = crate::security::client_ip(&headers, peer);
    if let Some(secs) = crate::security::blocked(&db, &ip, &me.username).await? {
        return Err(AppError::TooMany(secs));
    }
    let phash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(me.id)
        .fetch_one(&db)
        .await?;
    let pw = b.password.clone();
    let pw_ok = tokio::task::spawn_blocking(move || auth::verify(&phash, &pw))
        .await
        .unwrap_or(false);
    let mut tx = db.begin().await?;
    let st = lock_state(&mut tx, me.id).await?;
    if !st.enabled {
        return Err(AppError::Conflict(
            "two-factor authentication is not on".into(),
        ));
    }
    let code_ok = pw_ok && consume_otp(&mut tx, me.id, &st, &b.code).await?;
    if !code_ok {
        tx.rollback().await?;
        crate::security::record_failure(&db, &ip, &me.username).await?;
        if let Ok(mut c) = db.acquire().await {
            let _ = audit::log(
                &mut c,
                Some(&me),
                "mfa.disable_failed",
                "user",
                Some(me.id),
                json!({"reason": if pw_ok { "wrong code" } else { "wrong password" }}),
            )
            .await;
        }
        return Err(AppError::BadRequest("password or code is incorrect".into()));
    }
    sqlx::query(
        "UPDATE users SET totp_enabled=FALSE, totp_secret=NULL, totp_last_step=0 WHERE id=$1",
    )
    .bind(me.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM mfa_recovery_codes WHERE user_id=$1")
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    audit::log(
        &mut tx,
        Some(&me),
        "mfa.disable",
        "user",
        Some(me.id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

/// Admin recovery for a lost phone: removes the user's 2FA and ends their sessions. They enrol again after signing in.
pub async fn admin_reset(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<Value>> {
    if id == me.id {
        return Err(AppError::Conflict(
            "turn off your own two-factor on the Account tab".into(),
        ));
    }
    let mut tx = db.begin().await?;
    let n = sqlx::query(
        "UPDATE users SET totp_enabled=FALSE, totp_secret=NULL, totp_last_step=0 WHERE id=$1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("user not found".into()));
    }
    sqlx::query("DELETE FROM mfa_recovery_codes WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::log(&mut tx, Some(&me), "mfa.reset", "user", Some(id), json!({})).await?;
    tx.commit().await?;
    Ok(Json(json!({ "reset": id })))
}
