//! Platform owner and clients. Each client has its own PostgreSQL schema, connection pool and router,
//! so the shop code never has to filter by client. The owner's account lives in the "platform" schema.
use crate::{auth, db::Db, dbtools, error::{AppError, Result}, security};
use axum::{
    body::Body,
    extract::{ConnectInfo, Path, Request, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Connection, PgConnection};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::RwLock;
use tower::ServiceExt;

/// The business that existed before there were clients. It stays in the "erp" schema.
pub const MAIN: &str = "main";

const SETUP: &str = "
CREATE SCHEMA IF NOT EXISTS platform;
CREATE TABLE IF NOT EXISTS platform.clients (
  code TEXT PRIMARY KEY CHECK (code ~ '^[a-z][a-z0-9_]{1,29}$'),
  name TEXT NOT NULL, schema_name TEXT NOT NULL UNIQUE,
  active BOOLEAN NOT NULL DEFAULT TRUE, created_at TIMESTAMPTZ NOT NULL DEFAULT now());
INSERT INTO platform.clients (code, name, schema_name) VALUES ('main', 'Main business', 'erp') ON CONFLICT DO NOTHING;
CREATE TABLE IF NOT EXISTS platform.owners (id BIGSERIAL PRIMARY KEY, username TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS platform.owner_sessions (
  token_hash TEXT PRIMARY KEY, owner_id BIGINT NOT NULL REFERENCES platform.owners(id), expires_at TIMESTAMPTZ NOT NULL);
CREATE TABLE IF NOT EXISTS platform.audit (
  id BIGSERIAL PRIMARY KEY, at TIMESTAMPTZ NOT NULL DEFAULT now(), action TEXT NOT NULL, client_code TEXT);
CREATE TABLE IF NOT EXISTS platform.login_throttle (LIKE erp.login_throttle INCLUDING ALL);
";

fn valid_code(c: &str) -> bool {
    (2..=30).contains(&c.len())
        && c.starts_with(|x: char| x.is_ascii_lowercase())
        && c.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_')
}

/// `erp migrate`: create the platform tables, then bring every client's schema up to date.
pub async fn migrate_all(owner_url: &str, app_url: Option<&str>) -> anyhow::Result<()> {
    let mut c = PgConnection::connect(owner_url).await?;
    sqlx::raw_sql(SETUP).execute(&mut c).await?;
    if let Some(app) = app_url {
        dbtools::grant_platform(owner_url, app).await?;
    }
    let schemas: Vec<String> = sqlx::query_scalar("SELECT schema_name FROM platform.clients WHERE schema_name <> 'erp'")
        .fetch_all(&mut c)
        .await?;
    for s in schemas {
        crate::db::migrate_schema(owner_url, &s).await?;
        if let Some(app) = app_url {
            dbtools::grant_schema(owner_url, app, &s).await?;
        }
    }
    Ok(())
}

pub async fn bootstrap_owner(control: &Db) -> anyhow::Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM owners").fetch_one(control).await?;
    if n > 0 {
        return Ok(());
    }
    let Ok(pw) = std::env::var("PLATFORM_OWNER_PASSWORD") else {
        println!("no platform owner yet: set PLATFORM_OWNER_PASSWORD and restart");
        return Ok(());
    };
    if auth::check_password(&pw, "owner").is_err() {
        eprintln!("warning: PLATFORM_OWNER_PASSWORD is too weak; platform owner not created");
        return Ok(());
    }
    let hash = auth::hash_password(&pw).map_err(|_| anyhow::anyhow!("hash failed"))?;
    sqlx::query("INSERT INTO owners (username, password_hash) VALUES ('owner', $1) ON CONFLICT DO NOTHING")
        .bind(hash)
        .execute(control)
        .await?;
    println!("Created platform owner 'owner'");
    Ok(())
}

pub struct Platform {
    pub control: Db,
    pub app_url: String,
    /// Schema-owner connection, needed to create client schemas. Without it no client can be added.
    pub owner_url: Option<String>,
    pub routers: RwLock<HashMap<String, Router>>,
    pub build: fn(Db, &str) -> Router,
}
type Shared = Arc<Platform>;

/// How long a business found to be active is trusted without asking the database again. Deactivating
/// on this instance takes effect at once; other instances follow within this time.
const ACTIVE_FOR: Duration = Duration::from_secs(15);

fn recently_active() -> &'static Mutex<HashMap<String, Instant>> {
    static M: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Sends a request to the business named in X-Business, if it is active.
/// The header only chooses where to look: a session token is valid only inside its own business.
pub async fn dispatch(State(p): State<Shared>, req: Request<Body>) -> Result<Response> {
    let code = req
        .headers()
        .get("x-business")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| MAIN.into());
    let fresh = recently_active()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&code)
        .is_some_and(|at| at.elapsed() < ACTIVE_FOR);
    if fresh {
        if let Some(router) = p.routers.read().await.get(&code).cloned() {
            return Ok(router.oneshot(req).await.into_response());
        }
    }
    let row: Option<(String, bool)> = sqlx::query_as("SELECT schema_name, active FROM clients WHERE code=$1")
        .bind(&code)
        .fetch_optional(&p.control)
        .await?;
    let Some((schema, active)) = row else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({"error": "unknown business code"}))).into_response());
    };
    if !active {
        return Ok((StatusCode::FORBIDDEN, Json(json!({"error": "this business account is deactivated"}))).into_response());
    }
    recently_active()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(code.clone(), Instant::now());
    let cached = p.routers.read().await.get(&code).cloned();
    let router = match cached {
        Some(r) => r,
        None => {
            let mut all = p.routers.write().await;
            match all.get(&code) {
                Some(r) => r.clone(),
                None => {
                    let pool = crate::db::client_pool(&p.app_url, &schema)
                        .await
                        .map_err(|_| AppError::Busy)?;
                    let r = (p.build)(pool, &code);
                    all.insert(code.clone(), r.clone());
                    r
                }
            }
        }
    };
    Ok(router.oneshot(req).await.into_response())
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/platform/api/login", post(login))
        .route("/platform/api/logout", post(logout))
        .route("/platform/api/password", post(change_password))
        .route("/platform/api/clients", get(list).post(create))
        .route("/platform/api/clients/:code/activate", post(activate))
        .route("/platform/api/clients/:code/deactivate", post(deactivate))
        .route("/platform/api/clients/:code/admin-password", post(reset_admin))
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

