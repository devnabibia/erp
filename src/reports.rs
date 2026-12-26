use crate::{
    db::Db,
    error::{AppError, Result},
};
use axum::{
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct SummaryQ {
    branch_id: Option<i64>,
}

/// Dashboard summary in one SQL statement: one database round trip instead of seven.
/// Branches and the initial branch's low-stock rows are included so the dashboard
/// can render without follow-up requests.
pub async fn summary(
    State(db): State<Db>,
    Extension(me): Extension<crate::auth::AuthUser>,
    Query(q): Query<SummaryQ>,
) -> Result<Json<Value>> {
    let summary: Value = sqlx::query_scalar(
        r#"
        WITH today AS (
            SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day
        ),
        stock_totals AS MATERIALIZED (
            SELECT p.id, p.cost_cents, p.reorder_level,
                   COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
            FROM products p
            LEFT JOIN stock_balances m ON m.product_id=p.id AND m.business_id=$2
            WHERE p.active AND p.business_id=$2
            GROUP BY p.id
        ),
        sales_totals AS MATERIALIZED (
            SELECT COUNT(*)::BIGINT AS sales_total,
                   COALESCE(SUM(s.total_cents),0)::BIGINT AS revenue_total_cents,
                   COUNT(*) FILTER (WHERE LEFT(s.created_at,10)=today.day)::BIGINT AS sales_today,
                   COALESCE(SUM(s.total_cents) FILTER (WHERE LEFT(s.created_at,10)=today.day),0)::BIGINT AS revenue_today_cents
            FROM sales s CROSS JOIN today WHERE s.business_id=$2
        ),
        refund_totals AS MATERIALIZED (
            SELECT COALESCE(SUM(r.refund_cents) FILTER (WHERE LEFT(r.created_at,10)=today.day),0)::BIGINT AS refunds_today_cents,
                   COALESCE(SUM(r.refund_cents),0)::BIGINT AS refunds_total_cents
            FROM sale_returns r CROSS JOIN today WHERE r.business_id=$2
        ),
        selected_branch AS MATERIALIZED (
            SELECT id FROM branches
            WHERE active AND business_id=$2 AND ($1::BIGINT IS NULL OR id=$1)
            ORDER BY id LIMIT 1
        )
        SELECT jsonb_build_object(
            'sales_today', sales_totals.sales_today,
            'revenue_today_cents', sales_totals.revenue_today_cents,
            'sales_total', sales_totals.sales_total,
            'revenue_total_cents', sales_totals.revenue_total_cents,
            'net_revenue_today_cents', sales_totals.revenue_today_cents - refund_totals.refunds_today_cents,
            'net_revenue_total_cents', sales_totals.revenue_total_cents - refund_totals.refunds_total_cents,
            'refunds_today_cents', refund_totals.refunds_today_cents,
            'refunds_total_cents', refund_totals.refunds_total_cents,
            'inventory_value_cents', (
                SELECT COALESCE(SUM(on_hand * cost_cents),0)::BIGINT FROM stock_totals
            ),
            'low_stock_items', (
                SELECT COALESCE(SUM((on_hand <= reorder_level)::int),0)::BIGINT FROM stock_totals
            ),
            'open_purchase_orders', (SELECT COUNT(*) FROM purchase_orders WHERE business_id=$2 AND status IN ('open','partially_received')),
            'top_products', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'name', name, 'units', units, 'revenue_cents', revenue_cents
                ) ORDER BY units DESC)
                FROM (
                    SELECT p.name, SUM(sl.qty)::BIGINT AS units,
                           SUM(sl.qty * sl.unit_price_cents)::BIGINT AS revenue_cents
                    FROM sale_lines sl JOIN products p ON p.id=sl.product_id
                    WHERE s.business_id=$2 AND p.business_id=$2
                    GROUP BY p.id ORDER BY 2 DESC LIMIT 5
                ) top
            ), '[]'::jsonb),
            'branches', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'id', b.id, 'code', b.code, 'name', b.name, 'address', b.address,
                    'active', b.active, 'created_at', b.created_at
                ) ORDER BY b.id)
                FROM branches b WHERE b.business_id=$2
            ), '[]'::jsonb),
            'selected_branch_id', (SELECT id FROM selected_branch),
            'low_stock', COALESCE((
                SELECT jsonb_agg(jsonb_build_object(
                    'id', id, 'sku', sku, 'name', name,
                    'reorder_level', reorder_level, 'on_hand', on_hand
                ) ORDER BY on_hand, name)
                FROM (
                    SELECT p.id, p.sku, p.name, p.reorder_level,
                           COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
                    FROM products p
                    LEFT JOIN stock_balances m
                      ON m.product_id=p.id
                     AND (
                        (SELECT id FROM selected_branch) IS NULL
                        OR m.branch_id=(SELECT id FROM selected_branch)
                     ) AND m.business_id=$2
                    WHERE p.active AND p.business_id=$2
                    GROUP BY p.id
                    HAVING COALESCE(SUM(m.qty),0) <= p.reorder_level
                ) low
            ), '[]'::jsonb)
        )
        FROM sales_totals CROSS JOIN refund_totals
        "#,
    )
    .bind(q.branch_id)
    .bind(me.business_id)
    .fetch_one(&db)
    .await?;

    if let Some(id) = q.branch_id {
        if summary["selected_branch_id"].as_i64() != Some(id) {
            return Err(AppError::BadRequest("branch does not exist or is inactive".into()));
        }
    }
    Ok(Json(summary))
}

