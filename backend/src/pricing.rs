use super::*;

// Same rule as lineAmount() in the frontend.
pub fn line(price: i64, qty: i64, per: i64, buy: i64, free: i64, pct: i64) -> i64 {
    let gross = (price * qty + per / 2) / per;
    let promo = if per == 1 && buy > 0 && free > 0 { qty / (buy + free) * free * price } else { 0 };
    let net = gross - promo;
    net - (net * pct + 50) / 100
}

// Discounts above MAX_DISCOUNT percent (default 5) need a manager.
pub async fn approve_discounts(app: &App, u: &User, items: &[Line], a: Option<security::Approval>) -> Result<(), Err_> {
    let limit: i64 = std::env::var("MAX_DISCOUNT").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let most = items.iter().filter_map(|l| l.discount).max().unwrap_or(0);
    let approver = if most > limit { security::approve(app, u, a).await? } else { None };
    if most > 0 { security::audit(&app.db(), u, approver, "Discount requested", format!("up to {most}%"))?; }
    Ok(())
}

#[derive(Deserialize)]
pub struct Options { product_id: i64, per: i64, promo_buy: i64, promo_free: i64 }
pub async fn options(State(app): State<App>, u: User, Json(o): Json<Options>) -> Res {
    u.admin()?;
    if !(o.per == 1 || o.per == 1000) || o.promo_buy < 0 || o.promo_free < 0 { return Err(bad("Invalid selling options")); }
    let db = app.db();
    // Changing the unit would rewrite what existing stock and sales mean.
    let n = db.execute("UPDATE products SET per=?1,promo_buy=?2,promo_free=?3 WHERE id=?4 AND (per=?1 OR
        NOT EXISTS(SELECT 1 FROM moves WHERE product_id=?4) AND NOT EXISTS(SELECT 1 FROM stock WHERE product_id=?4 AND qty>0))",
        params![o.per, o.promo_buy, o.promo_free, o.product_id])?;
    if n == 0 { return Err(bad("Set the unit before the product has stock. Create a new product for weighed sales.")); }
    security::audit(&db, &u, None, "Selling options", format!("product #{}: per {}, buy {} get {}", o.product_id, o.per, o.promo_buy, o.promo_free))?;
    Ok(Json(json!({ "ok": true })))
}
