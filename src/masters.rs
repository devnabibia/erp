//! Master data: products, suppliers, customers.
use crate::{
    audit,
    auth::AuthUser,
    db::Db,
    error::{AppError, Result},
};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
pub struct Product {
    id: i64,
    sku: String,
    name: String,
    barcode: Option<String>,
    price_cents: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_cents: Option<i64>,
    reorder_level: i64,
    active: bool,
}

/// Cost prices (and so margins) are for managers.
fn visible_to(user: &AuthUser, mut p: Product) -> Product {
    if !user.role.allows(crate::auth::Role::Manager) {
        p.cost_cents = None;
    }
    p
}

#[derive(Deserialize)]
pub struct NewProduct {
    sku: String,
    name: String,
    price_cents: i64,
    barcode: Option<String>,
    #[serde(default)]
    cost_cents: i64,
    #[serde(default)]
    reorder_level: i64,
}

const PCOLS: &str = "id, sku, name, barcode, price_cents, cost_cents, reorder_level, active";

pub(crate) fn check_len(field: &str, v: Option<&str>, max: usize) -> Result<()> {
    if v.is_some_and(|s| s.chars().count() > max) {
        return Err(AppError::BadRequest(format!("{field} must be {max} characters or fewer")));
    }
    Ok(())
}

