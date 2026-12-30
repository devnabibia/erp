use super::*;

#[derive(Deserialize)]
pub struct Edit {
    kind: String, id: i64, name: String,
    #[serde(default)] code: String, // barcode or phone
    #[serde(default)] price: i64, #[serde(default)] vat_bps: i64, #[serde(default)] reorder_at: i64,
    #[serde(default)] category: String, #[serde(default)] limit: i64,
}
pub async fn edit(State(app): State<App>, u: User, Json(e): Json<Edit>) -> Res {
    u.admin()?;
    let (name, code) = (e.name.trim(), e.code.trim());
    if name.is_empty() || e.price < 0 || e.vat_bps < 0 || e.reorder_at < 0 || e.limit < 0 { return Err(bad("Check the name and numbers")); }
    if code.is_empty() && e.kind != "supplier" { return Err(bad("Barcode or phone is required")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut detail = format!("{} #{}: {name}", e.kind, e.id);
    let n = match e.kind.as_str() {
        "product" => {
            let old: i64 = tx.query_row("SELECT price FROM products WHERE id=?1", [e.id], |r| r.get(0))?;
            if old != e.price { detail += &format!(", price {:.2} to {:.2}", old as f64 / 100.0, e.price as f64 / 100.0); }
            tx.execute("UPDATE products SET name=?1,barcode=?2,price=?3,vat_bps=?4,reorder_at=?5,category=?6 WHERE id=?7 AND removed=0",
                params![name, code, e.price, e.vat_bps, e.reorder_at, e.category.trim(), e.id])?
        }
        "customer" => {
            detail += &format!(", limit {:.2}", e.limit as f64 / 100.0);
            tx.execute("UPDATE customers SET name=?1,phone=?2,credit_limit=?3 WHERE id=?4 AND removed=0", params![name, code, e.limit, e.id])?
        }
        "supplier" => tx.execute("UPDATE suppliers SET name=?1,phone=?2 WHERE id=?3 AND removed=0", params![name, code, e.id])?,
        _ => 0,
    };
    if n == 0 { return Err(bad("Record not found")); }
    security::audit(&tx, &u, None, "Record edited", detail)?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Remove { kind: String, id: i64 }
// Hidden, not deleted, and only when nothing is still outstanding.
pub async fn remove(State(app): State<App>, u: User, Json(r): Json<Remove>) -> Res {
    u.admin()?;
    let (table, blocked, why) = match r.kind.as_str() {
        "product" => ("products", "SELECT EXISTS(SELECT 1 FROM stock WHERE product_id=?1 AND qty>0)
            OR EXISTS(SELECT 1 FROM orders WHERE product_id=?1 AND status='open')", "It still has stock or an open order"),
        "customer" => ("customers", "SELECT COALESCE((SELECT SUM(s.credit-CASE WHEN s.credit>0 THEN
            COALESCE((SELECT SUM(refund) FROM returns WHERE sale_id=s.id),0) ELSE 0 END) FROM sales s
            WHERE s.customer_id=?1 AND s.id NOT IN (SELECT sale_id FROM voids)),0)
            <> COALESCE((SELECT SUM(amount) FROM repayments WHERE customer_id=?1),0)", "This customer still has a balance"),
        "supplier" => ("suppliers", "SELECT EXISTS(SELECT 1 FROM orders WHERE supplier_id=?1 AND status='open')
            OR COALESCE((SELECT SUM(x.qty*x.unit_cost/p.per) FROM purchases x JOIN products p ON p.id=x.product_id WHERE x.supplier_id=?1),0)
            <> COALESCE((SELECT SUM(amount) FROM supplier_payments WHERE supplier_id=?1),0)", "This supplier has an open order or balance"),
        _ => return Err(bad("Unknown record")),
    };
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.query_row(blocked, [r.id], |x| x.get::<_, bool>(0))? { return Err(bad(why)); }
    if tx.execute(&format!("UPDATE {table} SET removed=1 WHERE id=?1 AND removed=0"), [r.id])? == 0 { return Err(bad("Record not found")); }
    security::audit(&tx, &u, None, "Record removed", format!("{} #{}", r.kind, r.id))?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}
