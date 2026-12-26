//! Hardening: security headers + CSP, login rate limiting, client IP handling.
//!
//! Environment:
//!   TRUST_PROXY=1   the app sits behind a reverse proxy that sets X-Real-IP / X-Forwarded-Proto (never set this when the app is directly exposed)
//!   CSP_MODE=enforce|report-only|off   (default enforce)
//!   HSTS=1          send Strict-Transport-Security even without a proxy header (use when the proxy terminates TLS but doesn't forward the scheme)
//!   LOGIN_BLOCK_SECS   how long a rate-limit block lasts (default 900)
use crate::{db::Db, error::Result};
use axum::{
    extract::Request,
    http::{
        header::{HeaderName, CACHE_CONTROL, ETAG, IF_NONE_MATCH},
        HeaderMap, HeaderValue, StatusCode,
    },
    middleware::Next,
    response::{Html, IntoResponse, Response},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::OnceLock,
};

pub const INDEX_HTML: &str = include_str!("../web/index.html");

/// The page holds no business data, so the browser may keep it and only ask whether it has changed.
pub async fn page(req: HeaderMap) -> Response {
    static TAG: OnceLock<String> = OnceLock::new();
    let tag = TAG.get_or_init(|| {
        format!("W/\"{}\"", STANDARD.encode(Sha256::digest(INDEX_HTML.as_bytes())))
    });
    let cache = [(CACHE_CONTROL, "no-cache"), (ETAG, tag.as_str())];
    let unchanged = req
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == tag));
    if unchanged {
        (StatusCode::NOT_MODIFIED, cache).into_response()
    } else {
        (cache, Html(INDEX_HTML)).into_response()
    }
}

fn env_is(name: &str, v: &str) -> bool {
    std::env::var(name)
        .map(|x| x.eq_ignore_ascii_case(v))
        .unwrap_or(false)
}
pub fn trust_proxy() -> bool {
    std::env::var("TRUST_PROXY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}
fn csp_mode() -> String {
    std::env::var("CSP_MODE")
        .unwrap_or_else(|_| "enforce".into())
        .to_lowercase()
}

fn between<'a>(html: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let a = html.find(open)? + open.len();
    let b = html[a..].find(close)? + a;
    Some(&html[a..b])
}
fn hash_src(s: &str) -> String {
    format!("'sha256-{}'", STANDARD.encode(Sha256::digest(s.as_bytes())))
}

/// The page's single inline <script> and <style> are allowed by hash, so injected script cannot run even if some
/// user-supplied text were ever rendered unescaped. Inline style="" attributes are allowed (they cannot execute code).
pub fn csp() -> &'static str {
    static CSP: OnceLock<String> = OnceLock::new();
    CSP.get_or_init(|| {
        let script = between(INDEX_HTML, "<script>", "</script>").map(hash_src).unwrap_or_else(|| "'none'".into());
        let style = between(INDEX_HTML, "<style>", "</style>").map(hash_src).unwrap_or_else(|| "'none'".into());
        format!("default-src 'none'; script-src {script}; style-src {style}; style-src-attr 'unsafe-inline'; \
                 connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'")
    })
}

fn set(h: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        h.insert(HeaderName::from_static(name), v);
    }
}

pub async fn headers(req: Request, next: Next) -> Response {
    let https_via_proxy = trust_proxy()
        && req
            .headers()
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https"));
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "no-referrer");
    set(
        h,
        "permissions-policy",
        "camera=(self), microphone=(), geolocation=(), payment=()",
    );
    set(h, "cross-origin-opener-policy", "same-origin");
    set(h, "cross-origin-resource-policy", "same-origin");
    match csp_mode().as_str() {
        "off" => {}
        "report-only" => set(h, "content-security-policy-report-only", csp()),
        _ => set(h, "content-security-policy", csp()),
    }
    if https_via_proxy || env_is("HSTS", "1") {
        set(h, "strict-transport-security", "max-age=31536000");
    }
    // Everything here is private business data: never cache it in the browser or a proxy.
    if !h.contains_key("cache-control") {
        set(h, "cache-control", "no-store");
    }
    res
}

/// The caller's IP. X-Real-IP is only believed when TRUST_PROXY=1 (the proxy must overwrite it, see deploy/ configs).
pub fn client_ip(h: &HeaderMap, peer: SocketAddr) -> String {
    // For hosts whose proxy appends to X-Forwarded-For instead of setting X-Real-IP: the address
    // added by the outermost trusted proxy is N-th from the right; anything left of it is client-supplied.
    let hops: usize = std::env::var("TRUSTED_PROXY_HOPS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if hops > 0 {
        let chain: Vec<&str> = h
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .collect();
        if let Some(ip) = chain
            .len()
            .checked_sub(hops)
            .and_then(|i| chain[i].trim().parse::<IpAddr>().ok())
        {
            return ip.to_string();
        }
    }
    if trust_proxy() {
        if let Some(ip) = h
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
        {
            return ip.to_string();
        }
    }
    peer.ip().to_string()
}

