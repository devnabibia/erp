//! Warehouse locations and audited stock transfers.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Path, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Serialize, FromRow)]
pub struct Warehouse { id:i64, name:String, address:Option<String>, active:bool, is_default:bool }

#[derive(Deserialize)]
pub struct NewWarehouse { name:String, address:Option<String> }

#[derive(Deserialize)]
pub struct Transfer { product_id:i64, from_warehouse_id:i64, to_warehouse_id:i64, qty:i64, note:Option<String> }

#[derive(Serialize, FromRow)]
pub struct LocationStock { product_id:i64, sku:String, name:String, on_hand:i64, reorder_level:i64 }

pub async fn list(State(db):State<Db>) -> Result<Json<Vec<Warehouse>>> {
    let rows=sqlx::query_as::<_,Warehouse>("SELECT id,name,address,active,is_default FROM warehouses WHERE active ORDER BY is_default DESC,name")
        .fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn create(State(db):State<Db>, Extension(me):Extension<AuthUser>, Json(req):Json<NewWarehouse>) -> Result<Json<Warehouse>> {
    let name=req.name.trim();
    if name.is_empty() || name.len()>100 { return Err(AppError::BadRequest("warehouse name must be 1–100 characters".into())); }
    let address=req.address.map(|v|v.trim().chars().take(240).collect::<String>()).filter(|v|!v.is_empty());
    let mut tx=db.begin().await?;
    let row=sqlx::query_as::<_,Warehouse>("INSERT INTO warehouses(name,address) VALUES($1,$2) RETURNING id,name,address,active,is_default")
        .bind(name).bind(&address).fetch_one(&mut *tx).await?;
    audit::log(&mut tx,Some(&me),"warehouse.create","warehouse",Some(row.id),json!({"name":row.name,"address":row.address})).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn stock(State(db):State<Db>, Path(id):Path<i64>) -> Result<Json<Vec<LocationStock>>> {
    let rows=sqlx::query_as::<_,LocationStock>(
        "SELECT p.id AS product_id,p.sku,p.name,p.reorder_level,COALESCE(SUM(m.qty),0)::BIGINT AS on_hand
         FROM products p LEFT JOIN stock_movements m ON m.product_id=p.id AND m.warehouse_id=$1
         WHERE p.active GROUP BY p.id ORDER BY p.name")
        .bind(id).fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn transfer(State(db):State<Db>, Extension(me):Extension<AuthUser>, Json(req):Json<Transfer>) -> Result<Json<serde_json::Value>> {
    if req.qty<=0 { return Err(AppError::BadRequest("transfer quantity must be greater than zero".into())); }
    if req.from_warehouse_id==req.to_warehouse_id { return Err(AppError::BadRequest("source and destination must differ".into())); }
    let mut tx=db.begin().await?;
    sqlx::query("SELECT id FROM products WHERE id=$1 AND active FOR UPDATE").bind(req.product_id).fetch_one(&mut *tx).await?;
    let locations: i64=sqlx::query_scalar("SELECT COUNT(*) FROM warehouses WHERE active AND id IN ($1,$2)")
        .bind(req.from_warehouse_id).bind(req.to_warehouse_id).fetch_one(&mut *tx).await?;
    if locations!=2 { return Err(AppError::BadRequest("source or destination warehouse is unavailable".into())); }
    let available:i64=sqlx::query_scalar("SELECT COALESCE(SUM(qty),0)::BIGINT FROM stock_movements WHERE product_id=$1 AND warehouse_id=$2")
        .bind(req.product_id).bind(req.from_warehouse_id).fetch_one(&mut *tx).await?;
    if req.qty>available { return Err(AppError::Conflict(format!("only {available} units are available at the source warehouse"))); }
    sqlx::query("INSERT INTO stock_movements(product_id,warehouse_id,qty,kind,note) VALUES($1,$2,$3,'transfer_out',$4),($1,$5,$6,'transfer_in',$4)")
        .bind(req.product_id).bind(req.from_warehouse_id).bind(-req.qty).bind(&req.note).bind(req.to_warehouse_id).bind(req.qty)
        .execute(&mut *tx).await?;
    audit::log(&mut tx,Some(&me),"stock.transfer","product",Some(req.product_id),json!({
        "from_warehouse_id":req.from_warehouse_id,"to_warehouse_id":req.to_warehouse_id,"qty":req.qty,"note":req.note
    })).await?;
    tx.commit().await?;
    Ok(Json(json!({"product_id":req.product_id,"from_warehouse_id":req.from_warehouse_id,"to_warehouse_id":req.to_warehouse_id,"qty":req.qty,"status":"transferred"})))
}
