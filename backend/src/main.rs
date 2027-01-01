use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::net::SocketAddr;
use axum::{extract::{ConnectInfo, FromRequestParts, State}, http::{request::Parts, StatusCode},
    response::{IntoResponse, Response}, routing::{get, post}, Json, Router};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::TransactionBehavior;
use tower_http::{catch_panic::CatchPanicLayer, services::ServeDir};

mod mpesa;
mod ops;
mod supply;
mod stocktake;
mod customers;
mod printer;
mod records;
mod pricing;
mod reports;
mod security;

type Db = r2d2::PooledConnection<SqliteConnectionManager>;

#[derive(Clone)]
struct App(r2d2::Pool<SqliteConnectionManager>);
impl App {
    // Handlers never hold a connection across an await.
    fn db(&self) -> Db { self.0.get().expect("database unavailable") }
}

// Password hashing uses a lot of memory and CPU, so only a few run at once.
static HASHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

struct Err_(StatusCode, String);
impl IntoResponse for Err_ {
    fn into_response(self) -> Response { (self.0, Json(json!({ "error": self.1 }))).into_response() }
}
impl From<rusqlite::Error> for Err_ {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("db: {e}");
        bad("Could not save. Check for a duplicate barcode or invalid value.")
    }
}
fn bad(m: &str) -> Err_ { Err_(StatusCode::BAD_REQUEST, m.into()) }
type Res = Result<Json<Value>, Err_>;

struct User { id: i64, role: String, branch: i64, ip: String }

// X-Forwarded-For can be forged, so it is read only when TRUST_PROXY says a proxy sets it.
struct ClientIp(String);
fn client_ip(p: &Parts) -> String {
    let forwarded = std::env::var("TRUST_PROXY").is_ok_and(|v| v == "1").then(|| p.headers.get("x-forwarded-for")
        .and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next()).map(|v| v.trim().to_string())).flatten();
    forwarded.unwrap_or_else(|| p.extensions.get::<ConnectInfo<SocketAddr>>().map_or_else(String::new, |c| c.0.ip().to_string()))
}
impl FromRequestParts<App> for ClientIp {
    type Rejection = Err_;
    async fn from_request_parts(p: &mut Parts, _: &App) -> Result<Self, Err_> { Ok(ClientIp(client_ip(p))) }
}
impl User {
    fn admin(&self) -> Result<(), Err_> {
        if self.role == "admin" { Ok(()) } else { Err(Err_(StatusCode::FORBIDDEN, "Admins only".into())) }
    }
}
impl FromRequestParts<App> for User {
    type Rejection = Err_;
    async fn from_request_parts(p: &mut Parts, app: &App) -> Result<Self, Err_> {
        let token = p.headers.get("authorization").and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
        let ip = client_ip(p);
        app.db().query_row(
            "SELECT u.id,u.role,u.branch_id FROM sessions s JOIN users u ON u.id=s.user_id
             WHERE s.token=?1 AND u.disabled=0 AND s.expires>datetime('now')",
            [token], |r| Ok(User { id: r.get(0)?, role: r.get(1)?, branch: r.get(2)?, ip: ip.clone() }),
        ).optional()?.ok_or(Err_(StatusCode::UNAUTHORIZED, "Sign in again".into()))
    }
}

fn hash(pw: &str) -> String {
    Argon2::default().hash_password(pw.as_bytes(), &SaltString::generate(&mut OsRng))
        .expect("hashing failed").to_string()
}

#[derive(Deserialize)]
struct Login { username: String, password: String }
async fn login(State(app): State<App>, ClientIp(ip): ClientIp, Json(l): Json<Login>) -> Res {
    let (id, role) = security::verify(&app, &ip, &l.username, l.password).await?;
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    let token: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let db = app.db();
    db.execute("DELETE FROM sessions WHERE expires<=datetime('now')", [])?;
    db.execute("INSERT INTO sessions VALUES(?1,?2,datetime('now','+12 hours'))", params![token, id])?;
    Ok(Json(json!({ "token": token, "role": role })))
}

#[derive(Deserialize)]
struct NewUser { username: String, password: String, role: String }
async fn add_user(State(app): State<App>, u: User, Json(n): Json<NewUser>) -> Res {
    u.admin()?;
    if n.password.len() < 8 { return Err(bad("Password needs 8 or more characters")); }
    app.db().execute("INSERT INTO users(username,hash,role,branch_id) VALUES(?1,?2,?3,?4)",
        params![n.username, hash(&n.password), n.role, u.branch])?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, Deserialize)]