async fn login(
    State(p): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(l): Json<Login>,
) -> Result<Json<Value>> {
    let db = &p.control;
    let name = l.username.trim();
    if name.len() > 100 || l.password.len() > 512 {
        return Err(AppError::Unauthorized);
    }
    let ip = security::client_ip(&headers, peer);
    if let Some(s) = security::blocked(db, &ip, name).await? {
        return Err(AppError::TooMany(s));
    }
    let _attempt = crate::limits::Attempt::start(format!("owner|{ip}"), 2)?;
    let slot = crate::limits::hash_permit().await?;
    let row: Option<(i64, String)> = sqlx::query_as("SELECT id, password_hash FROM owners WHERE username=$1")
        .bind(name)
        .fetch_optional(db)
        .await?;
    let (id, hash) = row.map_or((None, String::new()), |(i, h)| (Some(i), h));
    let pw = l.password.clone();
    let (ok, _slot) = crate::limits::hashing(slot, move || auth::verify(&hash, &pw)).await?;
    let Some(id) = id.filter(|_| ok) else {
        security::record_failure(db, &ip, name).await?;
        return Err(AppError::Unauthorized);
    };
    security::record_success(db, &ip, name).await?;
    let token = auth::new_token();
    sqlx::query("INSERT INTO owner_sessions (token_hash, owner_id, expires_at) VALUES ($1,$2, now() + interval '2 hours')")
        .bind(auth::token_hash(&token))
        .bind(id)
        .execute(db)
        .await?;
    Ok(Json(json!({ "token": token })))
}

fn bearer(h: &HeaderMap) -> Result<String> {
    h.get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(auth::token_hash)
        .ok_or(AppError::Unauthorized)
}

/// Every owner action calls this first. Client staff tokens are never found here.
async fn owner(p: &Platform, h: &HeaderMap) -> Result<i64> {
    sqlx::query_scalar("SELECT owner_id FROM owner_sessions WHERE token_hash=$1 AND expires_at > now()")
        .bind(bearer(h)?)
        .fetch_optional(&p.control)
        .await?
        .ok_or(AppError::Unauthorized)
}

