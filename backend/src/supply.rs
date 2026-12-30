use super::*;

fn list(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Value>, Err_> {
    let mut q = db.prepare(sql)?;
    let out = q.query_map(args, |r| Ok(serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or(Value::Null)))?
        .collect::<Result<_, _>>()?;
    Ok(out)
}

pub async fn overview(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let orders = list(&db, "SELECT json_object('id',o.ref,'supplier',s.name,'product',p.name,'qty',o.qty,'unit_cost',o.unit_cost,
        'status',o.status) FROM orders o JOIN suppliers s ON s.id=o.supplier_id JOIN products p ON p.id=o.product_id
        WHERE o.branch_id=?1 ORDER BY o.ref DESC, o.id LIMIT 300", [u.branch])?;
    let balances = list(&db, "SELECT json_object('id',s.id,'name',s.name,'owed',
        (SELECT COALESCE(SUM(x.qty*x.unit_cost/p.per),0) FROM purchases x JOIN products p ON p.id=x.product_id WHERE x.supplier_id=s.id)
        -(SELECT COALESCE(SUM(amount),0) FROM supplier_payments WHERE supplier_id=s.id)) FROM suppliers s WHERE s.removed=0 ORDER BY s.name", [])?;
    Ok(Json(json!({ "orders": orders, "balances": balances })))
}

#[derive(Deserialize)]
pub struct OrderLine { product_id: i64, qty: i64, unit_cost: i64 }
#[derive(Deserialize)]
pub struct Order { supplier_id: i64, lines: Vec<OrderLine> }
pub async fn order(State(app): State<App>, u: User, Json(o): Json<Order>) -> Res {
    u.admin()?;
    if o.lines.is_empty() { return Err(bad("Add at least one product")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let number: i64 = tx.query_row("SELECT COALESCE(MAX(ref),0)+1 FROM orders", [], |r| r.get(0))?;
    for l in &o.lines {
        tx.execute("INSERT INTO orders(supplier_id,product_id,branch_id,qty,unit_cost,ref) VALUES(?1,?2,?3,?4,?5,?6)",
            params![o.supplier_id, l.product_id, u.branch, l.qty, l.unit_cost, number])?;
    }
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Close { id: i64, received: bool }
// Receiving adds the stock and the amount owed, once. Otherwise the order is cancelled.
pub async fn close(State(app): State<App>, u: User, Json(c): Json<Close>) -> Res {
    u.admin()?;
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if c.received {
        tx.execute("INSERT INTO purchases(supplier_id,product_id,qty,unit_cost,branch_id) SELECT supplier_id,product_id,qty,unit_cost,branch_id
            FROM orders WHERE ref=?1 AND branch_id=?2 AND status='open'", params![c.id, u.branch])?;
        tx.execute("INSERT INTO stock SELECT branch_id,product_id,qty FROM orders WHERE ref=?1 AND branch_id=?2 AND status='open'
            ON CONFLICT DO UPDATE SET qty=qty+excluded.qty", params![c.id, u.branch])?;
    }
    let n = tx.execute("UPDATE orders SET status=?1 WHERE ref=?2 AND branch_id=?3 AND status='open'",
        params![if c.received { "received" } else { "cancelled" }, c.id, u.branch])?;
    if n == 0 { return Err(bad("This order is already closed")); }
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Pay { supplier_id: i64, amount: i64, method: String }
pub async fn pay(State(app): State<App>, u: User, Json(p): Json<Pay>) -> Res {
    u.admin()?;
    let db = app.db();
    let shift: Option<i64> = if p.method == "till" {
        Some(db.query_row("SELECT id FROM shifts WHERE user_id=?1 AND closed_at IS NULL", [u.id], |r| r.get(0))
            .optional()?.ok_or_else(|| bad("Open a shift to pay from the till"))?)
    } else { None };
    db.execute("INSERT INTO supplier_payments(supplier_id,amount,method,shift_id,user_id) VALUES(?1,?2,?3,?4,?5)",
        params![p.supplier_id, p.amount, p.method, shift, u.id])?;
    security::audit(&db, &u, None, "Supplier payment", format!("supplier #{}: {:.2} by {}", p.supplier_id, p.amount as f64 / 100.0, p.method))?;
    Ok(Json(json!({ "ok": true })))
}
