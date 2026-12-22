//! Hardening: security headers + CSP, login rate limiting, client IP handling.
//!
//! Environment:
//!   TRUST_PROXY=1   the app sits behind a reverse proxy that sets X-Real-IP / X-Forwarded-Proto (never set this when the app is directly exposed)
//!   CSP_MODE=enforce|report-only|off   (default enforce)
//!   HSTS=1          send Strict-Transport-Security even without a proxy header (use when the proxy terminates TLS but doesn't forward the scheme)
//!   LOGIN_BLOCK_SECS   how long a rate-limit block lasts (default 900)
use axum::{
    extract::Request,
    http::{header::HeaderName, HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

pub const INDEX_HTML: &str = include_str!("../web/index.html");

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
        "camera=(), microphone=(), geolocation=(), payment=()",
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

// ---------------------------------------------------------------- login rate limiting (in memory, per instance)
const WINDOW: Duration = Duration::from_secs(15 * 60);
const MAX_PER_IP: u32 = 10; // failed sign-ins from one address
const MAX_PER_IP_USER: u32 = 5; // failed sign-ins for one username from one address
const MAX_PER_USER: u32 = 30; // failed sign-ins for one username from anywhere (distributed guessing)

struct Bucket {
    fails: u32,
    since: Instant,
    blocked_until: Option<Instant>,
}
fn buckets() -> &'static Mutex<HashMap<String, Bucket>> {
    static B: OnceLock<Mutex<HashMap<String, Bucket>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
}
fn block_for() -> Duration {
    Duration::from_secs(
        std::env::var("LOGIN_BLOCK_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(WINDOW.as_secs()),
    )
}
fn keys(ip: &str, user: &str) -> [(String, u32, &'static str); 3] {
    let u: String = user.trim().to_lowercase().chars().take(100).collect();
    [
        (format!("ip:{ip}"), MAX_PER_IP, "address"),
        (format!("iu:{ip}|{u}"), MAX_PER_IP_USER, "address+username"),
        (format!("u:{u}"), MAX_PER_USER, "username"),
    ]
}

/// Seconds until the next attempt is allowed, if this (address, username) is currently blocked.
pub fn blocked(ip: &str, user: &str) -> Option<u64> {
    let mut m = buckets().lock().unwrap();
    let now = Instant::now();
    let mut worst: Option<u64> = None;
    for (k, _, _) in keys(ip, user) {
        if let Some(b) = m.get(&k) {
            match b.blocked_until {
                Some(t) if t > now => worst = Some(worst.unwrap_or(0).max((t - now).as_secs() + 1)),
                Some(_) => {
                    m.remove(&k);
                }
                None => {}
            }
        }
    }
    worst
}

/// Count a failed sign-in. Returns the scope ("address", "username", ...) if this failure started a new block.
pub fn record_failure(ip: &str, user: &str) -> Option<&'static str> {
    let mut m = buckets().lock().unwrap();
    let now = Instant::now();
    if m.len() > 50_000 {
        m.retain(|_, b| {
            b.blocked_until.is_some_and(|t| t > now) || now.duration_since(b.since) < WINDOW
        });
    }
    let mut started = None;
    for (k, max, scope) in keys(ip, user) {
        let b = m.entry(k).or_insert(Bucket {
            fails: 0,
            since: now,
            blocked_until: None,
        });
        if now.duration_since(b.since) >= WINDOW && b.blocked_until.is_none() {
            b.fails = 0;
            b.since = now;
        }
        b.fails += 1;
        if b.fails >= max && b.blocked_until.is_none() {
            b.blocked_until = Some(now + block_for());
            started.get_or_insert(scope);
        }
    }
    started
}

/// A correct password clears the per-(address, username) counter only; an attacker's address counter is untouched.
pub fn record_success(ip: &str, user: &str) {
    let [_, (iu, _, _), _] = keys(ip, user);
    buckets().lock().unwrap().remove(&iu);
}