// ---------------------------------------------------------------------------
// Date-range reports and CSV export. Dates are UTC calendar days (YYYY-MM-DD).
// Sales count on the day of sale; refunds count on the day they were given.
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct RangeQ {
    from: Option<String>,
    to: Option<String>,
    branch_id: Option<i64>,
}

pub(crate) fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let (y, m, d): (u32, u32, u32) = (
        s[0..4].parse().unwrap_or(0),
        s[5..7].parse().unwrap_or(0),
        s[8..10].parse().unwrap_or(0),
    );
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    y >= 2000 && (1..=dim).contains(&d)
}

/// Returns (from, to, day_after_to). Defaults to the last 30 days. `created_at < day_after_to` keeps filters index-friendly.
async fn resolve(db: &Db, q: &RangeQ) -> Result<(String, String, String)> {
    let (d_from, d_to): (String, String) = sqlx::query_as(
        "SELECT to_char((now() AT TIME ZONE 'UTC')::date - 29, 'YYYY-MM-DD'), to_char((now() AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD')")
        .fetch_one(db).await?;
    let from = q.from.clone().filter(|s| !s.is_empty()).unwrap_or(d_from);
    let to = q.to.clone().filter(|s| !s.is_empty()).unwrap_or(d_to);
    if !valid_date(&from) || !valid_date(&to) {
        return Err(AppError::BadRequest(
            "dates must be real calendar dates like 2026-12-31".into(),
        ));
    }
    if from > to {
        return Err(AppError::BadRequest("'from' must not be after 'to'".into()));
    }
    // Bounded so that one export cannot load years of sales into memory.
    let days: i32 = sqlx::query_scalar("SELECT $1::date - $2::date")
        .bind(&to)
        .bind(&from)
        .fetch_one(db)
        .await?;
    if days > 366 {
        return Err(AppError::BadRequest("choose a range of at most one year".into()));
    }
    let after: String = sqlx::query_scalar("SELECT to_char($1::date + 1, 'YYYY-MM-DD')")
        .bind(&to)
        .fetch_one(db)
        .await?;
    Ok((from, to, after))
}

