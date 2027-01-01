// M-Pesa Express. The result is read with the STK query (server to Safaricom), so an
// incoming callback is never trusted to mark anything as paid.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static TOKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn env(k: &str) -> Result<String, Err_> {
    std::env::var(k).map_err(|_| bad("M-Pesa is not set up on this server"))
}
pub fn enabled() -> bool { std::env::var("MPESA_CONSUMER_KEY").is_ok() }
fn base() -> String { std::env::var("MPESA_BASE").unwrap_or_else(|_| "https://sandbox.safaricom.co.ke".into()) }
fn net(e: reqwest::Error) -> Err_ {
    eprintln!("mpesa: {e}");
    Err_(StatusCode::BAD_GATEWAY, "Could not reach M-Pesa. Try again.".into())
}
fn client() -> Result<reqwest::Client, Err_> {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(net)
}

async fn call(app: &App, path: &str, mut body: Value) -> Result<Value, Err_> {
    let cached = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|t| t.1 > Instant::now());
    let token = match cached {
        Some(t) => t.0,
        None => {
            let v: Value = client()?.get(format!("{}/oauth/v1/generate?grant_type=client_credentials", base()))
                .basic_auth(env("MPESA_CONSUMER_KEY")?, Some(env("MPESA_CONSUMER_SECRET")?))
                .send().await.map_err(net)?.json().await.map_err(net)?;
            let t = v["access_token"].as_str().ok_or_else(|| bad("M-Pesa rejected the API keys"))?.to_string();
            *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((t.clone(), Instant::now() + Duration::from_secs(3000)));
            t
        }
    };
    let time: String = app.db().query_row("SELECT strftime('%Y%m%d%H%M%S','now','+3 hours')", [], |r| r.get(0))?;
    let code = env("MPESA_SHORTCODE")?;
    body["BusinessShortCode"] = json!(code);
    body["Password"] = json!(STANDARD.encode(format!("{code}{}{time}", env("MPESA_PASSKEY")?)));
    body["Timestamp"] = json!(time);
    client()?.post(format!("{}{path}", base())).bearer_auth(token).json(&body)
        .send().await.map_err(net)?.json().await.map_err(net)
}

