//! Users, roles (cashier < manager < admin), password login and bearer-token sessions.
use crate::{
    audit,
    db::Db,
    error::{AppError, Result},
};
use argon2::{
    password_hash::{
        rand_core::{OsRng, RngCore},
        PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
    },
    Argon2,
};
use axum::{
    extract::{ConnectInfo, Path, Request, State},
    http::{header::AUTHORIZATION, HeaderMap},
    middleware::Next,
    response::Response,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use std::net::SocketAddr;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Cashier,
    Manager,
    Admin,
    BusinessOwner,
    Administrator,
    Accountant,
    Salesperson,
    Storekeeper,
    Viewer,
}

impl Role {
    fn parse(s: &str) -> Option<Role> {
        match s {
            // Legacy values remain readable during the staged migration.
            "cashier" => Some(Role::Cashier),
            "manager" => Some(Role::Manager),
            "admin" => Some(Role::Admin),
            "business_owner" => Some(Role::BusinessOwner),
            "administrator" => Some(Role::Administrator),
            "accountant" => Some(Role::Accountant),
            "salesperson" => Some(Role::Salesperson),
            "storekeeper" => Some(Role::Storekeeper),
            "viewer" => Some(Role::Viewer),
            // super_admin is intentionally not a business-user role.
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Role::Cashier => "cashier",
            Role::Manager => "manager",
            Role::Admin => "admin",
            Role::BusinessOwner => "business_owner",
            Role::Administrator => "administrator",
            Role::Accountant => "accountant",
            Role::Salesperson => "salesperson",
            Role::Storekeeper => "storekeeper",
            Role::Viewer => "viewer",
        }
    }

    /// Compatibility policy for legacy accounts and route groups.
    pub(crate) fn allows(self, minimum: Role) -> bool {
        match minimum {
            Role::Cashier => matches!(self, Role::Cashier | Role::Salesperson | Role::Manager | Role::Admin | Role::BusinessOwner | Role::Administrator),
            Role::Manager => matches!(self, Role::BusinessOwner | Role::Administrator | Role::Manager | Role::Admin),
            Role::Admin => matches!(self, Role::BusinessOwner | Role::Administrator | Role::Admin),
            _ => self == minimum,
        }
    }

    /// Fine-grained business-module authorization. This is checked on every
    /// request in addition to the router's legacy grouping guard.
    fn can_access(self, minimum: Role, method: &axum::http::Method, path: &str) -> bool {
        use Role::*;
        let get = *method == axum::http::Method::GET;
        let write = !get;
        let manager = matches!(self, BusinessOwner | Administrator | Manager | Admin);
        let business_admin = matches!(self, BusinessOwner | Administrator | Admin);
        let accountant = matches!(self, BusinessOwner | Administrator | Accountant | Admin);
        let stock_operator = matches!(self, BusinessOwner | Administrator | Manager | Admin | Storekeeper);
        let sales = matches!(self, BusinessOwner | Administrator | Manager | Admin | Salesperson | Cashier);
        let viewer = self == Viewer;

        if path.starts_with("/users") || path == "/audit" {
            return matches!(self, BusinessOwner | Administrator | Admin);
        }
        if path.starts_with("/reports/") {
            return get && (accountant || manager || viewer);
        }
        if path == "/accounts" || path.starts_with("/journal-entries") ||
            path.starts_with("/expenses") || path.starts_with("/invoices") ||
            path.starts_with("/supplier-bills") {
            return accountant && (get || write);
        }
        if path.starts_with("/purchase-orders") {
            if path.ends_with("/receive") {
                return write && stock_operator;
            }
            return get && (manager || self == Storekeeper || accountant || viewer)
                || write && manager;
        }
        if path.starts_with("/suppliers") {
            return get && (manager || self == Storekeeper || accountant || viewer)
                || write && manager;
        }
        if path.starts_with("/products") {
            return get && (stock_operator || sales || accountant || viewer)
                || write && manager;
        }
        if path.starts_with("/inventory") || path.starts_with("/stock-transfers") {
            return get && (stock_operator || sales || accountant || viewer)
                || write && stock_operator;
        }
        if path.starts_with("/branches") {
            return get && (manager || stock_operator || sales || accountant || viewer)
                || write && business_admin;
        }
        if path.starts_with("/sales") || path.starts_with("/transactions") ||
            path.starts_with("/customers") || path.starts_with("/shifts") ||
            path.starts_with("/till") {
            if path.contains("/returns") {
                return write && (manager || accountant);
            }
            if path == "/shifts" || path.starts_with("/shifts/") && !matches!(path, "/shifts/current" | "/shifts/start" | "/shifts/end" | "/shifts/mine") {
                return get && manager;
            }
            if path == "/till/sessions" || path.starts_with("/till/sessions/") {
                return manager && (get || write);
            }
            if path.starts_with("/sales") && get && (accountant || viewer) {
                return true;
            }
            return sales && (get || write);
        }
        // Keep the legacy policy for endpoints not yet classified. The
        // default is intentionally not a privilege expansion.
        self.allows(minimum)
    }
}

