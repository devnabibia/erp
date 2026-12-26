//! Isolated Nabibia One platform control-plane API.
//! Deploy as a separate service with PLATFORM_DATABASE_URL, never APP_DATABASE_URL.
use argon2::{
    password_hash::{rand_core::{OsRng, RngCore}, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Path, Request, State},
    http::{header::AUTHORIZATION, StatusCode},
    middleware::{from_fn_with_state, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, patch, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{net::SocketAddr, sync::OnceLock};

#[derive(Clone)]
struct AppState { db: PgPool }

#[derive(Clone, sqlx::FromRow)]
struct Admin { id: i64, username: String, token_hash: String }

#[derive(Deserialize)]
struct Login { username: String, password: String }

#[derive(Deserialize)]
struct StatusChange { status: String }

#[derive(Serialize)]
struct Business {
    id: i64,
    name: String,
    status: String,
    created_at: String,
}

fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow::anyhow!(e.to_string()))?.to_string())
}

fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).ok().is_some_and(|parsed|
        Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

static DUMMY_HASH: OnceLock<String> = OnceLock::new();

fn dummy_hash() -> &'static str {
    DUMMY_HASH.get_or_init(|| hash_password("platform-login-timing-equalizer").unwrap_or_default())
}

async fn login_blocked(db: &PgPool, username: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM platform.login_failures WHERE username=$1 AND blocked_until>now())"
    ).bind(username).fetch_one(db).await
}

async fn record_login_failure(db: &PgPool, username: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO platform.login_failures(username,attempts,window_started_at,blocked_until)
         VALUES($1,1,now(),NULL)
         ON CONFLICT(username) DO UPDATE SET
           attempts=CASE WHEN platform.login_failures.window_started_at < now()-interval '15 minutes'
                         THEN 1 ELSE platform.login_failures.attempts+1 END,
           window_started_at=CASE WHEN platform.login_failures.window_started_at < now()-interval '15 minutes'
                                  THEN now() ELSE platform.login_failures.window_started_at END,
           blocked_until=CASE WHEN
             (CASE WHEN platform.login_failures.window_started_at < now()-interval '15 minutes'
                   THEN 1 ELSE platform.login_failures.attempts+1 END) >= 5
             THEN now()+interval '15 minutes' ELSE NULL END"
    ).bind(username).execute(db).await?;
    Ok(())
}

fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn error(status: StatusCode, message: &'static str) -> Response {
    (status, Json(json!({"error": message}))).into_response()
}

async fn bootstrap_admin(db: &PgPool) -> anyhow::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('platform.bootstrap_admin'))")
        .execute(&mut *tx).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.admins")
        .fetch_one(&mut *tx).await?;
    if count > 0 {
        tx.commit().await?;
        return Ok(());
    }

    let username = std::env::var("PLATFORM_BOOTSTRAP_USERNAME")
        .map_err(|_| anyhow::anyhow!("set PLATFORM_BOOTSTRAP_USERNAME for first platform-admin bootstrap"))?;
    let password = std::env::var("PLATFORM_BOOTSTRAP_PASSWORD")
        .map_err(|_| anyhow::anyhow!("set PLATFORM_BOOTSTRAP_PASSWORD for first platform-admin bootstrap"))?;
    if username.trim().len() < 3 || username.len() > 100 || password.chars().count() < 16 || password.chars().count() > 128 {
        anyhow::bail!("bootstrap username must be 3-100 characters and password 16-128 characters");
    }
    let password_hash = hash_password(&password)?;
    sqlx::query("INSERT INTO platform.admins(username,password_hash) VALUES($1,$2)")
        .bind(username.trim()).bind(password_hash).execute(&mut *tx).await?;
    tx.commit().await?;
    println!("Bootstrapped the initial platform administrator");
    Ok(())
}

async fn health() -> &'static str { "ok" }

async fn dashboard() -> Response {
    let mut response = Html(include_str!("../../web/platform.html")).into_response();
    let headers = response.headers_mut();
    headers.insert(axum::http::HeaderName::from_static("cache-control"), axum::http::HeaderValue::from_static("no-store"));
    headers.insert(axum::http::HeaderName::from_static("content-security-policy"), axum::http::HeaderValue::from_static(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    ));
    headers.insert(axum::http::HeaderName::from_static("x-content-type-options"), axum::http::HeaderValue::from_static("nosniff"));
    response
}

