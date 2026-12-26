use crate::{auth, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{
    extract::{ConnectInfo, State},
    http::HeaderMap,
    Extension, Json,
};
use std::{net::SocketAddr, sync::OnceLock};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct EmailBody { email: String }
#[derive(Deserialize)]
pub struct SetEmail { email: String, password: String }
#[derive(Deserialize)]
pub struct ResetBody { token: String, password: String }

fn valid_email(s: &str) -> bool {
    let mut p=s.split('@'); let a=p.next().unwrap_or(""); let b=p.next().unwrap_or("");
    p.next().is_none() && !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.') && s.len()<=254 && !s.chars().any(char::is_whitespace)
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn mail_client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default()
    })
}

/// Always answers the same way, and as quickly, whether or not the address has an account.
pub async fn forgot(
    State(db): State<Db>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Extension(crate::Business(business)): Extension<crate::Business>,
    Json(b): Json<EmailBody>,
) -> Result<Json<Value>> {
    let email = b.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(AppError::BadRequest("Enter a valid email address".into()));
    }
    let base = std::env::var("APP_BASE_URL")
        .map_err(|_| AppError::BadRequest("APP_BASE_URL is not configured".into()))?;
    let key = std::env::var("RESEND_API_KEY")
        .map_err(|_| AppError::BadRequest("RESEND_API_KEY is not configured".into()))?;
    let ip = crate::security::client_ip(&headers, peer);
    if !crate::security::allow(&db, &format!("fp-ip:{ip}"), 20).await? {
        return Err(AppError::TooMany(900));
    }
    // Per address, silently: stops someone filling a victim's inbox.
    if crate::security::allow(&db, &format!("fp-mail:{email}"), 3).await? {
        tokio::spawn(async move {
            if send_reset(&db, &email, &base, &key, &business).await.is_err() {
                eprintln!("password reset email could not be sent; check the database and Resend settings");
            }
        });
    }
    Ok(Json(json!({"ok":true,"message":"If that email belongs to an active account, a reset link has been sent."})))
}

async fn send_reset(db: &Db, email: &str, base: &str, key: &str, business: &str) -> Result<()> {
    let user: Option<(i64, String)> =
        sqlx::query_as("SELECT id,username FROM users WHERE lower(email)=$1 AND active=TRUE")
            .bind(email)
            .fetch_optional(db)
            .await?;
    let Some((uid, username)) = user else { return Ok(()) };
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|v| format!("{v:02x}")).collect();
    let from = std::env::var("RESEND_FROM_EMAIL").unwrap_or_else(|_| "no-reply@nabibia.co.ke".into());
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL")
        .bind(uid)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO password_reset_tokens(user_id,token_hash,expires_at) VALUES($1,$2,now()+interval '30 minutes')")
        .bind(uid)
        .bind(auth::token_hash(&token))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let link = format!("{}/?b={}&reset={}", base.trim_end_matches('/'), business, token);
    let response = mail_client()
        .post("https://api.resend.com/emails")
        .bearer_auth(key)
        .json(&json!({
            "from": format!("Nabibia One <{from}>"), "to": [email], "subject": "Reset your Nabibia One password",
            "html": format!("<p>Hello {},</p><p>Use the link below to reset your Nabibia One password. It expires in 30 minutes and works once.</p><p><a href=\"{}\">Reset password</a></p><p>If you did not request this, ignore this email.</p>", escape_html(&username), escape_html(&link))
        }))
        .send()
        .await
        .map_err(|_| AppError::Busy)?;
    if !response.status().is_success() {
        return Err(AppError::Busy);
    }
    Ok(())
}

pub async fn reset(State(db): State<Db>, Json(b): Json<ResetBody>) -> Result<Json<Value>> {
    if b.token.len()!=64 || !b.token.bytes().all(|x|x.is_ascii_hexdigit()) { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); }
    let row: Option<(i64,String)>=sqlx::query_as("SELECT t.user_id,u.username FROM password_reset_tokens t JOIN users u ON u.id=t.user_id WHERE t.token_hash=$1 AND t.used_at IS NULL AND t.expires_at>now() AND u.active=TRUE").bind(auth::token_hash(&b.token)).fetch_optional(&db).await?;
    let Some((uid,username))=row else { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); };
    auth::check_password(&b.password,&username)?;
    let pw=b.password.clone();
    let slot=crate::limits::hash_permit().await?;
    let (hash,_)=crate::limits::hashing(slot,move||auth::hash_password(&pw)).await?;
    let hash=hash?;
    let mut tx=db.begin().await?;
    let used=sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now()").bind(auth::token_hash(&b.token)).execute(&mut *tx).await?.rows_affected();
    if used!=1 { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); }
    sqlx::query("UPDATE users SET password_hash=$1 WHERE id=$2").bind(hash).bind(uid).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(uid).execute(&mut *tx).await?;
    sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL").bind(uid).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}

/// Changing where reset links go needs the password: a borrowed session must not become a taken-over account.
pub async fn set_email(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<SetEmail>,
) -> Result<Json<Value>> {
    let email = b.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(AppError::BadRequest("Enter a valid email address".into()));
    }
    auth::require_password(&db, &me, peer, &headers, &b.password, "user.email_change_failed").await?;
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE users SET email=$1 WHERE id=$2").bind(email).bind(me.id).execute(&mut *tx).await?;
    // Links already sent to the old address stop working.
    sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL").bind(me.id).execute(&mut *tx).await?;
    crate::audit::log(&mut tx, Some(&me), "user.email_change", "user", Some(me.id), json!({})).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