#[derive(Clone)]
pub struct AuthUser {
    pub id: i64,
    pub username: String,
    pub role: Role,
    /// Tenant identity is loaded from the authenticated database row, never from client input.
    pub business_id: i64,
}

/// Enforce branch membership at the data-operation boundary. Platform/business
/// owners and legacy administrators retain business-wide access; all operational
/// roles must have an explicit membership (or their legacy single branch).
pub async fn ensure_branch_access(
    conn: &mut sqlx::PgConnection,
    user: &AuthUser,
    branch_id: i64,
) -> Result<()> {
    let belongs_to_tenant: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND business_id=$2)"
    )
    .bind(branch_id)
    .bind(user.business_id)
    .fetch_one(&mut *conn)
    .await?;
    if !belongs_to_tenant {
        return Err(AppError::Forbidden);
    }
    if matches!(user.role, Role::BusinessOwner | Role::Administrator | Role::Admin) {
        return Ok(());
    }
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM user_branch_memberships m
            JOIN branches b ON b.id=m.branch_id
            WHERE m.user_id=$1 AND m.branch_id=$2 AND b.business_id=$3
         ) OR EXISTS (
            SELECT 1 FROM users u JOIN branches b ON b.id=u.branch_id
            WHERE u.id=$1 AND u.branch_id=$2 AND u.business_id=$3 AND b.business_id=$3
         )"
    )
     .bind(user.id)
    .bind(branch_id)
    .bind(user.business_id)
    .fetch_one(&mut *conn)
    .await?;
    if allowed { Ok(()) } else { Err(AppError::Forbidden) }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub(crate) fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn hash_password(pw: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|_| AppError::BadRequest("could not hash password".into()))
}

/// Middleware factory state: (db, minimum role). Sessions are stored hashed, so a DB leak exposes no tokens.
pub async fn require(
    State((db, min)): State<(Db, Role)>,
    mut req: Request,
    next: Next,
) -> Result<Response> {
    let token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;
    let (idle, touch) = (
        crate::idle_secs() as f64,
        ((crate::idle_secs() / 10).clamp(1, 60)) as f64,
    );
    // A session is valid until it expires (12 h) or has been idle too long; `stale` = last activity is old enough to refresh.
    let row: Option<(i64, String, String, i64, bool)> = sqlx::query_as(
        "SELECT u.id, u.username, u.role, u.business_id, (s.last_seen < now() - make_interval(secs => $3)) FROM sessions s JOIN users u ON u.id = s.user_id JOIN businesses b ON b.id=u.business_id WHERE b.status='active' AND s.token_hash = $1 AND s.expires_at > now() AND s.last_seen > now() - make_interval(secs => $2) AND u.active")
        .bind(token_hash(token)).bind(idle).bind(touch).fetch_optional(&db).await?;
    let (id, username, role_s, business_id, stale) = row.ok_or(AppError::Unauthorized)?;
    if stale {
        let _ = sqlx::query("UPDATE sessions SET last_seen = now() WHERE token_hash = $1")
            .bind(token_hash(token))
            .execute(&db)
            .await;
    }
    let role = Role::parse(&role_s).ok_or(AppError::Unauthorized)?;
    if !role.can_access(min, req.method(), req.uri().path()) {
        return Err(AppError::Forbidden);
    }
    req.extensions_mut().insert(AuthUser { id, username, role, business_id });
    Ok(next.run(req).await)
}