pub async fn range(State(db): State<Db>, Extension(me): Extension<crate::auth::AuthUser>, Query(q): Query<RangeQ>) -> Result<Json<Value>> {
    let (from, to, after) = resolve(&db, &q).await?;
    if let Some(id)=q.branch_id { let ok: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)").bind(id).bind(me.business_id).fetch_one(&db).await?; if !ok { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); } }
    let (sales, subtotal, discount, total): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(subtotal_cents),0)::BIGINT, COALESCE(SUM(discount_cents),0)::BIGINT, \
                COALESCE(SUM(total_cents),0)::BIGINT FROM sales WHERE created_at >= $1 AND created_at < $2 AND ($3::BIGINT IS NULL OR branch_id=$3) AND business_id=$4")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_one(&db).await?;
    let refunds: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(r.refund_cents),0)::BIGINT FROM sale_returns r JOIN sales s ON s.id=r.sale_id WHERE r.created_at >= $1 AND r.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND r.business_id=$4 AND s.business_id=$4")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_one(&db).await?;
    let units: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(sl.qty),0)::BIGINT FROM sale_lines sl JOIN sales s ON s.id = sl.sale_id \
         WHERE s.created_at >= $1 AND s.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND s.business_id=$4")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_one(&db).await?;
    let daily: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT d, COALESCE(s.n,0)::BIGINT, COALESCE(s.rev,0)::BIGINT, COALESCE(r.ref,0)::BIGINT FROM \
           (SELECT LEFT(created_at,10) AS d, COUNT(*) AS n, SUM(total_cents) AS rev FROM sales \
             WHERE created_at >= $1 AND created_at < $2 AND ($3::BIGINT IS NULL OR branch_id=$3) AND business_id=$4 GROUP BY 1) s \
           FULL JOIN (SELECT LEFT(r.created_at,10) AS d, SUM(r.refund_cents) AS ref FROM sale_returns r JOIN sales s ON s.id=r.sale_id \
             WHERE r.created_at >= $1 AND r.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND r.business_id=$4 AND s.business_id=$4 GROUP BY 1) r USING (d) ORDER BY d")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_all(&db).await?;
    let by_payment: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT payment_method, COUNT(*), COALESCE(SUM(total_cents),0)::BIGINT FROM sales \
         WHERE created_at >= $1 AND created_at < $2 AND ($3::BIGINT IS NULL OR branch_id=$3) AND business_id=$4 GROUP BY 1 ORDER BY 3 DESC",
    )
    .bind(&from)
    .bind(&after)
    .bind(q.branch_id)
    .bind(me.business_id)
    .fetch_all(&db)
    .await?;
    let by_cashier: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT COALESCE(u.username,'(unknown)'), COUNT(*), COALESCE(SUM(s.total_cents),0)::BIGINT FROM sales s \
         LEFT JOIN users u ON u.id = s.user_id WHERE s.created_at >= $1 AND s.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND s.business_id=$4 AND u.business_id=$4 \
         GROUP BY u.id, u.username ORDER BY 3 DESC")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_all(&db).await?;
    let by_product: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT p.sku, p.name, SUM(sl.qty)::BIGINT, SUM(sl.qty*sl.unit_price_cents)::BIGINT FROM sale_lines sl \
         JOIN sales s ON s.id = sl.sale_id JOIN products p ON p.id = sl.product_id \
         WHERE s.created_at >= $1 AND s.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND s.business_id=$4 AND p.business_id=$4 GROUP BY p.id ORDER BY 4 DESC LIMIT 50")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(json!({
        "from": from, "to": to,
        "totals": { "sales": sales, "gross_cents": subtotal, "discount_cents": discount, "sales_total_cents": total,
                    "refunds_cents": refunds, "net_cents": total - refunds, "units": units },
        "daily": daily.into_iter().map(|(date, n, rev, refs)| json!({
            "date": date, "sales": n, "revenue_cents": rev, "refunds_cents": refs, "net_cents": rev - refs })).collect::<Vec<_>>(),
        "by_payment": by_payment.into_iter().map(|(m, n, rev)| json!({"method": m, "sales": n, "revenue_cents": rev})).collect::<Vec<_>>(),
        "by_cashier": by_cashier.into_iter().map(|(u, n, rev)| json!({"username": u, "sales": n, "revenue_cents": rev})).collect::<Vec<_>>(),
        "by_product": by_product.into_iter().map(|(sku, name, u, rev)| json!({"sku": sku, "name": name, "units": u, "revenue_cents": rev})).collect::<Vec<_>>(),
    })))
}

