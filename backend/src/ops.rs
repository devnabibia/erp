use super::*;

fn rows(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Res {
    let mut q = db.prepare(sql)?;
    let out: Vec<Value> = q.query_map(args, |r| {
        let s: String = r.get(0)?;
        Ok(serde_json::from_str(&s).unwrap_or(Value::Null))
    })?.collect::<Result<_, _>>()?;
    Ok(Json(json!(out)))
}

pub async fn branches(State(app): State<App>, u: User) -> Res {
    rows(&app.db(), "SELECT json_object('id',id,'name',name,'current',id=?1) FROM branches ORDER BY name", [u.branch])
}
#[derive(Deserialize)]
pub struct NewBranch { name: String }
pub async fn add_branch(State(app): State<App>, u: User, Json(b): Json<NewBranch>) -> Res {
    u.admin()?;
    if b.name.trim().is_empty() { return Err(bad("Branch name is required")); }
    app.db().execute("INSERT INTO branches(name) VALUES(?1)", [b.name.trim()])?;
    Ok(Json(json!({ "ok": true })))
}
#[derive(Deserialize)]
pub struct Switch { branch_id: i64 }
pub async fn switch(State(app): State<App>, u: User, Json(s): Json<Switch>) -> Res {
    u.admin()?;
    let n = app.db().execute("UPDATE users SET branch_id=?1 WHERE id=?2 AND EXISTS(SELECT 1 FROM branches WHERE id=?1)
        AND NOT EXISTS(SELECT 1 FROM shifts WHERE user_id=?2 AND closed_at IS NULL)", params![s.branch_id, u.id])?;
    if n == 0 { return Err(bad("Close your shift before switching branch")); }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Transfer { to: i64, product_id: i64, qty: i64 }
pub async fn transfer(State(app): State<App>, u: User, Json(t): Json<Transfer>) -> Res {
    u.admin()?;
    if t.qty <= 0 || t.to == u.branch { return Err(bad("Pick another branch and a positive quantity")); }
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let n = tx.execute("UPDATE stock SET qty=qty-?1 WHERE branch_id=?2 AND product_id=?3 AND qty>=?1",
        params![t.qty, u.branch, t.product_id])?;
    if n == 0 { return Err(bad("Not enough stock to transfer")); }
    tx.execute("INSERT INTO stock VALUES(?1,?2,?3) ON CONFLICT DO UPDATE SET qty=qty+?3", params![t.to, t.product_id, t.qty])?;
    for (branch, qty, other, word) in [(u.branch, -t.qty, t.to, "to"), (t.to, t.qty, u.branch, "from")] {
        tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) SELECT ?1,?2,'Transfer '||?3||' '||name,?4
            FROM branches WHERE id=?5", params![t.product_id, qty, word, branch, other])?;
    }
    tx.commit()?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn shifts(State(app): State<App>, u: User) -> Res {
    rows(&app.db(), "SELECT json_object('id',s.id,'cashier',u.username,'opened',datetime(s.opened_at,'+3 hours'),
        'closed',datetime(s.closed_at,'+3 hours'),'float',s.float,'expected',s.expected,'counted',s.counted)
        FROM shifts s JOIN users u ON u.id=s.user_id WHERE s.branch_id=?1 AND (?2='admin' OR s.user_id=?3)
        ORDER BY s.id DESC LIMIT 50", params![u.branch, u.role, u.id])
}
#[derive(Deserialize)]
pub struct Cash { amount: i64 }
pub async fn open_shift(State(app): State<App>, u: User, Json(c): Json<Cash>) -> Res {
    if c.amount < 0 { return Err(bad("Cash cannot be negative")); }
    app.db().execute("INSERT INTO shifts(user_id,branch_id,float) VALUES(?1,?2,?3)", params![u.id, u.branch, c.amount])
        .map_err(|_| bad("You already have an open shift"))?;
    Ok(Json(json!({ "ok": true })))
}
pub async fn close_shift(State(app): State<App>, u: User, Json(c): Json<Cash>) -> Res {
    if c.amount < 0 { return Err(bad("Cash cannot be negative")); }
    let n = app.db().execute("UPDATE shifts SET closed_at=datetime('now'), counted=?1, expected=float+
        (SELECT COALESCE(SUM(CASE WHEN method='cash' THEN total ELSE cash_part END),0) FROM sales WHERE shift_id=shifts.id AND credit=0 AND id NOT IN (SELECT sale_id FROM voids))
        -(SELECT COALESCE(SUM(r.refund),0) FROM returns r JOIN sales s ON s.id=r.sale_id WHERE r.shift_id=shifts.id AND (s.method='cash' OR s.cash_part>0) AND s.credit=0)
        +(SELECT COALESCE(SUM(amount),0) FROM repayments WHERE shift_id=shifts.id AND method='cash')
        -(SELECT COALESCE(SUM(amount),0) FROM supplier_payments WHERE shift_id=shifts.id)
        -(SELECT COALESCE(SUM(amount),0) FROM expenses WHERE shift_id=shifts.id AND cancelled=0)
        WHERE user_id=?2 AND closed_at IS NULL", params![c.amount, u.id])?;
    if n == 0 { return Err(bad("You have no open shift")); }
    Ok(Json(json!({ "ok": true })))
}

pub async fn transactions(State(app): State<App>, u: User) -> Res {
    rows(&app.db(), "SELECT json_object('id',s.id,'at',datetime(s.at,'+3 hours'),'cashier',u.username,'method',CASE WHEN s.credit>0 THEN 'credit' WHEN s.cash_part>0 THEN 'cash + '||s.method ELSE s.method END,
        'total',s.total,'voided',v.sale_id IS NOT NULL) FROM sales s JOIN users u ON u.id=s.user_id
        LEFT JOIN voids v ON v.sale_id=s.id WHERE s.branch_id=?1 AND (?2='admin' OR s.user_id=?3)
        ORDER BY s.id DESC LIMIT 100", params![u.branch, u.role, u.id])
}

#[derive(Deserialize)]
pub struct Return { sale_id: i64, barcode: String, qty: i64, approval: Option<security::Approval> }
// Refunds come out of the returning admin's open shift, by the sale's original payment method.
pub async fn return_item(State(app): State<App>, u: User, Json(r): Json<Return>) -> Res {
    let approver = security::approve(&app, &u, r.approval).await?;
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let shift: i64 = tx.query_row("SELECT id FROM shifts WHERE user_id=?1 AND closed_at IS NULL", [u.id], |x| x.get(0))
        .optional()?.ok_or_else(|| bad("Open a shift first"))?;
    let (product, paid, bps, sold): (i64, i64, i64, i64) = tx.query_row(
        "SELECT p.id,SUM(i.amount),p.vat_bps,SUM(i.qty) FROM sale_items i JOIN products p ON p.id=i.product_id
         JOIN sales s ON s.id=i.sale_id WHERE s.id=?1 AND p.barcode=?2 AND s.branch_id=?3
         AND s.id NOT IN (SELECT sale_id FROM voids) GROUP BY p.id",
        params![r.sale_id, r.barcode.trim(), u.branch], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)))
        .optional()?.ok_or_else(|| bad("That item is not on a valid sale in this branch"))?;
    let returned: i64 = tx.query_row("SELECT COALESCE(SUM(qty),0) FROM returns WHERE sale_id=?1 AND product_id=?2",
        params![r.sale_id, product], |x| x.get(0))?;
    if r.qty <= 0 || r.qty > sold - returned { return Err(bad("Quantity is more than can be returned")); }
    // Cumulative rounding, so returning everything refunds exactly what was paid.
    let part = |q: i64| (paid * q + sold / 2) / sold;
    let refund = part(returned + r.qty) - part(returned);
    let vat = (refund * bps + (10_000 + bps) / 2) / (10_000 + bps);
    tx.execute("INSERT INTO returns(sale_id,product_id,qty,refund,vat,user_id,shift_id) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![r.sale_id, product, r.qty, refund, vat, u.id, shift])?;
    tx.execute("INSERT INTO stock VALUES(?1,?2,?3) ON CONFLICT DO UPDATE SET qty=qty+?3", params![u.branch, product, r.qty])?;
    tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) VALUES(?1,?2,'Return on sale #'||?3,?4)",
        params![product, r.qty, r.sale_id, u.branch])?;
    security::audit(&tx, &u, approver, "Return", format!("sale #{}: {} of {}", r.sale_id, r.qty, r.barcode.trim()))?;
    tx.commit()?;
    Ok(Json(json!({ "refund": refund })))
}

// Figures for the current branch, net of voids and returns, in East Africa Time.
pub async fn dashboard(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    let db = app.db();
    const NET: &str = "WITH net AS (
        SELECT date(at,'+3 hours') d, total amount, 1 n FROM sales WHERE branch_id=?1 AND id NOT IN (SELECT sale_id FROM voids)
        UNION ALL SELECT date(r.at,'+3 hours'), -r.refund, 0 FROM returns r JOIN sales s ON s.id=r.sale_id WHERE s.branch_id=?1),
        days(d,i) AS (SELECT date('now','+3 hours'),0 UNION ALL SELECT date(d,'-1 day'),i+1 FROM days WHERE i<6) ";
    let week = rows(&db, &format!("{NET} SELECT json_object('day',days.d,'total',COALESCE(SUM(amount),0),'count',COALESCE(SUM(n),0))
        FROM days LEFT JOIN net ON net.d=days.d GROUP BY days.d ORDER BY days.d"), [u.branch])?.0;
    let top = rows(&db, "SELECT json_object('name',p.name,'qty',SUM(x.qty)*1.0/p.per) FROM (
        SELECT i.product_id, i.qty FROM sale_items i JOIN sales s ON s.id=i.sale_id
          WHERE s.branch_id=?1 AND s.at>=datetime('now','-7 days') AND s.id NOT IN (SELECT sale_id FROM voids)
        UNION ALL SELECT r.product_id, -r.qty FROM returns r JOIN sales s ON s.id=r.sale_id
          WHERE s.branch_id=?1 AND s.at>=datetime('now','-7 days')
        ) x JOIN products p ON p.id=x.product_id GROUP BY p.id HAVING SUM(x.qty)>0 ORDER BY SUM(x.qty) DESC LIMIT 5", [u.branch])?.0;
    Ok(Json(json!({ "week": week, "top": top })))
}

#[derive(Deserialize)]
pub struct Expense { category: String, note: String, amount: i64, method: String }
pub async fn add_expense(State(app): State<App>, u: User, Json(e): Json<Expense>) -> Res {
    u.admin()?;
    if e.amount <= 0 || e.category.trim().is_empty() { return Err(bad("Enter a category and an amount")); }
    let db = app.db();
    let shift: Option<i64> = if e.method == "till" {
        Some(db.query_row("SELECT id FROM shifts WHERE user_id=?1 AND closed_at IS NULL", [u.id], |r| r.get(0))
            .optional()?.ok_or_else(|| bad("Open a shift to pay from the till"))?)
    } else { None };
    db.execute("INSERT INTO expenses(branch_id,user_id,category,note,amount,method,shift_id) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![u.branch, u.id, e.category.trim(), e.note.trim(), e.amount, e.method, shift])?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn expenses(State(app): State<App>, u: User) -> Res {
    u.admin()?;
    rows(&app.db(), "SELECT json_object('id',e.id,'at',datetime(e.at,'+3 hours'),'by',u.username,'category',e.category,
        'note',e.note,'amount',e.amount,'method',e.method,'cancelled',e.cancelled,
        'today',date(e.at,'+3 hours')=date('now','+3 hours'))
        FROM expenses e JOIN users u ON u.id=e.user_id WHERE e.branch_id=?1 ORDER BY e.id DESC LIMIT 200", [u.branch])
}

#[derive(Deserialize)]
pub struct Cancel { id: i64 }
// Kept on record. Till expenses cannot change once their shift is closed.
pub async fn cancel_expense(State(app): State<App>, u: User, Json(c): Json<Cancel>) -> Res {
    u.admin()?;
    let n = app.db().execute("UPDATE expenses SET cancelled=1 WHERE id=?1 AND branch_id=?2 AND cancelled=0
        AND (shift_id IS NULL OR shift_id IN (SELECT id FROM shifts WHERE closed_at IS NULL))", params![c.id, u.branch])?;
    if n == 0 { return Err(bad("This expense can no longer be cancelled")); }
    security::audit(&app.db(), &u, None, "Expense cancelled", format!("expense #{}", c.id))?;
    Ok(Json(json!({ "ok": true })))
}