#[derive(Deserialize)]
pub struct Login {
    username: String,
    password: String,
}

/// Failed sign-ins are recorded too (best effort: a logging problem must not change the 401).
async fn failed_login(db: &Db, username: &str, user_id: Option<i64>, why: &str, ip: &str) {
    if let Ok(mut c) = db.acquire().await {
        let _ = audit::log_as(
            &mut c,
            user_id,
            Some(username),
            "login.failed",
            "user",
            user_id,
            serde_json::json!({"reason": why, "ip": ip}),
        )
        .await;
    }
}

/// A password hash to verify against when the username does not exist, so unknown and known users take equally long to reject.
static DUMMY_HASH: OnceLock<String> = OnceLock::new();
pub fn init_dummy_hash() {
    DUMMY_HASH
        .get_or_init(|| hash_password("timing-equaliser-not-a-real-password").unwrap_or_default());
}

/// Password rules: 10+ characters, not the username, not an obvious one.
pub fn check_password(pw: &str, username: &str) -> Result<()> {
    if pw.chars().count() > 128 {
        return Err(AppError::BadRequest(
            "password must be 128 characters or fewer".into(),
        ));
    }
    const COMMON: [&str; 12] = [
        "password12",
        "password123",
        "password1234",
        "1234567890",
        "12345678910",
        "qwertyuiop",
        "qwerty12345",
        "letmein1234",
        "admin12345",
        "welcome123",
        "iloveyou12",
        "changeme123",
    ];
    let l = pw.to_lowercase();
    if pw.chars().count() < 10 {
        return Err(AppError::BadRequest(
            "password must be at least 10 characters".into(),
        ));
    }
    if l == username.trim().to_lowercase()
        || COMMON.contains(&l.as_str())
        || pw.chars().all(|c| c == pw.chars().next().unwrap_or(' '))
    {
        return Err(AppError::BadRequest(
            "that password is too easy to guess; choose another".into(),
        ));
    }
    Ok(())
}

/// Records the failure for rate limiting and the audit log. A new block is itself audited once (not every blocked attempt).
async fn reject_login(db: &Db, username: &str, user_id: Option<i64>, why: &str, ip: &str) {
    failed_login(db, username, user_id, why, ip).await;
    if let Ok(Some(scope)) = crate::security::record_failure(db, ip, username).await {
        if let Ok(mut c) = db.acquire().await {
            let _ = audit::log_as(
                &mut c,
                user_id,
                Some(username),
                "login.blocked",
                "user",
                user_id,
                serde_json::json!({"ip": ip, "scope": scope}),
            )
            .await;
        }
    }
}