#[derive(Deserialize)]
pub struct Start { customer: Option<i64>, cash: Option<i64>, phone: String, items: Vec<Line>, approval: Option<security::Approval> }
pub async fn start(State(app): State<App>, u: User, Json(s): Json<Start>) -> Res {
    let digits: String = s.phone.chars().filter(char::is_ascii_digit).collect();
    let phone = match digits.strip_prefix('0') { Some(rest) => format!("254{rest}"), None => digits };
    if phone.len() != 12 || !phone.starts_with("254") { return Err(bad("Enter a phone number like 07XXXXXXXX")); }
    pricing::approve_discounts(&app, &u, &s.items, s.approval).await?;
    // Price the cart and check shift and stock by recording the sale, then rolling it back.
    let amount = {
        let mut db = app.db();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        record(&tx, &u, open_shift(&tx, &u)?, "mpesa", &s.items)?.1
    };
    let cash = s.cash.unwrap_or(0);
    if cash < 0 || cash >= amount { return Err(bad("The cash part must be less than the total")); }
    let amount = amount - cash;
    if amount < 100 || amount % 100 != 0 { return Err(bad("M-Pesa needs a total in whole shillings")); }
    let till = std::env::var("MPESA_TILL").or_else(|_| env("MPESA_SHORTCODE"))?;
    let kind = std::env::var("MPESA_TYPE").unwrap_or_else(|_| "CustomerPayBillOnline".into());
    let v = call(&app, "/mpesa/stkpush/v1/processrequest", json!({
        "TransactionType": kind, "Amount": amount / 100, "PartyA": phone, "PartyB": till, "PhoneNumber": phone,
        "CallBackURL": env("MPESA_CALLBACK_URL")?, "AccountReference": "POS", "TransactionDesc": "Shop sale" })).await?;
    let id = match v["CheckoutRequestID"].as_str() {
        Some(id) if v["ResponseCode"] == "0" => id.to_string(),
        _ => { eprintln!("mpesa push: {v}"); return Err(bad("M-Pesa did not accept the request")); }
    };
    let items = serde_json::to_string(&s.items).map_err(|_| bad("Invalid cart"))?;
    app.db().execute("INSERT INTO mpesa(checkout_id,user_id,phone,amount,items,branch_id,cash,customer_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![id, u.id, phone, amount, items, u.branch, cash, s.customer])?;
    Ok(Json(json!({ "checkout_id": id })))
}

#[derive(Deserialize)]
pub struct Check { checkout_id: String }
pub async fn check(State(app): State<App>, u: User, Json(c): Json<Check>) -> Res {
    let find = |db: &Connection| db.query_row(
        "SELECT amount,items,failed,sale_id FROM mpesa WHERE checkout_id=?1 AND branch_id=?2 AND (?3='admin' OR user_id=?4)",
        params![c.checkout_id, u.branch, u.role, u.id],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<i64>>(3)?)))
        .optional()?.ok_or_else(|| bad("Payment request not found"));
    let (_, _, failed, sale) = find(&app.db())?;
    if let Some(reason) = failed { return Ok(Json(json!({ "status": "failed", "reason": reason }))); }
    if sale.is_none() {
        let v = call(&app, "/mpesa/stkpushquery/v1/query", json!({ "CheckoutRequestID": c.checkout_id })).await?;
        let code = v["ResultCode"].as_str().map(str::to_string).or_else(|| v["ResultCode"].as_i64().map(|n| n.to_string()));
        match code.as_deref() {
            Some("0") => {}
            None | Some("4999") => return Ok(Json(json!({ "status": "pending" }))),
            Some(_) => {
                let reason = v["ResultDesc"].as_str().unwrap_or("Payment failed").to_string();
                app.db().execute("UPDATE mpesa SET failed=?1 WHERE checkout_id=?2", params![reason, c.checkout_id])?;
                return Ok(Json(json!({ "status": "failed", "reason": reason })));
            }
        }
    }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (amount, items, _, sale) = find(&tx)?; // re-read so two checks cannot record two sales
    if let Some(id) = sale {
        let (total, vat): (i64, i64) = tx.query_row("SELECT total,vat FROM sales WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        return Ok(Json(json!({ "status": "paid", "id": id, "total": total, "vat": vat })));
    }
    let items: Vec<Line> = serde_json::from_str(&items).map_err(|_| bad("Invalid cart"))?;
    // Credit the cashier who asked for payment, even if someone else confirms it later.
    let (seller, shift, closed): (User, i64, bool) = tx.query_row(
        "SELECT m.user_id,m.branch_id,h.id,h.closed_at IS NOT NULL FROM mpesa m JOIN shifts h
         ON h.user_id=m.user_id AND h.opened_at<=m.at WHERE m.checkout_id=?1 ORDER BY h.id DESC LIMIT 1", [&c.checkout_id],
        |r| Ok((User { id: r.get(0)?, role: String::new(), branch: r.get(1)?, ip: String::new() }, r.get(2)?, r.get(3)?)))?;
    let (id, total, vat) = record(&tx, &seller, shift, "mpesa", &items)
        .map_err(|e| bad(&format!("Customer PAID but the sale was not saved: {}. Fix it, then check again.", e.1)))?;
    let cash: i64 = tx.query_row("SELECT cash FROM mpesa WHERE checkout_id=?1", [&c.checkout_id], |r| r.get(0))?;
    if total != amount + cash { return Err(bad("Customer PAID but prices have changed. Restore the price, then check again.")); }
    tx.execute("UPDATE sales SET cash_part=?1 WHERE id=?2", params![cash, id])?;
    let customer: Option<i64> = tx.query_row("SELECT customer_id FROM mpesa WHERE checkout_id=?1", [&c.checkout_id], |r| r.get(0))?;
    customers::attach(&tx, id, customer, false)?;
    // A closed shift already has its expected cash worked out, so add this sale's cash part.
    if closed { tx.execute("UPDATE shifts SET expected=expected+?1 WHERE id=?2", params![cash, shift])?; }
    tx.execute("UPDATE mpesa SET sale_id=?1 WHERE checkout_id=?2", params![id, c.checkout_id])?;
    tx.commit()?;
    Ok(Json(json!({ "status": "paid", "id": id, "total": total, "vat": vat })))
}

pub async fn callback() -> Json<Value> { Json(json!({ "ResultCode": 0, "ResultDesc": "Accepted" })) }

// Requests with no sale yet. Cashiers see their own; admins see the whole branch.
pub async fn unmatched(State(app): State<App>, u: User) -> Res {
    let db = app.db();
    let mut q = db.prepare("SELECT m.checkout_id,datetime(m.at,'+3 hours'),u.username,m.phone,m.amount FROM mpesa m
        JOIN users u ON u.id=m.user_id WHERE m.sale_id IS NULL AND m.failed IS NULL AND m.branch_id=?1
        AND (?2='admin' OR m.user_id=?3) ORDER BY m.at DESC LIMIT 100")?;
    let rows: Vec<Value> = q.query_map(params![u.branch, u.role, u.id], |r| Ok(json!({ "checkout_id": r.get::<_, String>(0)?,
        "at": r.get::<_, String>(1)?, "cashier": r.get::<_, String>(2)?, "phone": r.get::<_, String>(3)?,
        "amount": r.get::<_, i64>(4)? })))?.collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}