async fn platform_js() -> Response {
    let mut response = axum::body::Body::from(include_str!("../../web/platform.js")).into_response();
    let headers = response.headers_mut();
    headers.insert(axum::http::HeaderName::from_static("content-type"), axum::http::HeaderValue::from_static("text/javascript; charset=utf-8"));
    headers.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    headers.insert(axum::http::header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff"));
    response
}


async fn login(
    State(state): State<AppState>,
    Json(input): Json<Login>,
) -> Result<Json<Value>, Response> {
    let username = input.username.trim();
    if username.is_empty() || username.len() > 100 || input.password.len() > 128 {
        return Err(error(StatusCode::BAD_REQUEST, "invalid credentials format"));
    }
    let blocked = login_blocked(&state.db, username).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
    if blocked {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "too many failed sign-in attempts; try again later"));
    }
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT id,password_hash FROM platform.admins WHERE username=$1 AND active=TRUE"
    ).bind(username).fetch_optional(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
    let Some((admin_id, password_hash)) = row else {
        let _ = verify_password(dummy_hash(), &input.password);
        record_login_failure(&state.db, username).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
        return Err(error(StatusCode::UNAUTHORIZED, "invalid username or password"));
    };
    if !verify_password(&password_hash, &input.password) {
        record_login_failure(&state.db, username).await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
        return Err(error(StatusCode::UNAUTHORIZED, "invalid username or password"));
    }
    sqlx::query("DELETE FROM platform.login_failures WHERE username=$1")
        .bind(username).execute(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let hash = token_hash(&token);
    sqlx::query("INSERT INTO platform.sessions(token_hash,admin_id,expires_at) VALUES($1,$2,now()+interval '12 hours')")
        .bind(hash).bind(admin_id).execute(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not create session"))?;
    sqlx::query("UPDATE platform.admins SET last_login_at=now() WHERE id=$1")
        .bind(admin_id).execute(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not update login"))?;
    Ok(Json(json!({"token":token,"expires_in":43200,"username":username})))
}

async fn require_admin(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, Response> {
    let token = request.headers().get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "authentication required"))?;
    let admin: Option<Admin> = sqlx::query_as(
        "SELECT a.id,a.username,s.token_hash FROM platform.sessions s
         JOIN platform.admins a ON a.id=s.admin_id
         WHERE s.token_hash=$1 AND s.expires_at>now()
           AND s.last_seen>now()-interval '12 hours' AND a.active=TRUE"
    ).bind(token_hash(token)).fetch_optional(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "authentication unavailable"))?;
    let admin = admin.ok_or_else(|| error(StatusCode::UNAUTHORIZED, "session expired"))?;
    sqlx::query("UPDATE platform.sessions SET last_seen=now() WHERE token_hash=$1")
        .bind(&admin.token_hash).execute(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "session update failed"))?;
    request.extensions_mut().insert(admin);
    Ok(next.run(request).await)
}

async fn me(Extension(admin): Extension<Admin>) -> Json<Value> {
    Json(json!({"id":admin.id,"username":admin.username,"role":"super_admin"}))
}

async fn logout(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<Value>, Response> {
    sqlx::query("DELETE FROM platform.sessions WHERE token_hash=$1 AND admin_id=$2")
        .bind(admin.token_hash).bind(admin.id).execute(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not end platform session"))?;
    Ok(Json(json!({"ok":true})))
}

async fn businesses(State(state): State<AppState>) -> Result<Json<Vec<Business>>, Response> {
    let rows = sqlx::query_as::<_, (i64,String,String,String)>(
        "SELECT id,name,status,to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS')
         FROM erp.businesses ORDER BY id"
    ).fetch_all(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not list businesses"))?;
    Ok(Json(rows.into_iter().map(|(id,name,status,created_at)|
        Business{id,name,status,created_at}).collect()))
}

#[derive(Serialize)]
struct AuditEvent {
    id: i64,
    admin_username: String,
    action: String,
    target_type: String,
    target_id: Option<i64>,
    details: Value,
    created_at: String,
}

async fn audit_events(State(state): State<AppState>) -> Result<Json<Vec<AuditEvent>>, Response> {
    let rows = sqlx::query_as::<_, (i64,String,String,String,Option<i64>,Value,String)>(
        "SELECT e.id,a.username,e.action,e.target_type,e.target_id,e.details,
                to_char(e.created_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS')
         FROM platform.audit_events e
         JOIN platform.admins a ON a.id=e.admin_id
         ORDER BY e.created_at DESC,e.id DESC LIMIT 100"
    ).fetch_all(&state.db).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not load platform audit history"))?;
    Ok(Json(rows.into_iter().map(|(id,admin_username,action,target_type,target_id,details,created_at)|
        AuditEvent{id,admin_username,action,target_type,target_id,details,created_at}).collect()))
}

async fn change_business_status(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<i64>,
    Json(change): Json<StatusChange>,
) -> Result<Json<Value>, Response> {
    if !matches!(change.status.as_str(), "active" | "suspended" | "closed") {
        return Err(error(StatusCode::BAD_REQUEST, "status must be active, suspended or closed"));
    }
    let mut tx = state.db.begin().await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "database unavailable"))?;
    let row: Option<(i64,String,String)> = sqlx::query_as(
        "UPDATE erp.businesses SET status=$2 WHERE id=$1 RETURNING id,name,status"
    ).bind(id).bind(&change.status).fetch_optional(&mut *tx).await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not update business"))?;
    let Some((business_id,name,status)) = row else {
        return Err(error(StatusCode::NOT_FOUND, "business not found"));
    };
    sqlx::query(
        "INSERT INTO platform.audit_events(admin_id,action,target_type,target_id,details)
         VALUES($1,$2,'business',$3,$4)"
    ).bind(admin.id)
     .bind(format!("business.status.{}", status))
     .bind(business_id)
     .bind(json!({"name":name,"status":status}))
     .execute(&mut *tx).await
     .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not record platform audit event"))?;
    tx.commit().await
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "could not commit business status change"))?;
    Ok(Json(json!({"id":business_id,"name":name,"status":status})))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("PLATFORM_DATABASE_URL")
        .map_err(|_| anyhow::anyhow!("PLATFORM_DATABASE_URL is required; do not use the ERP runtime URL"))?;
    let db = PgPoolOptions::new().max_connections(5).connect(&url).await?;
    bootstrap_admin(&db).await?;
    let state = AppState { db };
    let protected = Router::new()
        .route("/platform/me", get(me))
        .route("/platform/logout", post(logout))
        .route("/platform/businesses", get(businesses))
        .route("/platform/audit", get(audit_events))
        .route("/platform/businesses/:id/status", patch(change_business_status))
        .route_layer(from_fn_with_state(state.clone(), require_admin));
    let app = Router::new()
        .route("/", get(dashboard))
        .route("/platform.js", get(platform_js))
        .route("/health", get(health))
        .route("/platform/login", post(login))
        .merge(protected)
        .with_state(state);
    let port: u16 = std::env::var("PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(3001);
    let addr = SocketAddr::from(([0,0,0,0], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("Nabibia One platform control plane listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