pub async fn login(
    State(db): State<Db>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(l): Json<Login>,
) -> Result<Json<serde_json::Value>> {
    let username = l.username.trim();
    if username.is_empty() || username.chars().count() > 100 || l.password.chars().count() > 128 {
        return Err(AppError::BadRequest(
            "enter a valid username and password".into(),
        ));
    }
    let ip = crate::security::client_ip(&headers, peer);
    if let Some(secs) = crate::security::blocked(&db, &ip, username).await? {
        return Err(AppError::TooMany(secs));
    }
    let _attempt = crate::limits::Attempt::start(
        format!("{ip}|{}", username.to_lowercase()),
        5,
    )?;
    let slot = crate::limits::hash_permit().await?;
    // Check again: failures may have been recorded while this request waited its turn.
    if let Some(secs) = crate::security::blocked(&db, &ip, username).await? {
        return Err(AppError::TooMany(secs));
    }
    let row: Option<(i64, String, String)> =
        sqlx::query_as("SELECT id, password_hash, role FROM users WHERE username=$1 AND active")
            .bind(username)
            .fetch_optional(&db)
            .await?;
    let Some((uid, phash, role)) = row else {
        // Spend the same time as a real check so response time does not reveal which usernames exist.
        let (dummy, pw) = (
            DUMMY_HASH.get().cloned().unwrap_or_default(),
            l.password.clone(),
        );
        let (_, _slot) = crate::limits::hashing(slot, move || verify(&dummy, &pw)).await?;
        reject_login(&db, username, None, "unknown or inactive user", &ip).await;
        return Err(AppError::Unauthorized);
    };
    let (pw, checked) = (l.password.clone(), phash.clone());
    let (ok, slot) = crate::limits::hashing(slot, move || verify(&checked, &pw)).await?;
    if !ok {
        reject_login(&db, username, Some(uid), "wrong password", &ip).await;
        return Err(AppError::Unauthorized);
    }
    drop(slot);

    let mut tx = db.begin().await?;
    let unchanged: bool = sqlx::query_scalar("SELECT active AND password_hash = $2 FROM users WHERE id = $1")
        .bind(uid).bind(&phash).fetch_one(&mut *tx).await?;
    if !unchanged { return Err(AppError::Unauthorized); }

    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token = hex(&raw);
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1,$2, now() + interval '12 hours')")
        .bind(token_hash(&token)).bind(uid).execute(&mut *tx).await?;
    audit::log_as(
        &mut tx,
        Some(uid),
        Some(username),
        "login",
        "user",
        Some(uid),
        serde_json::json!({"ip": ip}),
    )
    .await?;
    tx.commit().await?;
    crate::security::record_success(&db, &ip, username).await?;
    Ok(Json(
        serde_json::json!({ "token": token, "role": role, "expires_in_hours": 12 }),
    ))
}