/// Text cells are neutralised against spreadsheet formula injection (=, +, -, @) and quoted when needed.
fn cell(s: &str) -> String {
    let mut t = s.to_string();
    if t.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        t.insert(0, '\'');
    }
    if t.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", t.replace('"', "\"\""))
    } else {
        t
    }
}
fn amt(c: i64) -> String {
    format!(
        "{}{}.{:02}",
        if c < 0 { "-" } else { "" },
        c.abs() / 100,
        c.abs() % 100
    )
}

fn csv(name: String, body: String) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        format!("\u{feff}{body}"),
    ) // BOM so Excel reads UTF-8 correctly
}

pub async fn sales_csv(State(db): State<Db>, Extension(me): Extension<crate::auth::AuthUser>, Query(q): Query<RangeQ>) -> Result<impl IntoResponse> {
    let (from, to, after) = resolve(&db, &q).await?;
    if let Some(id)=q.branch_id { let ok: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)").bind(id).bind(me.business_id).fetch_one(&db).await?; if !ok { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); } }
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, String, String, String, String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT s.id, s.created_at, COALESCE(u.username,''), COALESCE(c.name,''), s.payment_method, \
                s.subtotal_cents, s.discount_cents, s.total_cents, \
                COALESCE((SELECT SUM(r.refund_cents) FROM sale_returns r WHERE r.sale_id = s.id AND r.business_id=$4),0)::BIGINT \
         FROM sales s LEFT JOIN users u ON u.id = s.user_id LEFT JOIN customers c ON c.id = s.customer_id \
         WHERE s.created_at >= $1 AND s.created_at < $2 AND ($3::BIGINT IS NULL OR s.branch_id=$3) AND s.business_id=$4 ORDER BY s.id")
        .bind(&from).bind(&after).bind(q.branch_id).bind(me.business_id).fetch_all(&db).await?;
    let mut out = String::from(
        "sale_id,date_utc,cashier,customer,payment,subtotal,discount,total,refunded\n",
    );
    for (id, at, user, cust, pay, sub, disc, tot, refd) in rows {
        out.push_str(&format!(
            "{id},{},{},{},{},{},{},{},{}\n",
            cell(&at),
            cell(&user),
            cell(&cust),
            cell(&pay),
            amt(sub),
            amt(disc),
            amt(tot),
            amt(refd)
        ));
    }
    Ok(csv(format!("sales_{from}_{to}.csv"), out))
}

pub async fn inventory_csv(State(db): State<Db>, Extension(me): Extension<crate::auth::AuthUser>, Query(q): Query<RangeQ>) -> Result<impl IntoResponse> {
    if let Some(id)=q.branch_id { let ok: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)").bind(id).bind(me.business_id).fetch_one(&db).await?; if !ok { return Err(AppError::BadRequest("branch does not exist or is inactive".into())); } }
    let rows: Vec<(String, String, String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT p.sku, p.name, COALESCE(p.barcode,''), COALESCE(SUM(m.qty),0)::BIGINT, p.reorder_level, p.cost_cents, p.price_cents \
         FROM products p LEFT JOIN stock_balances m ON m.product_id = p.id AND ($1::BIGINT IS NULL OR m.branch_id=$1) AND m.business_id=$2 WHERE p.active AND p.business_id=$2 GROUP BY p.id ORDER BY p.name")
        .bind(q.branch_id).bind(me.business_id).fetch_all(&db).await?;
    let mut out =
        String::from("sku,name,barcode,on_hand,reorder_level,unit_cost,unit_price,stock_value\n");
    for (sku, name, bc, on_hand, reorder, cost, price) in rows {
        out.push_str(&format!(
            "{},{},{},{on_hand},{reorder},{},{},{}\n",
            cell(&sku),
            cell(&name),
            cell(&bc),
            amt(cost),
            amt(price),
            amt(on_hand * cost)
        ));
    }
    Ok(csv("inventory.csv".to_string(), out))
}