// ---------------------------------------------------------------- login rate limiting (in the database, shared by all instances)
const WINDOW_SECS: u64 = 15 * 60;
const MAX_PER_IP: i32 = 10; // failed sign-ins from one address
const MAX_PER_IP_USER: i32 = 5; // failed sign-ins for one username from one address
const MAX_PER_USER: i32 = 30; // failed sign-ins for one username from anywhere (distributed guessing)

fn block_secs() -> f64 {
    std::env::var("LOGIN_BLOCK_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(WINDOW_SECS) as f64
}
fn keys(ip: &str, user: &str) -> [(String, i32, &'static str); 3] {
    let u: String = user.trim().to_lowercase().chars().take(100).collect();
    [
        (format!("ip:{ip}"), MAX_PER_IP, "address"),
        (format!("iu:{ip}|{u}"), MAX_PER_IP_USER, "address+username"),
        (format!("u:{u}"), MAX_PER_USER, "username"),
    ]
}

/// Seconds until the next attempt is allowed, if this (address, username) is currently blocked.
pub async fn blocked(db: &Db, ip: &str, user: &str) -> Result<Option<u64>> {
    let [(a, ..), (b, ..), (c, ..)] = keys(ip, user);
    let secs: Option<i64> = sqlx::query_scalar(
        "SELECT CEIL(MAX(EXTRACT(EPOCH FROM (blocked_until - now()))))::BIGINT \
         FROM login_throttle WHERE key IN ($1,$2,$3) AND blocked_until > now()",
    )
    .bind(a)
    .bind(b)
    .bind(c)
    .fetch_one(db)
    .await?;
    Ok(secs.map(|s| s.max(1) as u64))
}

/// Count a failed sign-in. Returns the scope ("address", "username", ...) if this failure started a new block.
pub async fn record_failure(db: &Db, ip: &str, user: &str) -> Result<Option<&'static str>> {
    let mut started = None;
    for (key, max, scope) in keys(ip, user) {
        // One statement per counter, so simultaneous failures are all counted. An expired block or window starts again at 1.
        sqlx::query(
            "INSERT INTO login_throttle AS t (key, fails) VALUES ($1, 1) ON CONFLICT (key) DO UPDATE SET \
             fails = CASE WHEN t.blocked_until <= now() OR (t.blocked_until IS NULL AND t.since <= now() - make_interval(secs => $2)) THEN 1 ELSE t.fails + 1 END, \
             since = CASE WHEN t.blocked_until <= now() OR (t.blocked_until IS NULL AND t.since <= now() - make_interval(secs => $2)) THEN now() ELSE t.since END, \
             blocked_until = CASE WHEN t.blocked_until <= now() THEN NULL ELSE t.blocked_until END",
        )
        .bind(&key)
        .bind(WINDOW_SECS as f64)
        .execute(db)
        .await?;
        let new_block = sqlx::query(
            "UPDATE login_throttle SET blocked_until = now() + make_interval(secs => $3) \
             WHERE key = $1 AND fails >= $2 AND blocked_until IS NULL",
        )
        .bind(&key)
        .bind(max)
        .bind(block_secs())
        .execute(db)
        .await?
        .rows_affected();
        if new_block == 1 {
            started.get_or_insert(scope);
        }
    }
    Ok(started)
}

/// A correct password clears the per-(address, username) counter only; an attacker's address counter is untouched.
pub async fn record_success(db: &Db, ip: &str, user: &str) -> Result<()> {
    let [_, (iu, _, _), _] = keys(ip, user);
    sqlx::query("DELETE FROM login_throttle WHERE key = $1")
        .bind(iu)
        .execute(db)
        .await?;
    Ok(())
}

/// Counts an event under `key` in the current window and says whether it is still within `max`.
pub async fn allow(db: &Db, key: &str, max: i32) -> Result<bool> {
    let n: i32 = sqlx::query_scalar(
        "INSERT INTO login_throttle AS t (key, fails) VALUES ($1, 1) ON CONFLICT (key) DO UPDATE SET \
         fails = CASE WHEN t.since <= now() - make_interval(secs => $2) THEN 1 ELSE LEAST(t.fails + 1, 1000000) END, \
         since = CASE WHEN t.since <= now() - make_interval(secs => $2) THEN now() ELSE t.since END \
         RETURNING fails",
    )
    .bind(key)
    .bind(WINDOW_SECS as f64)
    .fetch_one(db)
    .await?;
    Ok(n <= max)
}

/// Drops counters that no longer affect anything.
pub async fn prune(db: &Db) -> Result<()> {
    sqlx::query(
        "DELETE FROM login_throttle WHERE since <= now() - make_interval(secs => $1) \
         AND (blocked_until IS NULL OR blocked_until <= now())",
    )
    .bind(WINDOW_SECS as f64)
    .execute(db)
    .await?;
    Ok(())
}