/// Blank barcodes are stored as NULL so they never collide with each other.
fn clean(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

pub async fn create_product(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(p): Json<NewProduct>,
) -> Result<Json<Product>> {
    if p.sku.trim().is_empty() || p.name.trim().is_empty() {
        return Err(AppError::BadRequest("sku and name are required".into()));
    }
    check_len("sku", Some(&p.sku), 64)?;
    check_len("name", Some(&p.name), 200)?;
    check_len("barcode", p.barcode.as_deref(), 64)?;
    if p.price_cents < 0 || p.cost_cents < 0 || p.reorder_level < 0 {
        return Err(AppError::BadRequest("amounts must be >= 0".into()));
    }
    let mut tx = db.begin().await?;
    let row = sqlx::query_as::<_, Product>(&format!(
        "INSERT INTO products (sku, name, price_cents, cost_cents, reorder_level, barcode, business_id) \
         VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING {PCOLS}"
    ))
    .bind(p.sku.trim())
    .bind(p.name.trim())
    .bind(p.price_cents)
    .bind(p.cost_cents)
    .bind(p.reorder_level)
    .bind(clean(p.barcode))
    .bind(me.business_id)
    .fetch_one(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(&me), "product.create", "product", Some(row.id),
        json!({"sku": row.sku, "name": row.name, "price_cents": row.price_cents, "barcode": row.barcode})).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn list_products(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
) -> Result<Json<Vec<Product>>> {
    let rows = sqlx::query_as::<_, Product>(&format!("SELECT {PCOLS} FROM products WHERE business_id=$1 ORDER BY name"))
        .bind(me.business_id)
        .fetch_all(&db)
        .await?;
    Ok(Json(rows.into_iter().map(|p| visible_to(&me, p)).collect()))
}

pub async fn get_product(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<Product>> {
    let row = sqlx::query_as::<_, Product>(&format!("SELECT {PCOLS} FROM products WHERE id=$1 AND business_id=$2"))
        .bind(id)
        .bind(me.business_id)
        .fetch_one(&db)
        .await?;
    Ok(Json(visible_to(&me, row)))
}

/// Scanner lookup: exact barcode match on an active product.
pub async fn by_barcode(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(code): Path<String>,
) -> Result<Json<Product>> {
    let row = sqlx::query_as::<_, Product>(&format!(
        "SELECT {PCOLS} FROM products WHERE barcode=$1 AND active AND business_id=$2"
    ))
    .bind(code.trim())
    .bind(me.business_id)
    .fetch_one(&db)
    .await?;
    Ok(Json(visible_to(&me, row)))
}

/// Partial update: omitted fields stay as they are. `barcode: ""` clears the barcode.
#[derive(Deserialize)]
pub struct PatchProduct {
    name: Option<String>,
    price_cents: Option<i64>,
    reorder_level: Option<i64>,
    barcode: Option<String>,
    active: Option<bool>,
}

pub async fn patch_product(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(p): Json<PatchProduct>,
) -> Result<Json<Product>> {
    if p.price_cents.is_some_and(|v| v < 0) || p.reorder_level.is_some_and(|v| v < 0) {
        return Err(AppError::BadRequest("amounts must be >= 0".into()));
    }
    if p.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(AppError::BadRequest("name cannot be empty".into()));
    }
    check_len("name", p.name.as_deref(), 200)?;
    check_len("barcode", p.barcode.as_deref(), 64)?;
    let mut tx = db.begin().await?;
    let old = sqlx::query_as::<_, Product>(&format!(
        "SELECT {PCOLS} FROM products WHERE id=$1 AND business_id=$2 FOR UPDATE"
    ))
     .bind(id)
    .bind(me.business_id)
    .fetch_one(&mut *tx)
    .await?;
    let row = sqlx::query_as::<_, Product>(&format!(
        "UPDATE products SET name = COALESCE($1, name), price_cents = COALESCE($2, price_cents), \
         reorder_level = COALESCE($3, reorder_level), \
         barcode = CASE WHEN $4::text IS NULL THEN barcode WHEN $4::text = '' THEN NULL ELSE $4::text END, \
         active = COALESCE($5, active) WHERE id = $6 AND business_id = $7 RETURNING {PCOLS}"))
        .bind(p.name.map(|n| n.trim().to_string())).bind(p.price_cents).bind(p.reorder_level)
         .bind(p.barcode.map(|b| b.trim().to_string())).bind(p.active).bind(id).bind(me.business_id)
        .fetch_one(&mut *tx).await?;
    // Record exactly what changed (old -> new); no entry if nothing did.
    let mut ch = serde_json::Map::new();
    if old.name != row.name {
        ch.insert("name".into(), json!({"from": old.name, "to": row.name}));
    }
    if old.price_cents != row.price_cents {
        ch.insert(
            "price_cents".into(),
            json!({"from": old.price_cents, "to": row.price_cents}),
        );
    }
    if old.reorder_level != row.reorder_level {
        ch.insert(
            "reorder_level".into(),
            json!({"from": old.reorder_level, "to": row.reorder_level}),
        );
    }
    if old.barcode != row.barcode {
        ch.insert(
            "barcode".into(),
            json!({"from": old.barcode, "to": row.barcode}),
        );
    }
    if old.active != row.active {
        ch.insert(
            "active".into(),
            json!({"from": old.active, "to": row.active}),
        );
    }
    if !ch.is_empty() {
        audit::log(
            &mut tx,
            Some(&me),
            "product.update",
            "product",
            Some(id),
            Value::Object(ch),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(row))
}

#[derive(Serialize, FromRow)]
pub struct Party {
    id: i64,
    name: String,
    email: Option<String>,
    phone: Option<String>,
}

#[derive(Deserialize)]
pub struct NewParty {
    name: String,
    email: Option<String>,
    phone: Option<String>,
}

/// Partial update: omitted fields stay as they are; "" clears email/phone.
#[derive(Deserialize)]
pub struct PatchParty {
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
}

fn check_party(name: Option<&str>, email: Option<&str>) -> Result<()> {
    check_len("name", name, 200)?;
    check_len("email", email, 254)?;
    if name.is_some_and(|n| n.trim().is_empty()) {
        return Err(AppError::BadRequest("name is required".into()));
    }
    if email.is_some_and(|e| !e.trim().is_empty() && !e.contains('@')) {
        return Err(AppError::BadRequest("email looks invalid".into()));
    }
    Ok(())
}

macro_rules! party_handlers {
    ($table:literal, $create:ident, $list:ident, $patch:ident) => {
        pub async fn $create(State(db): State<Db>, Extension(me): Extension<AuthUser>, Json(p): Json<NewParty>) -> Result<Json<Party>> {
            check_party(Some(&p.name), p.email.as_deref())?;
            check_len("phone", p.phone.as_deref(), 40)?;
            let row = sqlx::query_as::<_, Party>(concat!(
                "INSERT INTO ", $table, " (name,email,phone,business_id) VALUES ($1,$2,$3,$4) RETURNING id,name,email,phone"))
                 .bind(p.name.trim()).bind(clean(p.email)).bind(clean(p.phone)).bind(me.business_id)
                .fetch_one(&db).await?;
            Ok(Json(row))
        }
        pub async fn $list(State(db): State<Db>, Extension(me): Extension<AuthUser>) -> Result<Json<Vec<Party>>> {
            let rows = sqlx::query_as::<_, Party>(concat!(
                "SELECT id,name,email,phone FROM ", $table, " WHERE business_id=$1 ORDER BY name"))
                .bind(me.business_id).fetch_all(&db).await?;
            Ok(Json(rows))
        }
        pub async fn $patch(State(db): State<Db>, Extension(me): Extension<AuthUser>, Path(id): Path<i64>, Json(p): Json<PatchParty>) -> Result<Json<Party>> {
            check_party(p.name.as_deref(), p.email.as_deref())?;
            check_len("phone", p.phone.as_deref(), 40)?;
            let row = sqlx::query_as::<_, Party>(concat!(
                "UPDATE ", $table, " SET name = COALESCE($1, name), ",
                "email = CASE WHEN $2::text IS NULL THEN email WHEN $2::text = '' THEN NULL ELSE $2::text END, ",
                "phone = CASE WHEN $3::text IS NULL THEN phone WHEN $3::text = '' THEN NULL ELSE $3::text END ",
                "WHERE id = $4 AND business_id = $5 RETURNING id,name,email,phone"))
                .bind(p.name.map(|n| n.trim().to_string()))
                .bind(p.email.map(|e| e.trim().to_string()))
                 .bind(p.phone.map(|e| e.trim().to_string()))
                .bind(id).bind(me.business_id).fetch_one(&db).await?;
            Ok(Json(row))
        }
    };
}
party_handlers!("suppliers", create_supplier, list_suppliers, patch_supplier);
party_handlers!("customers", create_customer, list_customers, patch_customer);