async fn logout(State(p): State<Shared>, h: HeaderMap) -> Result<Json<Value>> {
    sqlx::query("DELETE FROM owner_sessions WHERE token_hash=$1").bind(bearer(&h)?).execute(&p.control).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct NewPassword {
    password: String,
}

async fn hashed(pw: &str, username: &str) -> Result<String> {
    auth::check_password(pw, username)?;
    let pw = pw.to_string();
    let slot = crate::limits::hash_permit().await?;
    let (hash, _) = crate::limits::hashing(slot, move || auth::hash_password(&pw)).await?;
    hash
}

async fn change_password(State(p): State<Shared>, h: HeaderMap, Json(b): Json<NewPassword>) -> Result<Json<Value>> {
    let id = owner(&p, &h).await?;
    let hash = hashed(&b.password, "owner").await?;
    sqlx::query("UPDATE owners SET password_hash=$1 WHERE id=$2").bind(hash).bind(id).execute(&p.control).await?;
    sqlx::query("DELETE FROM owner_sessions WHERE owner_id=$1").bind(id).execute(&p.control).await?;
    Ok(Json(json!({"ok": true})))
}

async fn list(State(p): State<Shared>, h: HeaderMap) -> Result<Json<Value>> {
    owner(&p, &h).await?;
    let rows: Vec<(String, String, bool, String)> = sqlx::query_as(
        "SELECT code, name, active, to_char(created_at, 'YYYY-MM-DD') FROM clients ORDER BY created_at, code",
    )
    .fetch_all(&p.control)
    .await?;
    Ok(Json(rows.into_iter().map(|(code, name, active, created)| json!({"code": code, "name": name, "active": active, "created": created})).collect()))
}

async fn note(p: &Platform, action: &str, code: &str) -> Result<()> {
    sqlx::query("INSERT INTO audit (action, client_code) VALUES ($1,$2)").bind(action).bind(code).execute(&p.control).await?;
    Ok(())
}

#[derive(Deserialize)]
struct NewClient {
    code: String,
    name: String,
    admin_password: String,
}

async fn create(State(p): State<Shared>, h: HeaderMap, Json(b): Json<NewClient>) -> Result<Json<Value>> {
    owner(&p, &h).await?;
    let (code, name) = (b.code.trim().to_lowercase(), b.name.trim().to_string());
    if !valid_code(&code) {
        return Err(AppError::BadRequest("code: 2-30 lowercase letters, digits or _, starting with a letter".into()));
    }
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AppError::BadRequest("enter a business name (up to 100 characters)".into()));
    }
    let Some(url) = p.owner_url.as_deref() else {
        return Err(AppError::BadRequest("set MIGRATE_DATABASE_URL on the server to add clients".into()));
    };
    let hash = hashed(&b.admin_password, "admin").await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM clients WHERE code=$1)")
        .bind(&code).fetch_one(&p.control).await?;
    if taken {
        return Err(AppError::Conflict("that business code is already used".into()));
    }
    let schema = format!("c_{code}");
    // The client row is written last, so a failed attempt leaves nothing usable and can simply be retried.
    // Run on a blocking thread: the migrator's future cannot move between threads, and setup
    // then finishes even if the browser disconnects.
    let (url, app_url, rt) = (url.to_string(), p.app_url.clone(), tokio::runtime::Handle::current());
    let (c2, n2) = (code.clone(), name.clone());
    let done = tokio::task::spawn_blocking(move || rt.block_on(async move {
        let (url, code, name) = (url.as_str(), c2, n2);
        crate::db::migrate_schema(url, &schema).await?;
        dbtools::grant_schema(url, &app_url, &schema).await?;
        let mut c = PgConnection::connect(url).await?;
        let mut tx = c.begin().await?;
        sqlx::query(&format!("INSERT INTO {schema}.users (username, password_hash, role) VALUES ('admin',$1,'admin') \
                              ON CONFLICT (username) DO UPDATE SET password_hash = EXCLUDED.password_hash"))
            .bind(&hash).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO platform.clients (code, name, schema_name) VALUES ($1,$2,$3)")
            .bind(&code).bind(&name).bind(&schema).execute(&mut *tx).await?;
        tx.commit().await?;
        anyhow::Ok(())
    }))
    .await
    .map_err(|_| AppError::Busy)?;
    if let Err(e) = done {
        eprintln!("adding client {code} failed: {e}");
        return Err(AppError::BadRequest("could not set up the client; see the server log, then try again".into()));
    }
    note(&p, "client.create", &code).await?;
    Ok(Json(json!({"code": code, "name": name, "admin_username": "admin"})))
}

