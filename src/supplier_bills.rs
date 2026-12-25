//! Supplier bills and outgoing payment ledger for received purchase orders.
use crate::{audit, auth::AuthUser, db::Db, error::{AppError, Result}};
use axum::{extract::{Path, Query, State}, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct NewBill { purchase_order_id:i64, due_date:String }
#[derive(Deserialize)]
pub struct NewPayment { amount_cents:i64, payment_method:String, reference:Option<String> }
#[derive(Deserialize)]
pub struct BillQuery { status:Option<String>, supplier_id:Option<i64> }

#[derive(Serialize, FromRow)]
pub struct BillRow {
    id:i64, purchase_order_id:i64, supplier_id:i64, supplier_name:String,
    due_date:String, total_cents:i64, paid_cents:i64, balance_cents:i64,
    status:String, created_at:String,
}

const SELECT_BILLS:&str = "SELECT b.id,b.purchase_order_id,b.supplier_id,s.name AS supplier_name, \
 to_char(b.due_date,'YYYY-MM-DD') AS due_date,b.total_cents, \
 COALESCE(SUM(p.amount_cents),0)::BIGINT AS paid_cents, \
 (b.total_cents-COALESCE(SUM(p.amount_cents),0))::BIGINT AS balance_cents, \
 CASE WHEN COALESCE(SUM(p.amount_cents),0)>=b.total_cents THEN 'paid' \
      WHEN b.due_date<CURRENT_DATE THEN 'overdue' ELSE 'unpaid' END AS status, \
 to_char(b.created_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS') AS created_at \
 FROM supplier_bills b JOIN suppliers s ON s.id=b.supplier_id AND s.business_id=b.business_id LEFT JOIN supplier_bill_payments p ON p.bill_id=b.id AND p.business_id=b.business_id";

pub async fn create(State(db):State<Db>,Extension(me):Extension<AuthUser>,Json(req):Json<NewBill>)->Result<Json<BillRow>>{
    if req.purchase_order_id<=0 || !crate::reports::valid_date(&req.due_date){
        return Err(AppError::BadRequest("provide a valid purchase_order_id and due_date (YYYY-MM-DD)".into()));
    }
    let mut tx=db.begin().await?;
    let po:Option<(i64,String)>=sqlx::query_as("SELECT supplier_id,status FROM purchase_orders WHERE id=$1 AND business_id=$2 FOR UPDATE")
        .bind(req.purchase_order_id).bind(me.business_id).fetch_optional(&mut *tx).await?;
    let (supplier_id,status)=po.ok_or_else(||AppError::NotFound("purchase order not found".into()))?;
    if status!="received"{return Err(AppError::BadRequest("supplier bills can only be created from received purchase orders".into()));}
    let total:i64=sqlx::query_scalar("SELECT COALESCE(SUM(qty*unit_cost_cents),0)::BIGINT FROM purchase_order_lines WHERE po_id=$1 AND business_id=$2")
        .bind(req.purchase_order_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let id:i64=sqlx::query_scalar("INSERT INTO supplier_bills(purchase_order_id,supplier_id,due_date,total_cents,created_by) VALUES($1,$2,$3::date,$4,$5) RETURNING id")
        .bind(req.purchase_order_id).bind(supplier_id).bind(&req.due_date).bind(total).bind(me.id).fetch_one(&mut *tx).await?;
    if total > 0 {
        let reference_key = format!("supplier-bill:{id}");
        crate::accounting::post_system_journal(
            &mut tx, me.id, "supplier_bill", id, &format!("Supplier bill #{id}"),
            Some(&reference_key), vec![
                crate::accounting::SystemJournalLine {
                    account_code: "2050", description: Some("Goods received now invoiced".into()),
                    debit_cents: total, credit_cents: 0,
                },
                crate::accounting::SystemJournalLine {
                    account_code: "2000", description: Some("Accounts payable".into()),
                    debit_cents: 0, credit_cents: total,
                },
            ],
        ).await?;
    }
    let row=sqlx::query_as::<_,BillRow>(&format!("{SELECT_BILLS} WHERE b.id=$1 AND b.business_id=$2 GROUP BY b.id,s.name"))
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    audit::log(&mut tx,Some(&me),"supplier_bill.create","supplier_bill",Some(id),json!({
        "purchase_order_id":req.purchase_order_id,"supplier_id":supplier_id,"total_cents":total,"due_date":req.due_date
    })).await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub async fn list(State(db):State<Db>,Extension(me):Extension<AuthUser>,Query(q):Query<BillQuery>)->Result<Json<Vec<BillRow>>>{
    if q.status.as_deref().is_some_and(|s|!["paid","unpaid","overdue"].contains(&s)){
        return Err(AppError::BadRequest("status must be paid, unpaid or overdue".into()));
    }
    let sql=format!("{SELECT_BILLS} WHERE b.business_id=$3 AND ($2::bigint IS NULL OR b.supplier_id=$2) GROUP BY b.id,s.name HAVING ($1::text IS NULL OR CASE WHEN COALESCE(SUM(p.amount_cents),0)>=b.total_cents THEN 'paid' WHEN b.due_date<CURRENT_DATE THEN 'overdue' ELSE 'unpaid' END=$1) ORDER BY b.id DESC LIMIT 500");
    let rows=sqlx::query_as::<_,BillRow>(&sql).bind(q.status).bind(q.supplier_id).bind(me.business_id).fetch_all(&db).await?;
    Ok(Json(rows))
}

pub async fn detail(State(db):State<Db>,Extension(me):Extension<AuthUser>,Path(id):Path<i64>)->Result<Json<serde_json::Value>>{
    let bill=sqlx::query_as::<_,BillRow>(&format!("{SELECT_BILLS} WHERE b.id=$1 GROUP BY b.id,s.name"))
        .bind(id).bind(me.business_id).fetch_one(&db).await?;
    let rows:Vec<(i64,i64,String,Option<String>,String)>=sqlx::query_as(
        "SELECT id,amount_cents,payment_method,reference,to_char(paid_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS') FROM supplier_bill_payments WHERE bill_id=$1 AND business_id=$2 ORDER BY id")
        .bind(id).bind(me.business_id).fetch_all(&db).await?;
    let payments:Vec<_>=rows.into_iter().map(|(id,amount_cents,payment_method,reference,paid_at)|json!({
        "id":id,"amount_cents":amount_cents,"payment_method":payment_method,"reference":reference,"paid_at":paid_at
    })).collect();
    Ok(Json(json!({"bill":bill,"payments":payments})))
}

pub async fn add_payment(State(db):State<Db>,Extension(me):Extension<AuthUser>,Path(id):Path<i64>,idem: crate::idempotency::Key, Json(req):Json<NewPayment>)->Result<Json<BillRow>>{
    if req.amount_cents<=0{return Err(AppError::BadRequest("amount_cents must be greater than zero".into()));}
    if !["cash","card","mobile","bank"].contains(&req.payment_method.as_str()){
        return Err(AppError::BadRequest("payment_method must be cash, card, mobile or bank".into()));
    }
    let reference=req.reference.map(|s|s.trim().chars().take(120).collect::<String>()).filter(|s|!s.is_empty());
    let mut tx=db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    let locked:Option<i64>=sqlx::query_scalar("SELECT id FROM supplier_bills WHERE id=$1 AND business_id=$2 FOR UPDATE")
        .bind(id).bind(me.business_id).fetch_optional(&mut *tx).await?;
    if locked.is_none(){return Err(AppError::NotFound("supplier bill not found".into()));}
    let paid:i64=sqlx::query_scalar("SELECT COALESCE(SUM(amount_cents),0)::BIGINT FROM supplier_bill_payments WHERE bill_id=$1 AND business_id=$2")
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    let total:i64=sqlx::query_scalar("SELECT total_cents FROM supplier_bills WHERE id=$1 AND business_id=$2").bind(id).fetch_one(&mut *tx).await?;
    let balance=total-paid;
    if req.amount_cents>balance{return Err(AppError::BadRequest(format!("payment exceeds outstanding balance of {balance} cents")));}
    let cash_session_id = if req.payment_method == "cash" {
        Some(crate::till::open_session_id_shared(&mut tx, me.id).await?
            .ok_or_else(|| AppError::Conflict("open a till before recording a cash supplier payment".into()))?)
    } else { None };
    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO supplier_bill_payments(bill_id,amount_cents,payment_method,reference,paid_by)
         VALUES($1,$2,$3,$4,$5) RETURNING id")
        .bind(id).bind(req.amount_cents).bind(&req.payment_method).bind(&reference).bind(me.id)
        .fetch_one(&mut *tx).await?;
    if let Some(session_id) = cash_session_id {
        sqlx::query("INSERT INTO cash_movements (session_id,user_id,amount_cents,reason) VALUES ($1,$2,$3,$4)")
            .bind(session_id).bind(me.id).bind(-req.amount_cents).bind(format!("Supplier bill #{} payment", id))
            .execute(&mut *tx).await?;
    }
    let payment_account = match req.payment_method.as_str() {
        "cash" => "1000",
        "card" | "mobile" | "bank" => "1010",
        _ => unreachable!("payment method validated above"),
    };
    let reference_key = format!("supplier-bill-payment:{payment_id}");
    crate::accounting::post_system_journal(
        &mut tx, me.id, "supplier_bill_payment", payment_id,
        &format!("Payment for supplier bill #{id}"), Some(&reference_key), vec![
            crate::accounting::SystemJournalLine {
                account_code: "2000", description: Some("Accounts payable settled".into()),
                debit_cents: req.amount_cents, credit_cents: 0,
            },
            crate::accounting::SystemJournalLine {
                account_code: payment_account, description: Some("Supplier payment".into()),
                debit_cents: 0, credit_cents: req.amount_cents,
            },
        ],
    ).await?;
    audit::log(&mut tx,Some(&me),"supplier_bill.payment","supplier_bill",Some(id),json!({
        "amount_cents":req.amount_cents,"payment_method":req.payment_method,"reference":reference
    })).await?;
    let row=sqlx::query_as::<_,BillRow>(&format!("{SELECT_BILLS} WHERE b.id=$1 AND b.business_id=$2 GROUP BY b.id,s.name"))
        .bind(id).bind(me.business_id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(row))
}