struct Product {
    #[serde(default)] id: i64,
    barcode: String, name: String, price: i64, vat_bps: i64,
    #[serde(default)] stock: i64,
    reorder_at: i64,
    #[serde(default)] per: i64,
    #[serde(default)] promo_buy: i64,
    #[serde(default)] promo_free: i64,
    #[serde(default)] category: String,
}
async fn products(State(app): State<App>, u: User) -> Result<Json<Vec<Product>>, Err_> {
    let db = app.db();
    let mut q = db.prepare("SELECT p.id,barcode,name,price,vat_bps,COALESCE(s.qty,0),reorder_at,per,promo_buy,promo_free,category FROM products p
        LEFT JOIN stock s ON s.product_id=p.id AND s.branch_id=?1 WHERE p.removed=0 ORDER BY name")?;
    let rows = q.query_map([u.branch], |r| Ok(Product { id: r.get(0)?, barcode: r.get(1)?, name: r.get(2)?,
        price: r.get(3)?, vat_bps: r.get(4)?, stock: r.get(5)?, reorder_at: r.get(6)?, per: r.get(7)?, promo_buy: r.get(8)?, promo_free: r.get(9)?, category: r.get(10)? }))?
        .collect::<Result<_, _>>()?;
    Ok(Json(rows))
}
// Creates a product, or updates it when the barcode exists. Stock only moves via purchases and sales.
async fn save_product(State(app): State<App>, u: User, Json(p): Json<Product>) -> Res {
    u.admin()?;
    if p.barcode.trim().is_empty() || p.name.trim().is_empty() { return Err(bad("Barcode and name are required")); }
    let db = app.db();
    let old: Option<i64> = db.query_row("SELECT price FROM products WHERE barcode=?1", [p.barcode.trim()], |r| r.get(0)).optional()?;
    if let Some(old) = old.filter(|old| *old != p.price) {
        security::audit(&db, &u, None, "Price change", format!("{}: {:.2} to {:.2}", p.name.trim(), old as f64 / 100.0, p.price as f64 / 100.0))?;
    }
    db.execute("INSERT INTO products(barcode,name,price,vat_bps,reorder_at) VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(barcode) DO UPDATE SET name=?2,price=?3,vat_bps=?4,reorder_at=?5,removed=0",
        params![p.barcode.trim(), p.name.trim(), p.price, p.vat_bps, p.reorder_at])?;
    Ok(Json(json!({ "ok": true })))
}

async fn suppliers(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT id,name,phone FROM suppliers WHERE removed=0 ORDER BY name")?;
    let rows: Vec<Value> = q.query_map([], |r| Ok(json!({ "id": r.get::<_, i64>(0)?,
        "name": r.get::<_, String>(1)?, "phone": r.get::<_, String>(2)? })))?.collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}
#[derive(Deserialize)]
struct Supplier { name: String, phone: String }
async fn add_supplier(State(app): State<App>, u: User, Json(s): Json<Supplier>) -> Res {
    u.admin()?;
    if s.name.trim().is_empty() { return Err(bad("Supplier name is required")); }
    app.db().execute("INSERT INTO suppliers(name,phone) VALUES(?1,?2)", params![s.name, s.phone])?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Purchase { supplier_id: i64, product_id: i64, qty: i64, unit_cost: i64 }
async fn receive(State(app): State<App>, u: User, Json(p): Json<Purchase>) -> Res {
    u.admin()?;
    if p.qty <= 0 || p.unit_cost < 0 { return Err(bad("Enter a positive quantity and cost")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO purchases(supplier_id,product_id,qty,unit_cost,branch_id) VALUES(?1,?2,?3,?4,?5)",
        params![p.supplier_id, p.product_id, p.qty, p.unit_cost, u.branch])?;
    tx.execute("INSERT INTO stock VALUES(?1,?2,?3) ON CONFLICT DO UPDATE SET qty=qty+?3", params![u.branch, p.product_id, p.qty])?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, Deserialize)]
struct Line { product_id: i64, qty: i64, discount: Option<i64> }
#[derive(Deserialize)]
struct Sale { customer: Option<i64>, credit: Option<bool>, cash: Option<i64>, method: String, items: Vec<Line>, key: Option<String>, approval: Option<security::Approval> }
// Prices come from the database, never the client. Any failure rolls back the whole sale.
async fn sell(State(app): State<App>, u: User, Json(s): Json<Sale>) -> Res {
    if s.method == "mpesa" && mpesa::enabled() { return Err(bad("Use the M-Pesa payment request")); }
    pricing::approve_discounts(&app, &u, &s.items, s.approval).await?;
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A retry with the same key returns the sale already saved instead of charging twice.
    if let Some(key) = &s.key {
        let done: Option<(i64, i64, i64)> = tx.query_row("SELECT id,total,vat FROM sales WHERE user_id=?1 AND request_key=?2",
            params![u.id, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        if let Some((id, total, vat)) = done { return Ok(Json(json!({ "id": id, "total": total, "vat": vat }))); }
    }
    let (id, total, vat) = record(&tx, &u, open_shift(&tx, &u)?, &s.method, &s.items)?;
    let cash = s.cash.unwrap_or(0);
    if cash < 0 || (cash > 0 && (s.method == "cash" || cash >= total)) { return Err(bad("The cash part must be less than the total")); }
    let credit = s.credit.unwrap_or(false);
    if credit && (s.method != "cash" || cash > 0) { return Err(bad("A credit sale cannot also take payment")); }
    tx.execute("UPDATE sales SET request_key=?1,cash_part=?2 WHERE id=?3", params![s.key, cash, id])?;
    customers::attach(&tx, id, s.customer, credit)?;
    tx.commit()?;
    Ok(Json(json!({ "id": id, "total": total, "vat": vat })))
}

fn open_shift(db: &Connection, u: &User) -> Result<i64, Err_> {
    db.query_row("SELECT id FROM shifts WHERE user_id=?1 AND closed_at IS NULL", [u.id], |r| r.get(0))
        .optional()?.ok_or_else(|| bad("Open a shift first"))
}

// Records a sale inside the caller's transaction. Returns (id, total, vat).
fn record(tx: &Connection, u: &User, shift: i64, method: &str, items: &[Line]) -> Result<(i64, i64, i64), Err_> {
    if items.is_empty() { return Err(bad("The cart is empty")); }
    tx.execute("INSERT INTO sales(user_id,method,branch_id,shift_id) VALUES(?1,?2,?3,?4)", params![u.id, method, u.branch, shift])?;
    let id = tx.last_insert_rowid();
    let (mut total, mut vat) = (0i64, 0i64);
    for l in items {
        let pct = l.discount.unwrap_or(0);
        if !(0..=100).contains(&pct) { return Err(bad("Invalid discount")); }
        let (price, bps, per, buy, free): (i64, i64, i64, i64, i64) = tx.query_row(
            "SELECT price,vat_bps,per,promo_buy,promo_free FROM products WHERE id=?1 AND removed=0",
            [l.product_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        if l.qty <= 0 || l.qty > 10_000 * per { return Err(bad("Invalid quantity")); }
        let n = tx.execute("UPDATE stock SET qty=qty-?1 WHERE product_id=?2 AND qty>=?1 AND branch_id=?3",
            params![l.qty, l.product_id, u.branch])?;
        if n == 0 { return Err(bad("Not enough stock")); }
        let line = pricing::line(price, l.qty, per, buy, free, pct);
        tx.execute("INSERT INTO sale_items(sale_id,product_id,qty,price,amount) VALUES(?1,?2,?3,?4,?5)",
            params![id, l.product_id, l.qty, price, line])?;
        total += line;
        vat += (line * bps + (10_000 + bps) / 2) / (10_000 + bps); // VAT-inclusive prices
    }
    tx.execute("UPDATE sales SET total=?1,vat=?2 WHERE id=?3", params![total, vat, id])?;
    Ok((id, total, vat))
}

#[derive(Deserialize)]
struct Adjust { product_id: i64, qty: i64, reason: String }
async fn adjust(State(app): State<App>, u: User, Json(a): Json<Adjust>) -> Res {
    u.admin()?;
    if a.qty == 0 || a.reason.trim().is_empty() { return Err(bad("Enter a quantity and a reason")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let n = {
        tx.execute("INSERT OR IGNORE INTO stock VALUES(?1,?2,0)", params![u.branch, a.product_id])?;
        tx.execute("UPDATE stock SET qty=qty+?1 WHERE product_id=?2 AND branch_id=?3 AND qty+?1>=0", params![a.qty, a.product_id, u.branch])?
    };
    if n == 0 { return Err(bad("Stock cannot go below zero")); }
    tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) VALUES(?1,?2,?3,?4)", params![a.product_id, a.qty, a.reason.trim(), u.branch])?;
    security::audit(&tx, &u, None, "Stock adjustment", format!("product #{}: {:+} ({})", a.product_id, a.qty, a.reason.trim()))?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

async fn moves(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT datetime(m.at,'+3 hours'),p.name,m.qty,m.reason FROM moves m
        JOIN products p ON p.id=m.product_id WHERE m.branch_id=?1 ORDER BY m.id DESC LIMIT 100")?;
    let rows: Vec<Value> = q.query_map([u.branch], |r| Ok(json!({ "at": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
        "qty": r.get::<_, i64>(2)?, "reason": r.get::<_, String>(3)? })))?.collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
struct Void { sale_id: i64, reason: String, approval: Option<security::Approval> }
// Cancels a whole sale once and returns its items to stock.
async fn void_sale(State(app): State<App>, u: User, Json(v): Json<Void>) -> Res {
    let approver = security::approve(&app, &u, v.approval).await?;
    if v.reason.trim().is_empty() { return Err(bad("Enter a reason")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let here: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sales WHERE id=?1 AND branch_id=?2)", params![v.sale_id, u.branch], |r| r.get(0))?;
    if !here { return Err(bad("Sale not found in this branch")); }
    let closed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sales s JOIN shifts h ON h.id=s.shift_id WHERE s.id=?1 AND h.closed_at IS NOT NULL)",
        [v.sale_id], |r| r.get(0))?;
    if closed { return Err(bad("That shift is closed. Use Return item instead.")); }
    security::audit(&tx, &u, approver, "Void", format!("sale #{} ({})", v.sale_id, v.reason.trim()))?;
    let has_returns: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM returns WHERE sale_id=?1)", [v.sale_id], |r| r.get(0))?;
    if has_returns { return Err(bad("This sale has returns. Return the remaining items instead.")); }
    tx.execute("INSERT INTO voids(sale_id,user_id,reason) VALUES(?1,?2,?3)", params![v.sale_id, u.id, v.reason.trim()])
        .map_err(|_| bad("Sale not found or already voided"))?;
    tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) SELECT product_id,qty,'Void #'||sale_id,branch_id
        FROM sale_items JOIN sales ON sales.id=sale_id WHERE sale_id=?1", [v.sale_id])?;
    tx.execute("UPDATE stock SET qty=qty+(SELECT SUM(qty) FROM sale_items WHERE sale_id=?1 AND product_id=stock.product_id)
        WHERE branch_id=(SELECT branch_id FROM sales WHERE id=?1) AND product_id IN (SELECT product_id FROM sale_items WHERE sale_id=?1)", [v.sale_id])?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

// Today in East Africa Time (UTC+3).
async fn report(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT method,SUM(n),SUM(total),SUM(vat) FROM (
        SELECT CASE WHEN credit>0 THEN 'credit' ELSE method END AS method,1 AS n,total-cash_part AS total,vat FROM sales WHERE date(at,'+3 hours')=date('now','+3 hours') AND branch_id=?1
          AND id NOT IN (SELECT sale_id FROM voids)
        UNION ALL SELECT 'cash',0,cash_part,0 FROM sales WHERE cash_part>0 AND date(at,'+3 hours')=date('now','+3 hours')
          AND branch_id=?1 AND id NOT IN (SELECT sale_id FROM voids)
        UNION ALL SELECT CASE WHEN s.credit>0 THEN 'credit' WHEN s.cash_part>0 THEN 'cash' ELSE s.method END,0,-r.refund,-r.vat FROM returns r JOIN sales s ON s.id=r.sale_id
          WHERE date(r.at,'+3 hours')=date('now','+3 hours') AND s.branch_id=?1
        ) GROUP BY method")?;
    let rows: Vec<Value> = q.query_map([u.branch], |r| Ok(json!({ "method": r.get::<_, String>(0)?,
        "count": r.get::<_, i64>(1)?, "total": r.get::<_, i64>(2)?, "vat": r.get::<_, i64>(3)? })))?
        .collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}

async fn health(State(app): State<App>) -> Res {
    app.db().query_row("SELECT 1", [], |_| Ok(()))?;
    Ok(Json(json!({ "ok": true })))
}

// Finish requests in progress on Ctrl+C or a service stop.
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("signal handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // On hosts with a temporary filesystem, point DB_PATH at a persistent disk.
    let path = std::env::var("DB_PATH").unwrap_or_else(|_| "erp.db".into());
    let db = Connection::open(&path)?;
    db.execute_batch(include_str!("schema.sql"))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    const STEPS: [&str; 15] = [
        include_str!("v1.sql"), include_str!("v2.sql"), include_str!("v3.sql"), include_str!("v4.sql"), include_str!("v5.sql"),
        include_str!("v6.sql"), include_str!("v7.sql"), include_str!("v8.sql"), include_str!("v9.sql"), include_str!("v10.sql"),
        include_str!("v11.sql"), include_str!("v12.sql"), include_str!("v13.sql"), include_str!("v14.sql"), include_str!("v15.sql"),
    ];
    for (sql, step) in STEPS.iter().zip(1..) {
        if version < step { db.execute_batch(sql)?; }
    }
    let count: i64 = db.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
    if count == 0 {
        let pw = std::env::var("ADMIN_PASSWORD").map_err(|_| "Set ADMIN_PASSWORD for the first run")?;
        db.execute("INSERT INTO users(username,hash,role) VALUES('admin',?1,'admin')", [hash(&pw)])?;
    }
    drop(db);
    let manager = SqliteConnectionManager::file(&path)
        .with_init(|c| c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=10000;"));
    let size = std::thread::available_parallelism().map_or(16, |n| n.get() as u32 * 2).max(16);
    let pool = r2d2::Pool::builder().max_size(size).connection_timeout(std::time::Duration::from_secs(5)).build(manager)?;
    let app = App(pool);
    security::schedule(app.clone());
    let router = Router::new()
        .route("/api/health", get(health))
        .route("/api/login", post(login))
        .route("/api/users", post(add_user))
        .route("/api/products", get(products).post(save_product))
        .route("/api/suppliers", get(suppliers).post(add_supplier))
        .route("/api/purchases", post(receive))
        .route("/api/sales", post(sell))
        .route("/api/adjust", post(adjust))
        .route("/api/moves", get(moves))
        .route("/api/voids", post(void_sale))
        .route("/api/branches", get(ops::branches).post(ops::add_branch))
        .route("/api/mybranch", post(ops::switch))
        .route("/api/transfers", post(ops::transfer))
        .route("/api/shifts", get(ops::shifts))
        .route("/api/shifts/open", post(ops::open_shift))
        .route("/api/shifts/close", post(ops::close_shift))
        .route("/api/transactions", get(ops::transactions))
        .route("/api/returns", post(ops::return_item))
        .route("/api/dashboard", get(ops::dashboard))
        .route("/api/mpesa/start", post(mpesa::start))
        .route("/api/mpesa/check", post(mpesa::check))
        .route("/api/mpesa/unmatched", get(mpesa::unmatched))
        .route("/api/mpesa/callback", post(mpesa::callback))
        .route("/api/expenses", get(ops::expenses).post(ops::add_expense))
        .route("/api/expenses/cancel", post(ops::cancel_expense))
        .route("/api/logout", post(security::logout))
        .route("/api/staff", get(security::staff))
        .route("/api/staff/disable", post(security::disable))
        .route("/api/password", post(security::set_password))
        .route("/api/activity", get(security::activity))
        .route("/api/backup", post(security::backup_now))
        .route("/api/import", post(reports::import))
        .route("/api/profit", get(reports::profit))
        .route("/api/options", post(pricing::options))
        .route("/api/supply", get(supply::overview))
        .route("/api/orders", post(supply::order))
        .route("/api/orders/close", post(supply::close))
        .route("/api/supplier-payments", post(supply::pay))
        .route("/api/batches", post(stocktake::add_batch))
        .route("/api/expiring", get(stocktake::expiring))
        .route("/api/count", post(stocktake::count))
        .route("/api/customers", get(customers::list).post(customers::save))
        .route("/api/repayments", post(customers::repay))
        .route("/api/redemptions", post(customers::redeem))
        .route("/api/print", post(printer::receipt))
        .route("/api/edit", post(records::edit))
        .route("/api/remove", post(records::remove))
        .route("/api/report", get(report))
        .fallback_service(ServeDir::new("../frontend/dist"))
        .layer(CatchPanicLayer::new()) // a bug in one request must not drop the connection silently
        .with_state(app);
    let address = std::env::var("BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("http://{address}");
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}