async fn schema_of(p: &Platform, code: &str) -> Result<String> {
    sqlx::query_scalar("SELECT schema_name FROM clients WHERE code=$1")
        .bind(code)
        .fetch_optional(&p.control)
        .await?
        .ok_or_else(|| AppError::NotFound("client not found".into()))
}

async fn set_active(p: &Platform, code: &str, on: bool) -> Result<Json<Value>> {
    let schema = schema_of(p, code).await?;
    sqlx::query("UPDATE clients SET active=$1 WHERE code=$2").bind(on).bind(code).execute(&p.control).await?;
    recently_active().lock().unwrap_or_else(|e| e.into_inner()).remove(code);
    if !on {
        // Signed-in staff must sign in again if the client is reactivated. No business data is touched.
        sqlx::query(&format!("DELETE FROM {schema}.sessions")).execute(&p.control).await?;
    }
    note(p, if on { "client.activate" } else { "client.deactivate" }, code).await?;
    Ok(Json(json!({"code": code, "active": on})))
}

async fn activate(State(p): State<Shared>, h: HeaderMap, Path(code): Path<String>) -> Result<Json<Value>> {
    owner(&p, &h).await?;
    set_active(&p, &code, true).await
}

async fn deactivate(State(p): State<Shared>, h: HeaderMap, Path(code): Path<String>) -> Result<Json<Value>> {
    owner(&p, &h).await?;
    set_active(&p, &code, false).await
}

/// For a client that has lost its admin password.
async fn reset_admin(State(p): State<Shared>, h: HeaderMap, Path(code): Path<String>, Json(b): Json<NewPassword>) -> Result<Json<Value>> {
    owner(&p, &h).await?;
    let schema = schema_of(&p, &code).await?;
    let hash = hashed(&b.password, "admin").await?;
    let id: Option<i64> = sqlx::query_scalar(&format!(
        "UPDATE {schema}.users SET password_hash=$1, active=TRUE WHERE username='admin' RETURNING id"))
        .bind(hash).fetch_optional(&p.control).await?;
    let id = id.ok_or_else(|| AppError::NotFound("this client has no 'admin' user".into()))?;
    sqlx::query(&format!("DELETE FROM {schema}.sessions WHERE user_id=$1")).bind(id).execute(&p.control).await?;
    note(&p, "client.admin_password_reset", &code).await?;
    Ok(Json(json!({"ok": true})))
}

/// Hourly cleanup of expired sessions and counters in every client and on the platform.
pub async fn cleanup(control: &Db, idle: i64) {
    let schemas: Vec<String> = sqlx::query_scalar("SELECT schema_name FROM clients").fetch_all(control).await.unwrap_or_default();
    for s in schemas {
        let _ = sqlx::query(&format!("DELETE FROM {s}.sessions WHERE expires_at < now() OR last_seen < now() - make_interval(secs => $1)"))
            .bind(idle as f64).execute(control).await;
        let _ = sqlx::query(&format!("DELETE FROM {s}.idempotency_keys WHERE created_at < now() - interval '1 day'")).execute(control).await;
        let _ = sqlx::query(&format!("DELETE FROM {s}.login_throttle WHERE since <= now() - interval '15 minutes' AND (blocked_until IS NULL OR blocked_until <= now())"))
            .execute(control).await;
    }
    let _ = sqlx::query("DELETE FROM owner_sessions WHERE expires_at < now()").execute(control).await;
    let _ = security::prune(control).await;
}

#[cfg(test)]
mod tests {
    #[test]
    fn business_codes_cannot_carry_sql() {
        assert!(super::valid_code("acme_2"));
        for bad in ["", "a", "1shop", "Acme", "a-b", "x;drop", "a.b"] {
            assert!(!super::valid_code(bad), "{bad}");
        }
    }
}