pub async fn logout(
    State(db): State<Db>,
    req: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>> {
    if let Some(t) = req
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        sqlx::query("DELETE FROM sessions WHERE token_hash=$1")
            .bind(token_hash(t))
            .execute(&db)
            .await?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn me(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
) -> Result<Json<serde_json::Value>> {
    let role = u.role.as_str();
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE id=$1").bind(u.id).fetch_one(&db).await?;
    let branch_id: Option<i64> = sqlx::query_scalar("SELECT branch_id FROM users WHERE id=$1").bind(u.id).fetch_one(&db).await?;
    let business_id: i64 = sqlx::query_scalar("SELECT business_id FROM users WHERE id=$1").bind(u.id).fetch_one(&db).await?;
    Ok(Json(serde_json::json!({ "id": u.id, "username": u.username, "email": email, "role": role, "business_id": business_id, "branch_id": branch_id })))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
    password: String,
    role: String,
}
#[derive(Serialize, FromRow)]
pub struct UserRow {
    id: i64,
    username: String,
    role: String,
    active: bool,
    branch_id: Option<i64>,
}

pub async fn create_user(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(u): Json<NewUser>,
) -> Result<Json<UserRow>> {
    if u.username.trim().is_empty() {
        return Err(AppError::BadRequest("username is required".into()));
    }
    if u.username.trim().chars().count() > 100 {
        return Err(AppError::BadRequest(
            "username must be 100 characters or fewer".into(),
        ));
    }
    check_password(&u.password, &u.username)?;
    if Role::parse(&u.role).is_none() {
        return Err(AppError::BadRequest(
            "role must be business_owner, administrator, manager, accountant, salesperson, storekeeper or viewer".into(),
        ));
    }
    let pw = u.password.clone();
    let slot = crate::limits::hash_permit().await?;
    let (hash, _) = crate::limits::hashing(slot, move || hash_password(&pw)).await?;
    let hash = hash?;
    let mut tx = db.begin().await?;
    let row = sqlx::query_as::<_, UserRow>(
        "INSERT INTO users (username, password_hash, role, business_id) VALUES ($1,$2,$3,$4) RETURNING id, username, role, active, branch_id")
        .bind(u.username.trim()).bind(hash).bind(&u.role).bind(me.business_id).fetch_one(&mut *tx).await?;
    audit::log(
        &mut tx,
        Some(&me),
        "user.create",
        "user",
        Some(row.id),
        serde_json::json!({"username": row.username, "role": row.role}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn list_users(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Vec<UserRow>>> {
    Ok(Json(
        sqlx::query_as::<_, UserRow>(
            "SELECT id, username, role, active, branch_id FROM users WHERE business_id=$1 ORDER BY id",
        )
        .bind(me.business_id)
        .fetch_all(&db)
        .await?,
    ))
}

#[derive(Deserialize)]
pub struct SetBranch {
    branch_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct SetBranches {
    branch_ids: Vec<i64>,
}

/// Replace the branch assignments atomically. The legacy users.branch_id column
/// mirrors the first assignment so older clients remain compatible.
async fn assign_branches(
    db: &Db,
    me: &AuthUser,
    user_id: i64,
    mut branch_ids: Vec<i64>,
) -> Result<serde_json::Value> {
    if branch_ids.len() > 100 {
        return Err(AppError::BadRequest("a user may be assigned to at most 100 branches".into()));
    }
    branch_ids.sort_unstable();
    branch_ids.dedup();
    let mut tx = db.begin().await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND business_id=$2)")
        .bind(user_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    if !exists {
        return Err(AppError::NotFound("user not found".into()));
    }
    if !branch_ids.is_empty() {
        let active_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM branches WHERE active AND business_id=$2 AND id = ANY($1)"
        ).bind(&branch_ids).bind(me.business_id).fetch_one(&mut *tx).await?;
        if active_count != branch_ids.len() as i64 {
            return Err(AppError::BadRequest("one or more branches do not exist or are inactive".into()));
        }
    }
    sqlx::query("DELETE FROM user_branch_memberships WHERE user_id=$1")
        .bind(user_id).execute(&mut *tx).await?;
    for branch_id in &branch_ids {
        sqlx::query("INSERT INTO user_branch_memberships(user_id,branch_id,business_id) VALUES($1,$2,$3)")
            .bind(user_id).bind(branch_id).bind(me.business_id).execute(&mut *tx).await?;
    }
    let primary = branch_ids.first().copied();
    sqlx::query("UPDATE users SET branch_id=$1 WHERE id=$2")
        .bind(primary).bind(user_id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(me), "user.branches", "user", Some(user_id),
        serde_json::json!({"branch_ids": branch_ids.clone(), "legacy_primary_branch_id": primary})).await?;
    tx.commit().await?;
    Ok(serde_json::json!({"id": user_id, "branch_ids": branch_ids, "branch_id": primary}))
}

/// Legacy single-branch endpoint retained for older clients.
pub async fn set_branch(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(b): Json<SetBranch>,
) -> Result<Json<serde_json::Value>> {
    let ids = b.branch_id.into_iter().collect();
    Ok(Json(assign_branches(&db, &me, id, ids).await?))
}

/// Multi-branch assignment endpoint used by the user-management interface.
pub async fn set_branches(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(b): Json<SetBranches>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(assign_branches(&db, &me, id, b.branch_ids).await?))
}

pub async fn get_branches(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND business_id=$2)")
        .bind(id).bind(me.business_id).fetch_one(&db).await?;
    if !exists {
        return Err(AppError::NotFound("user not found".into()));
    }
    let branch_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT m.branch_id FROM user_branch_memberships m JOIN branches b ON b.id=m.branch_id WHERE m.user_id=$1 AND b.business_id=$2 ORDER BY m.branch_id"
    ).bind(id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(serde_json::json!({"id": id, "branch_ids": branch_ids})))
}

pub async fn deactivate_user(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>> {
    if id == me.id {
        return Err(AppError::Conflict(
            "you cannot deactivate your own account".into(),
        ));
    }
    let mut tx = db.begin().await?;
    let n = sqlx::query("UPDATE users SET active=FALSE WHERE id=$1 AND business_id=$2")
        .bind(id)
        .bind(me.business_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("user not found".into()));
    }
    sqlx::query("DELETE FROM sessions WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::log(
        &mut tx,
        Some(&me),
        "user.deactivate",
        "user",
        Some(id),
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "deactivated": id })))
}

