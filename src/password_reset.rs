use crate::{auth, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::State, Extension, Json};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct EmailBody { email: String }
#[derive(Deserialize)]
pub struct ResetBody { token: String, password: String }

fn valid_email(s: &str) -> bool {
    let mut p=s.split('@'); let a=p.next().unwrap_or(""); let b=p.next().unwrap_or("");
    p.next().is_none() && !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.') && s.len()<=254 && !s.chars().any(char::is_whitespace)
}

pub async fn forgot(State(db): State<Db>, Json(b): Json<EmailBody>) -> Result<Json<Value>> {
    let email=b.email.trim().to_lowercase();
    if !valid_email(&email) { return Err(AppError::BadRequest("Enter a valid email address".into())); }
    let user: Option<(i64,String)> = sqlx::query_as("SELECT id,username FROM users WHERE lower(email)=$1 AND active=TRUE").bind(&email).fetch_optional(&db).await?;
    if let Some((uid,username))=user {
        let mut bytes=[0u8;32]; OsRng.fill_bytes(&mut bytes);
        let token: String=bytes.iter().map(|v|format!("{v:02x}")).collect();
        let base=std::env::var("APP_BASE_URL").map_err(|_|AppError::BadRequest("APP_BASE_URL is not configured".into()))?;
        let key=std::env::var("RESEND_API_KEY").map_err(|_|AppError::BadRequest("RESEND_API_KEY is not configured".into()))?;
        let from=std::env::var("RESEND_FROM_EMAIL").unwrap_or_else(|_|"no-reply@nabibia.co.ke".into());
        sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL").bind(uid).execute(&db).await?;
        sqlx::query("INSERT INTO password_reset_tokens(user_id,token_hash,expires_at) VALUES($1,$2,now()+interval '30 minutes')").bind(uid).bind(auth::token_hash(&token)).execute(&db).await?;
        let link=format!("{}/?reset={}",base.trim_end_matches('/'),token);
        let response=reqwest::Client::new().post("https://api.resend.com/emails").bearer_auth(key).json(&json!({
            "from":format!("Nabibia One <{}>",from),"to":[email],"subject":"Reset your Nabibia One password",
            "html":format!("<p>Hello {},</p><p>Use the link below to reset your Nabibia One password. It expires in 30 minutes and works once.</p><p><a href=\"{}\">Reset password</a></p><p>If you did not request this, ignore this email.</p>",username,link)
        })).send().await.map_err(|_|AppError::BadRequest("Could not send reset email. Check Resend configuration.".into()))?;
        if !response.status().is_success() { return Err(AppError::BadRequest("Resend rejected the email. Verify the sender domain and API key.".into())); }
    }
    Ok(Json(json!({"ok":true,"message":"If that email belongs to an active account, a reset link has been sent."})))
}

pub async fn reset(State(db): State<Db>, Json(b): Json<ResetBody>) -> Result<Json<Value>> {
    if b.token.len()!=64 || !b.token.bytes().all(|x|x.is_ascii_hexdigit()) { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); }
    let row: Option<(i64,String)>=sqlx::query_as("SELECT t.user_id,u.username FROM password_reset_tokens t JOIN users u ON u.id=t.user_id WHERE t.token_hash=$1 AND t.used_at IS NULL AND t.expires_at>now() AND u.active=TRUE").bind(auth::token_hash(&b.token)).fetch_optional(&db).await?;
    let Some((uid,username))=row else { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); };
    auth::check_password(&b.password,&username)?;
    let pw=b.password.clone();
    let hash=tokio::task::spawn_blocking(move||auth::hash_password(&pw)).await.map_err(|_|AppError::BadRequest("Password hashing failed".into()))??;
    let mut tx=db.begin().await?;
    let used=sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now()").bind(auth::token_hash(&b.token)).execute(&mut *tx).await?.rows_affected();
    if used!=1 { return Err(AppError::BadRequest("Reset link is invalid or expired".into())); }
    sqlx::query("UPDATE users SET password_hash=$1 WHERE id=$2").bind(hash).bind(uid).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(uid).execute(&mut *tx).await?;
    sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL").bind(uid).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}

pub async fn set_email(State(db): State<Db>, Extension(me): Extension<AuthUser>, Json(b): Json<EmailBody>) -> Result<Json<Value>> {
    let email=b.email.trim().to_lowercase();
    if !valid_email(&email) { return Err(AppError::BadRequest("Enter a valid email address".into())); }
    sqlx::query("UPDATE users SET email=$1 WHERE id=$2").bind(email).bind(me.id).execute(&db).await?;
    Ok(Json(json!({"ok":true})))
}
