use super::*;
use axum::extract::Query;
use std::collections::HashMap;

// "12.50" -> 1250
fn hundredths(s: &str) -> Option<i64> {
    let v: f64 = if s.is_empty() { 0.0 } else { s.parse().ok()? };
    (v.is_finite() && (0.0..1e10).contains(&v)).then(|| (v * 100.0).round() as i64)
}

#[derive(Deserialize)]
pub struct Import { csv: String }
// All rows are saved or none. Opening stock is applied only to products that are new.
pub async fn import(State(app): State<App>, u: User, Json(i): Json<Import>) -> Res {
    u.admin()?;
    let mut reader = csv::ReaderBuilder::new().trim(csv::Trim::All).from_reader(i.csv.trim_start_matches('\u{feff}').as_bytes());
    let head = reader.headers().map_err(|_| bad("Could not read the file"))?.clone();
    let col = |name: &str| head.iter().position(|h| h.eq_ignore_ascii_case(name));
    let (Some(barcode), Some(name), Some(price)) = (col("barcode"), col("name"), col("price"))
        else { return Err(bad("The first row needs barcode, name and price columns")) };
    let optional = [col("vat"), col("reorder"), col("category"), col("cost"), col("stock")];
    let mut db = app.db();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut count = 0;
    for (n, row) in reader.records().enumerate() {
        let fail = || bad(&format!("Row {}: check the barcode, name and numbers. Nothing was imported.", n + 2));
        let row = row.map_err(|_| fail())?;
        let get = |i: Option<usize>| i.and_then(|i| row.get(i)).unwrap_or("");
        let [vat, reorder, category, cost, stock] = optional.map(get);
        let (code, title) = (get(Some(barcode)), get(Some(name)));
        let price = hundredths(get(Some(price))).filter(|_| !get(Some(price)).is_empty()).ok_or_else(fail)?;
        // None means the column is missing or the cell is blank: an existing product keeps its value.
        let whole = |s: &str| if s.is_empty() { Some(None) } else { s.parse::<i64>().ok().filter(|v| *v >= 0).map(Some) };
        let money = |s: &str| if s.is_empty() { Some(None) } else { hundredths(s).map(Some) };
        let (reorder, stock) = (whole(reorder).ok_or_else(fail)?, whole(stock).ok_or_else(fail)?.unwrap_or(0));
        let (vat, cost) = (money(vat).ok_or_else(fail)?, money(cost).ok_or_else(fail)?);
        let category = (!category.is_empty()).then_some(category);
        if code.is_empty() || title.is_empty() { return Err(fail()); }
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM products WHERE barcode=?1)", [code], |r| r.get(0))?;
        tx.execute("INSERT INTO products(barcode,name,price,vat_bps,reorder_at,category,cost) VALUES(?1,?2,?3,COALESCE(?4,0),COALESCE(?5,5),COALESCE(?6,''),COALESCE(?7,0))
            ON CONFLICT(barcode) DO UPDATE SET name=?2,price=?3,vat_bps=COALESCE(?4,vat_bps),
                reorder_at=COALESCE(?5,reorder_at),category=COALESCE(?6,category),cost=COALESCE(?7,cost),removed=0",
            params![code, title, price, vat, reorder, category, cost])?;
        if !exists && stock > 0 {
            let id = tx.last_insert_rowid();
            tx.execute("INSERT INTO stock VALUES(?1,?2,?3)", params![u.branch, id, stock])?;
            tx.execute("INSERT INTO moves(product_id,qty,reason,branch_id) VALUES(?1,?2,'Opening stock',?3)", params![id, stock, u.branch])?;
        }
        count += 1;
    }
    security::audit(&tx, &u, None, "Product import", format!("{count} products"))?;
    tx.commit()?;
    Ok(Json(json!({ "count": count })))
}

fn list(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Value>, Err_> {
    let mut q = db.prepare(sql)?;
    let out = q.query_map(args, |r| Ok(serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or(Value::Null)))?
        .collect::<Result<_, _>>()?;
    Ok(out)
}

// Cost is the average purchase price, or the imported cost if never purchased.
pub async fn profit(State(app): State<App>, u: User, Query(q): Query<HashMap<String, String>>) -> Res {
    u.admin()?;
    let (from, to) = (q.get("from").ok_or_else(|| bad("Choose dates"))?, q.get("to").ok_or_else(|| bad("Choose dates"))?);
    let db = app.db();
    let sales = list(&db, "WITH x AS (
          SELECT date(s.at,'+3 hours') d, i.product_id p, i.qty q, i.amount FROM sale_items i JOIN sales s ON s.id=i.sale_id
            WHERE s.branch_id=?1 AND s.id NOT IN (SELECT sale_id FROM voids)
          UNION ALL SELECT date(r.at,'+3 hours'), r.product_id, -r.qty, -r.refund FROM returns r JOIN sales s ON s.id=r.sale_id WHERE s.branch_id=?1),
        c AS (SELECT p.id, COALESCE((SELECT SUM(qty*unit_cost)/SUM(qty) FROM purchases WHERE product_id=p.id), p.cost) cost FROM products p)
        SELECT json_object('day',x.d,'id',p.id,'name',p.name,'category',p.category,'qty',SUM(x.q)*1.0/p.per,
          'revenue',CAST(ROUND(SUM(x.amount*10000.0/(10000+p.vat_bps))) AS INTEGER),'cost',SUM(x.q)*c.cost/p.per,'missing',c.cost=0)
        FROM x JOIN products p ON p.id=x.p JOIN c ON c.id=p.id WHERE x.d BETWEEN ?2 AND ?3 GROUP BY x.d,p.id ORDER BY x.d", params![u.branch, from, to])?;
    let expenses = list(&db, "SELECT json_object('day',date(at,'+3 hours'),'category',category,'note',note,'amount',amount)
        FROM expenses WHERE branch_id=?1 AND cancelled=0 AND date(at,'+3 hours') BETWEEN ?2 AND ?3 ORDER BY at", params![u.branch, from, to])?;
    Ok(Json(json!({ "sales": sales, "expenses": expenses })))
}
