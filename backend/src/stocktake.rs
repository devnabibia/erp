use super::*;

#[derive(Deserialize)]
pub struct Batch { product_id: i64, expiry: String, qty: i64 }
// Records the expiry date of goods already received. It does not change stock.
pub async fn add_batch(State(app): State<App>, u: User, Json(b): Json<Batch>) -> Res {
    u.admin()?;
    let n = app.db().execute("INSERT INTO batches(branch_id,product_id,expiry,qty) SELECT ?1,?2,?3,?4 WHERE date(?3)=?3",
        params![u.branch, b.product_id, b.expiry, b.qty])?;
    if n == 0 { return Err(bad("Enter a valid expiry date")); }
    Ok(Json(json!({ "ok": true })))
}

// Assumes the oldest goods sell first, so stock on hand belongs to the latest-expiring batches.
pub async fn expiring(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    let mut q = db.prepare("SELECT name,expiry,left_qty,expiry<date('now','+3 hours') FROM (
          SELECT p.name, b.expiry, MIN(b.qty, s.qty - COALESCE(SUM(b.qty) OVER (PARTITION BY b.product_id
            ORDER BY b.expiry DESC, b.id DESC ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING),0)) left_qty
          FROM batches b JOIN products p ON p.id=b.product_id
          JOIN stock s ON s.product_id=b.product_id AND s.branch_id=b.branch_id WHERE b.branch_id=?1)
        WHERE left_qty>0 AND expiry<=date('now','+3 hours','+30 days') ORDER BY expiry")?;
    let rows: Vec<Value> = q.query_map([u.branch], |r| Ok(json!({ "name": r.get::<_, String>(0)?, "expiry": r.get::<_, String>(1)?,
        "qty": r.get::<_, i64>(2)?, "expired": r.get::<_, bool>(3)? })))?.collect::<Result<_, _>>()?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
pub struct Counted { product_id: i64, qty: i64, expected: i64 }
#[derive(Deserialize)]
pub struct Count { items: Vec<Counted> }
// All or nothing. Rejected if stock moved since the count was entered, so sales are not overwritten.
pub async fn count(State(app): State<App>, u: User, Json(c): Json<Count>) -> Res {
    u.admin()?;
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut changed = 0;
    for i in &c.items {
        if i.qty < 0 { return Err(bad("Counts cannot be negative")); }
        let now: i64 = tx.query_row("SELECT COALESCE((SELECT qty FROM stock WHERE branch_id=?1 AND product_id=?2),0)",
            params![u.branch, i.product_id], |r| r.get(0))?;
        if now != i.expected { return Err(bad("Stock changed while counting. Remove and recount the affected items.")); }
        if i.qty == now { continue; }
        tx.execute("INSERT INTO stock VALUES(?1,?2,?3) ON CONFLICT DO UPDATE SET qty=?3", params![u.branch, i.product_id, i.qty])?;
        tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) VALUES(?1,?2,'Stock count',?3)", params![i.product_id, i.qty - now, u.branch])?;
        changed += 1;
    }
    security::audit(&tx, &u, None, "Stock count", format!("{} counted, {changed} corrected", c.items.len()))?;
    tx.commit()?;
    Ok(Json(json!({ "changed": changed })))
}