pub async fn activate_user(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>> {
    let mut tx = db.begin().await?;
    let n = sqlx::query("UPDATE users SET active=TRUE WHERE id=$1 AND business_id=$2")
        .bind(id)
        .bind(me.business_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("user not found".into()));
    }
    audit::log(
        &mut tx,
        Some(&me),
        "user.activate",
        "user",
        Some(id),
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "activated": id })))
}

pub(crate) fn verify(phash: &str, pw: &str) -> bool {
    PasswordHash::new(phash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// Sets a new password and ends every session of that user. Returns rows affected.
async fn set_password(db: &Db, id: i64, pw: &str, actor: &AuthUser, action: &str) -> Result<u64> {
    let Some(uname): Option<String> = sqlx::query_scalar("SELECT username FROM users WHERE id=$1 AND business_id=$2")
        .bind(id)
        .bind(actor.business_id)
        .fetch_optional(db)
        .await?
    else {
        return Ok(0);
    };
    check_password(pw, &uname)?;
    let pw = pw.to_string();
    let slot = crate::limits::hash_permit().await?;
    let (hash, _) = crate::limits::hashing(slot, move || hash_password(&pw)).await?;
    let hash = hash?;
    let mut tx = db.begin().await?;
    let n = sqlx::query("UPDATE users SET password_hash=$1 WHERE id=$2 AND business_id=$3")
        .bind(hash)
        .bind(id)
        .bind(actor.business_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n > 0 {
        sqlx::query("DELETE FROM sessions WHERE user_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        audit::log(
            &mut tx,
            Some(actor),
            action,
            "user",
            Some(id),
            serde_json::json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(n)
}

/// Re-checks the signed-in user's password before a sensitive account change, with the sign-in rate limits.
pub(crate) async fn require_password(
    db: &Db,
    u: &AuthUser,
    peer: SocketAddr,
    headers: &HeaderMap,
    password: &str,
    failed_action: &str,
) -> Result<()> {
    if password.chars().count() > 128 {
        return Err(AppError::BadRequest("current password is incorrect".into()));
    }
    let ip = crate::security::client_ip(headers, peer);
    let _attempt = crate::limits::Attempt::start(format!("pw|{}", u.id), 2)?;
    let slot = crate::limits::hash_permit().await?;
    if let Some(secs) = crate::security::blocked(db, &ip, &u.username).await? {
        return Err(AppError::TooMany(secs));
    }
    let phash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(u.id)
        .fetch_one(db)
        .await?;
    let cur = password.to_string();
    let (ok, _slot) = crate::limits::hashing(slot, move || verify(&phash, &cur)).await?;
    if !ok {
        crate::security::record_failure(db, &ip, &u.username).await?;
        if let Ok(mut c) = db.acquire().await {
            let _ = audit::log(
                &mut c,
                Some(u),
                failed_action,
                "user",
                Some(u.id),
                serde_json::json!({"reason": "wrong current password"}),
            )
            .await;
        }
        return Err(AppError::BadRequest("current password is incorrect".into()));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct ChangePw {
    current: String,
    new: String,
}

/// Own password change. A wrong current password is a 400 (not 401) so clients do not read it as an expired session.
pub async fn change_password(
    State(db): State<Db>,
    Extension(u): Extension<AuthUser>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<ChangePw>,
) -> Result<Json<serde_json::Value>> {
    require_password(&db, &u, peer, &headers, &b.current, "user.password_change_failed").await?;
    set_password(&db, u.id, &b.new, &u, "user.password_change").await?;
    Ok(Json(
        serde_json::json!({ "ok": true, "note": "all sessions ended; sign in again" }),
    ))
}

#[derive(Deserialize)]
pub struct ResetPw {
    password: String,
}

pub async fn reset_password(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(b): Json<ResetPw>,
) -> Result<Json<serde_json::Value>> {
    if id == me.id {
        return Err(AppError::Conflict(
            "change your own password on the Account tab".into(),
        ));
    }
    if set_password(&db, id, &b.password, &me, "user.password_reset").await? == 0 {
        return Err(AppError::NotFound("user not found".into()));
    }
    Ok(Json(serde_json::json!({ "reset": id })))
}

#[derive(Deserialize)]
pub struct RecoveryPw {
    password: String,
}

/// One-time break-glass recovery. Requires a high-entropy ADMIN_RECOVERY_TOKEN set by the operator.
/// The token fingerprint is recorded in the audit log so it cannot be reused after a successful reset.
pub async fn recover_admin_password(
    State(db): State<Db>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RecoveryPw>,
) -> Result<Json<serde_json::Value>> {
    // Recovery is a public endpoint: throttle guesses independently from ordinary sign-in.
    let ip = crate::security::client_ip(&headers, peer);
    if let Some(secs) = crate::security::blocked(&db, &ip, "admin-recovery").await? {
        return Err(AppError::TooMany(secs));
    }
    let configured = std::env::var("ADMIN_RECOVERY_TOKEN").map_err(|_| AppError::Unauthorized)?;
    let supplied = headers
        .get("x-admin-recovery-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected_hash = Sha256::digest(configured.as_bytes());
    let supplied_hash = Sha256::digest(supplied.as_bytes());
    let matches = expected_hash
        .iter()
        .zip(supplied_hash.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
        && configured.len() >= 32;
    if !matches {
        failed_login(&db, "admin-recovery", None, "bad recovery token", &ip).await;
        crate::security::record_failure(&db, &ip, "admin-recovery").await?;
        return Err(AppError::Unauthorized);
    }
    crate::security::record_success(&db, &ip, "admin-recovery").await?;

    check_password(&body.password, "admin")?;
    let password = body.password.clone();
    let slot = crate::limits::hash_permit().await?;
    let (new_hash, _) = crate::limits::hashing(slot, move || hash_password(&password)).await?;
    let new_hash = new_hash?;
    let fingerprint = hex(&expected_hash);
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(74192831)")
        .execute(&mut *tx)
        .await?;
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM audit_log WHERE action='admin.recovery.completed' AND details->>'token_hash'=$1)")
        .bind(&fingerprint).fetch_one(&mut *tx).await?;
    if used {
        return Err(AppError::Unauthorized);
    }
    let admin_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM users WHERE username='admin' AND role='admin' AND active FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(admin_id) = admin_id else {
        return Err(AppError::NotFound("active admin account not found".into()));
    };
    sqlx::query("UPDATE users SET password_hash=$1 WHERE id=$2")
        .bind(new_hash)
        .bind(admin_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=$1")
        .bind(admin_id)
        .execute(&mut *tx)
        .await?;
    audit::log_as(
        &mut tx,
        Some(admin_id),
        Some("admin"),
        "admin.recovery.completed",
        "user",
        Some(admin_id),
        serde_json::json!({"token_hash": fingerprint, "sessions_revoked": true}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(
        serde_json::json!({"ok": true, "message": "Admin password reset. Sign in with the new password; this recovery token cannot be reused."}),
    ))
}

/// First run: create an admin so the system is usable. Password from ADMIN_PASSWORD, else random and printed once.
pub async fn bootstrap_admin(db: &Db) -> anyhow::Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(db)
        .await?;
    if n > 0 {
        return Ok(());
    }
    let (pw, generated) = match std::env::var("ADMIN_PASSWORD") {
        Ok(p) if check_password(&p, "admin").is_ok() => (p, false),
        Ok(_) => {
            eprintln!("warning: ADMIN_PASSWORD is too weak (10+ characters, not obvious); generating a random one instead");
            let mut b = [0u8; 8];
            OsRng.fill_bytes(&mut b);
            (hex(&b), true)
        }
        _ => {
            let mut b = [0u8; 8];
            OsRng.fill_bytes(&mut b);
            (hex(&b), true)
        }
    };
    let hash = hash_password(&pw).map_err(|_| anyhow::anyhow!("hash failed"))?;
    sqlx::query("INSERT INTO users (username, password_hash, role) VALUES ('admin', $1, 'admin') ON CONFLICT (username) DO NOTHING")
        .bind(hash).execute(db).await?;
    if generated {
        println!("Created user 'admin' with password: {pw}  (change/replace it; shown once)");
    } else {
        println!("Created user 'admin' from ADMIN_PASSWORD");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_business_roles_parse_and_super_admin_is_not_a_business_user() {
        for role in ["business_owner", "administrator", "manager", "accountant", "salesperson", "storekeeper", "viewer"] {
            assert!(Role::parse(role).is_some(), "{role} should parse");
        }
        assert_eq!(Role::parse("super_admin"), None);
    }

    #[test]
    fn coarse_route_groups_do_not_grant_pos_to_read_only_or_back_office_roles() {
        assert!(Role::Viewer.allows(Role::Cashier) == false);
        assert!(Role::Accountant.allows(Role::Cashier) == false);
        assert!(Role::Storekeeper.allows(Role::Cashier) == false);
        assert!(Role::Salesperson.allows(Role::Cashier));
        assert!(Role::Manager.allows(Role::Manager));
        assert!(Role::BusinessOwner.allows(Role::Admin));
    }

    #[test]
    fn module_permissions_separate_accounting_stock_sales_and_read_only_roles() {
        use axum::http::Method;
        assert!(Role::Accountant.can_access(Role::Manager, &Method::GET, "/journal-entries"));
        assert!(Role::Admin.can_access(Role::Manager, &Method::GET, "/accounts"));
        assert!(!Role::Accountant.can_access(Role::Manager, &Method::POST, "/sales"));
        assert!(Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/inventory/adjust"));
        assert!(Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/purchase-orders/12/receive"));
        assert!(!Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/purchase-orders"));
        assert!(!Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/suppliers"));
        assert!(!Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/products"));
        assert!(!Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/expenses"));
        assert!(Role::Salesperson.can_access(Role::Cashier, &Method::POST, "/sales"));
        assert!(!Role::Salesperson.can_access(Role::Cashier, &Method::GET, "/reports/summary"));
        assert!(Role::Viewer.can_access(Role::Manager, &Method::GET, "/reports/summary"));
        assert!(!Role::Viewer.can_access(Role::Manager, &Method::POST, "/inventory/adjust"));
        assert!(!Role::Viewer.can_access(Role::Admin, &Method::GET, "/users"));
        assert!(!Role::Salesperson.can_access(Role::Manager, &Method::GET, "/shifts"));
        assert!(Role::Salesperson.can_access(Role::Cashier, &Method::GET, "/shifts/current"));
        assert!(!Role::Salesperson.can_access(Role::Manager, &Method::POST, "/till/sessions/12/force-close"));
        assert!(Role::Manager.can_access(Role::Manager, &Method::POST, "/till/sessions/12/force-close"));
        assert!(!Role::Storekeeper.can_access(Role::Manager, &Method::POST, "/branches"));
        assert!(!Role::Manager.can_access(Role::Manager, &Method::POST, "/branches"));
        assert!(Role::BusinessOwner.can_access(Role::Manager, &Method::POST, "/branches"));
        assert!(!Role::Salesperson.can_access(Role::Manager, &Method::POST, "/sales/12/returns"));
    }

    #[test]
    fn password_policy_accepts_a_long_unique_password() {
        assert!(check_password("Nabibia-Secure-2026!Passphrase", "admin").is_ok());
    }

    #[test]
    fn password_policy_rejects_short_common_and_username_passwords() {
        assert!(check_password("short", "admin").is_err());
        assert!(check_password("password123", "admin").is_err());
        assert!(check_password("DennisNangendo!", "DennisNangendo!").is_err());
    }

    #[test]
    fn password_policy_rejects_passwords_over_128_characters() {
        assert!(check_password(&"x".repeat(129), "admin").is_err());
    }

    #[test]
    fn stored_session_token_hash_is_fixed_length_and_not_the_token() {
        let token = "test-session-token";
        let digest = token_hash(token);
        assert_eq!(digest.len(), 64);
        assert_ne!(digest, token);
        assert_eq!(digest, token_hash(token));
    }

    #[test]
    fn argon2_password_hash_verifies_only_the_correct_password() {
        let password = "Nabibia-Secure-2026!Passphrase";
        let hash =
            hash_password(password).unwrap_or_else(|_| panic!("password hashing should work"));
        assert!(verify(&hash, password));
        assert!(!verify(&hash, "incorrect-password"));
    }
}
