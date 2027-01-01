use super::*;

// One point per 100 shillings of net spend. Balance is credit sales less returns and repayments.
const SUMMARY: &str = "WITH spend AS (
    SELECT s.customer_id c, s.total - COALESCE((SELECT SUM(refund) FROM returns WHERE sale_id=s.id),0) net, s.credit>0 owed
    FROM sales s WHERE s.customer_id IS NOT NULL AND s.id NOT IN (SELECT sale_id FROM voids))
  SELECT c.id, c.name, c.phone, c.credit_limit,
    COALESCE((SELECT SUM(net) FROM spend WHERE c=c.id AND owed),0) - COALESCE((SELECT SUM(amount) FROM repayments WHERE customer_id=c.id),0),
    COALESCE((SELECT SUM(net) FROM spend WHERE spend.c=c.id),0)/10000 - COALESCE((SELECT SUM(points) FROM redemptions WHERE customer_id=c.id),0)
  FROM customers c";

fn find(db: &Connection, filter: &str, args: impl rusqlite::Params) -> Result<Vec<Value>, Err_> {
    let mut q = db.prepare(&format!("{SUMMARY} {filter}"))?;
    let out = q.query_map(args, |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "phone": r.get::<_, String>(2)?,
        "limit": r.get::<_, i64>(3)?, "owed": r.get::<_, i64>(4)?, "points": r.get::<_, i64>(5)? })))?.collect::<Result<_, _>>()?;
    Ok(out)
}

// Attaches the customer to a sale just recorded and enforces the credit limit. Call inside the sale's transaction.
pub fn attach(db: &Connection, sale: i64, customer: Option<i64>, credit: bool) -> Result<(), Err_> {
    let Some(id) = customer else {
        return if credit { Err(bad("Choose a customer for a credit sale")) } else { Ok(()) };
    };
    db.execute("UPDATE sales SET customer_id=?1, credit=CASE WHEN ?2 THEN total ELSE 0 END WHERE id=?3", params![id, credit, sale])?;
    if credit {
        let c = find(db, "WHERE c.id=?1", [id])?.pop().ok_or_else(|| bad("Customer not found"))?;
        if c["owed"].as_i64() > c["limit"].as_i64() { return Err(bad("This sale is over the customer's credit limit")); }
    }
    Ok(())
}

pub async fn list(State(app): State<App>, _u: User) -> Res {
    Ok(Json(json!(find(&app.db(), "WHERE c.removed=0 ORDER BY c.name", [])?)))
}

#[derive(Deserialize)]
pub struct Customer { name: String, phone: String, limit: Option<i64> }
// Anyone can register a customer; only an admin can give or change a credit limit.
pub async fn save(State(app): State<App>, u: User, Json(c): Json<Customer>) -> Res {
    if c.name.trim().is_empty() || c.phone.trim().is_empty() || c.limit.is_some_and(|l| l < 0) { return Err(bad("Enter a name and phone number")); }
    let db = app.db();
    if u.role == "admin" {
        db.execute("INSERT INTO customers(name,phone,credit_limit) VALUES(?1,?2,COALESCE(?3,0)) ON CONFLICT(phone) DO UPDATE SET name=?1,credit_limit=COALESCE(?3,credit_limit),removed=0",
            params![c.name.trim(), c.phone.trim(), c.limit])?;
        let limit = c.limit.map_or("unchanged".into(), |l| format!("{:.2}", l as f64 / 100.0));
        security::audit(&db, &u, None, "Customer saved", format!("{}: limit {limit}", c.phone.trim()))?;
    } else {
        db.execute("INSERT INTO customers(name,phone) VALUES(?1,?2)", params![c.name.trim(), c.phone.trim()])?;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Repay { customer_id: i64, amount: i64, method: String }
pub async fn repay(State(app): State<App>, u: User, Json(p): Json<Repay>) -> Res {
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let shift: i64 = tx.query_row("SELECT id FROM shifts WHERE user_id=?1 AND closed_at IS NULL", [u.id], |r| r.get(0))
        .optional()?.ok_or_else(|| bad("Open a shift first"))?;
    let c = find(&tx, "WHERE c.id=?1", [p.customer_id])?.pop().ok_or_else(|| bad("Customer not found"))?;
    if p.amount <= 0 || Some(p.amount) > c["owed"].as_i64() { return Err(bad("Amount must not exceed what is owed")); }
    tx.execute("INSERT INTO repayments(customer_id,amount,method,shift_id,user_id) VALUES(?1,?2,?3,?4,?5)",
        params![p.customer_id, p.amount, p.method, shift, u.id])?;
    security::audit(&tx, &u, None, "Debt repayment", format!("customer #{}: {:.2} by {}", p.customer_id, p.amount as f64 / 100.0, p.method))?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Redeem { customer_id: i64, points: i64 }
pub async fn redeem(State(app): State<App>, u: User, Json(r): Json<Redeem>) -> Res {
    u.admin()?;
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let c = find(&tx, "WHERE c.id=?1", [r.customer_id])?.pop().ok_or_else(|| bad("Customer not found"))?;
    if r.points <= 0 || Some(r.points) > c["points"].as_i64() { return Err(bad("Not enough points")); }
    tx.execute("INSERT INTO redemptions(customer_id,points,user_id) VALUES(?1,?2,?3)", params![r.customer_id, r.points, u.id])?;
    security::audit(&tx, &u, None, "Points redeemed", format!("customer #{}: {}", r.customer_id, r.points))?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}
