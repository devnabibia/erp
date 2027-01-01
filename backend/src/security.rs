use super::*;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static FAILURES: Mutex<Option<HashMap<String, (u32, Instant)>>> = Mutex::new(None);
const LOCK: Duration = Duration::from_secs(15 * 60);

fn failures<T>(f: impl FnOnce(&mut HashMap<String, (u32, Instant)>) -> T) -> T {
    f(FAILURES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

// Checks a username and password. Five wrong tries from one address lock that name there for 15 minutes.
pub async fn verify(app: &App, ip: &str, username: &str, password: String) -> Result<(i64, String), Err_> {
    let wrong = || Err_(StatusCode::UNAUTHORIZED, "Wrong username or password".into());
    let key = format!("{ip} {username}");
    let locked = failures(|m| {
        m.retain(|_, v| v.1.elapsed() < LOCK);
        m.get(&key).is_some_and(|v| v.0 >= 5)
    });
    if locked { return Err(bad("Too many wrong passwords. Wait 15 minutes.")); }
    let row: Option<(i64, String, String)> = app.db().query_row(
        "SELECT id,hash,role FROM users WHERE username=?1 AND disabled=0", [username],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    let permit = HASHING.acquire().await.map_err(|_| wrong())?;
    let h = row.as_ref().map(|r| r.1.clone()).unwrap_or_default();
    let ok = tokio::task::spawn_blocking(move || PasswordHash::new(&h)
        .is_ok_and(|p| Argon2::default().verify_password(password.as_bytes(), &p).is_ok()))
        .await.map_err(|_| wrong())?;
    drop(permit);
    match row {
        Some((id, _, role)) if ok => { failures(|m| m.remove(&key)); Ok((id, role)) }
        _ => {
            failures(|m| { let v = m.entry(key).or_insert((0, Instant::now())); v.0 += 1; v.1 = Instant::now(); });
            Err(wrong())
        }
    }
}

#[derive(Deserialize)]
pub struct Approval { username: String, password: String }

// Admins act on their own. Anyone else needs an admin to enter their login.
pub async fn approve(app: &App, u: &User, a: Option<Approval>) -> Result<Option<i64>, Err_> {
    if u.role == "admin" { return Ok(None); }
    let a = a.ok_or_else(|| bad("A manager must approve this"))?;
    let (id, role) = verify(app, &u.ip, &a.username, a.password).await
        .map_err(|e| bad(&format!("Approval failed: {}", e.1)))?;
    if role != "admin" { return Err(bad("The approver must be an admin")); }
    Ok(Some(id))
}

pub fn audit(db: &Connection, u: &User, approver: Option<i64>, action: &str, detail: String) -> Result<(), Err_> {
    db.execute("INSERT INTO audit(branch_id,user_id,approver_id,action,detail) VALUES(?1,?2,?3,?4,?5)",
        params![u.branch, u.id, approver, action, detail])?;
    Ok(())
}

pub async fn activity(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT datetime(a.at,'+3 hours'),u.username,p.username,a.action,a.detail FROM audit a
        JOIN users u ON u.id=a.user_id LEFT JOIN users p ON p.id=a.approver_id ORDER BY a.id DESC LIMIT 200")?;
    let rows: Vec<Value> = q.query_map([], |r| Ok(json!({ "at": r.get::<_, String>(0)?, "user": r.get::<_, String>(1)?,
        "approver": r.get::<_, Option<String>>(2)?, "action": r.get::<_, String>(3)?, "detail": r.get::<_, String>(4)? })))?
        .collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}

pub async fn logout(State(app): State<App>, u: User, headers: axum::http::HeaderMap) -> Res {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    app.db().execute("DELETE FROM sessions WHERE token=?1 AND user_id=?2", params![token, u.id])?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn staff(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT id,username,role,disabled FROM users ORDER BY username")?;
    let rows: Vec<Value> = q.query_map([], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "username": r.get::<_, String>(1)?,
        "role": r.get::<_, String>(2)?, "disabled": r.get::<_, bool>(3)? })))?.collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
pub struct Password { user_id: Option<i64>, current: Option<String>, password: String }
// Without user_id: change your own (current password required). With it: admin reset.
pub async fn set_password(State(app): State<App>, u: User, Json(p): Json<Password>) -> Res {
    if p.password.len() < 8 { return Err(bad("Password needs 8 or more characters")); }
    let target = p.user_id.unwrap_or(u.id);
    if p.user_id.is_some() {
        u.admin()?;
    } else {
        let name: String = app.db().query_row("SELECT username FROM users WHERE id=?1", [u.id], |r| r.get(0))?;
        verify(&app, &u.ip, &name, p.current.unwrap_or_default()).await.map_err(|e| bad(&e.1))?;
    }
    let new_hash = hash(&p.password);
    let db = app.db();
    if db.execute("UPDATE users SET hash=?1 WHERE id=?2", params![new_hash, target])? == 0 { return Err(bad("No such user")); }
    db.execute("DELETE FROM sessions WHERE user_id=?1", [target])?;
    audit(&db, &u, None, "Password changed", format!("user #{target}"))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Disable { user_id: i64, disabled: bool }
pub async fn disable(State(app): State<App>, u: User, Json(d): Json<Disable>) -> Res {
    u.admin()?;
    if d.user_id == u.id { return Err(bad("You cannot disable yourself")); }
    let db = app.db();
    db.execute("UPDATE users SET disabled=?1 WHERE id=?2", params![d.disabled, d.user_id])?;
    db.execute("DELETE FROM sessions WHERE user_id=?1", [d.user_id])?;
    audit(&db, &u, None, if d.disabled { "Staff disabled" } else { "Staff enabled" }, format!("user #{}", d.user_id))?;
    Ok(Json(json!({ "ok": true })))
}

// Writes a consistent copy of the live database and keeps the newest 28.
pub fn backup(db: &Connection) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let dir = std::env::var("BACKUP_DIR").unwrap_or_else(|_| "backups".into());
    std::fs::create_dir_all(&dir)?;
    let stamp: String = db.query_row("SELECT strftime('%Y%m%d-%H%M%f','now','+3 hours')", [], |r| r.get(0))?;
    let path = format!("{dir}/erp-{stamp}.db");
    db.execute("VACUUM INTO ?1", [&path])?;
    let mut old: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("erp-") && n.ends_with(".db")))
        .collect();
    old.sort();
    for p in old.iter().rev().skip(28) { std::fs::remove_file(p)?; }
    Ok(path)
}

pub async fn backup_now(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let task = app.clone();
    let path = tokio::task::spawn_blocking(move || backup(&task.db()).map_err(|e| e.to_string()))
        .await.map_err(|_| bad("Backup failed"))?.map_err(|e| bad(&format!("Backup failed: {e}")))?;
    audit(&app.db(), &u, None, "Backup", path.clone())?;
    Ok(Json(json!({ "path": path })))
}

// One backup at start, then every BACKUP_HOURS (default 6).
pub fn schedule(app: App) {
    let hours: u64 = std::env::var("BACKUP_HOURS").ok().and_then(|h| h.parse().ok()).filter(|h| *h > 0).unwrap_or(6);
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(hours * 3600));
        loop {
            timer.tick().await;
            let task = app.clone();
            match tokio::task::spawn_blocking(move || backup(&task.db()).map_err(|e| e.to_string())).await {
                Ok(Ok(path)) => println!("backup: {path}"),
                other => eprintln!("BACKUP FAILED: {other:?}"),
            }
        }
    });
}
