//! Purchasing: purchase orders; receiving a PO books stock in.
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
use serde_json::json;
use sqlx::FromRow;

#[derive(Deserialize)]
pub struct NewPo {
    supplier_id: i64,
    branch_id: Option<i64>,
    lines: Vec<NewPoLine>,
}
#[derive(Deserialize)]
pub struct NewPoLine {
    product_id: i64,
    qty: i64,
    unit_cost_cents: i64,
}

#[derive(Serialize, FromRow)]
pub struct Po {
    id: i64,
    supplier_id: i64,
    branch_id: Option<i64>,
    status: String,
    created_at: String,
    received_at: Option<String>,
}
#[derive(Serialize, FromRow)]
pub struct PoLine {
    id: i64,
    po_id: i64,
    product_id: i64,
    qty: i64,
    unit_cost_cents: i64,
    received_qty: i64,
}
#[derive(Serialize)]
pub struct PoDetail {
    #[serde(flatten)]
    po: Po,
    lines: Vec<PoLine>,
    total_cents: i64,
}

async fn load(db: impl sqlx::PgExecutor<'_> + Copy, id: i64, business_id: i64) -> Result<PoDetail> {
    let po = sqlx::query_as::<_, Po>(
        "SELECT id,supplier_id,branch_id,status,created_at,received_at FROM purchase_orders WHERE id=$1 AND business_id=$2",
    )
    .bind(id).bind(business_id)
    .fetch_one(db)
    .await?;
    let lines = sqlx::query_as::<_, PoLine>(
        "SELECT id,po_id,product_id,qty,unit_cost_cents,received_qty FROM purchase_order_lines WHERE po_id=$1 AND business_id=$2",
    )
    .bind(id).bind(business_id)
    .fetch_all(db)
    .await?;
    let total_cents = lines.iter().try_fold(0_i64, |sum, line| {
        let amount = line.qty.checked_mul(line.unit_cost_cents)
            .ok_or_else(|| AppError::BadRequest("purchase-order amount exceeds the supported limit".into()))?;
        sum.checked_add(amount)
            .ok_or_else(|| AppError::BadRequest("purchase-order amount exceeds the supported limit".into()))
    })?;
    Ok(PoDetail {
        po,
        lines,
        total_cents,
    })
}

pub async fn create(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Json(req): Json<NewPo>,
) -> Result<Json<PoDetail>> {
    if req.lines.is_empty() {
        return Err(AppError::BadRequest(
            "a purchase order needs at least one line".into(),
        ));
    }
    if req.lines.len() > 200 {
        return Err(AppError::BadRequest("a purchase order can have at most 200 lines".into()));
    }
    if req
        .lines
        .iter()
        .any(|l| l.qty <= 0 || l.unit_cost_cents < 0)
    {
        return Err(AppError::BadRequest("qty must be > 0 and cost >= 0".into()));
    }
    let mut tx = db.begin().await?;
    let branch_id = match req.branch_id {
        Some(id) => id,
        None => sqlx::query_scalar(
            "SELECT COALESCE((SELECT branch_id FROM users WHERE id=$1),
                             (SELECT MIN(branch_id) FROM user_branch_memberships WHERE user_id=$1 AND business_id=$2),
                             (SELECT MIN(id) FROM branches WHERE active AND business_id=$2))"
        ).bind(me.id).bind(me.business_id).fetch_one(&mut *tx).await?,
    };
    let branch_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)"
    ).bind(branch_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    if !branch_active {
        return Err(AppError::BadRequest("branch does not exist or is inactive".into()));
    }
    crate::auth::ensure_branch_access(&mut *tx, &me, branch_id).await?;
    let id: i64 =
        sqlx::query_scalar("INSERT INTO purchase_orders (supplier_id, branch_id) VALUES ($1,$2) RETURNING id")
            .bind(req.supplier_id)
            .bind(branch_id)
            .fetch_one(&mut *tx)
            .await?;
    for l in &req.lines {
        sqlx::query("INSERT INTO purchase_order_lines (po_id, product_id, qty, unit_cost_cents) VALUES ($1,$2,$3,$4)")
            .bind(id).bind(l.product_id).bind(l.qty).bind(l.unit_cost_cents)
            .execute(&mut *tx).await?;
    }
    let total = req.lines.iter().try_fold(0_i64, |sum, line| {
        let amount = line.qty.checked_mul(line.unit_cost_cents)
            .ok_or_else(|| AppError::BadRequest("purchase-order amount exceeds the supported limit".into()))?;
        sum.checked_add(amount)
            .ok_or_else(|| AppError::BadRequest("purchase-order amount exceeds the supported limit".into()))
    })?;
    audit::log(
        &mut tx,
        Some(&me),
        "po.create",
        "purchase_order",
        Some(id),
        json!({"supplier_id": req.supplier_id, "lines": req.lines.len(), "total_cents": total}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(load(&db, id, me.business_id).await?))
}

pub async fn list(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
) -> Result<Json<Vec<Po>>> {
    let rows = sqlx::query_as::<_, Po>(
        "SELECT id,supplier_id,branch_id,status,created_at,received_at FROM purchase_orders po
         WHERE po.business_id=$3 AND ($1 IN ('business_owner','administrator','admin')
            OR EXISTS (SELECT 1 FROM user_branch_memberships mb WHERE mb.user_id=$2 AND mb.branch_id=po.branch_id AND mb.business_id=$3)
            OR EXISTS (SELECT 1 FROM users u WHERE u.id=$2 AND u.branch_id=po.branch_id AND u.business_id=$3))
         ORDER BY id DESC",
    )
    .bind(user.role.as_str())
    .bind(user.id)
    .bind(user.business_id)
    .fetch_all(&db)
    .await?;
    Ok(Json(rows))
}

pub async fn get_one(
    State(db): State<Db>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<Json<PoDetail>> {
    let branch_id: Option<i64> = sqlx::query_as::<_, (Option<i64>,)>(
        "SELECT branch_id FROM purchase_orders WHERE id=$1 AND business_id=$2"
    ).bind(id).bind(user.business_id).fetch_optional(&db).await?
      .ok_or_else(|| AppError::NotFound("purchase order not found".into()))?.0;
    if let Some(branch_id) = branch_id {
        let mut conn = db.acquire().await?;
        crate::auth::ensure_branch_access(&mut conn, &user, branch_id).await?;
    } else if !matches!(user.role, crate::auth::Role::BusinessOwner | crate::auth::Role::Administrator | crate::auth::Role::Admin) {
        return Err(AppError::Forbidden);
    }
    Ok(Json(load(&db, id, user.business_id).await?))
}

#[derive(Deserialize)]
pub struct ReceiveLine {
    line_id: i64,
    qty: i64,
}
#[derive(Deserialize)]
pub struct ReceiveRequest {
    branch_id: Option<i64>,
    // Omitted means receive all outstanding quantities (legacy full-receive API).
    lines: Option<Vec<ReceiveLine>>,
}

pub async fn receive(
    State(db): State<Db>,
    Extension(me): Extension<AuthUser>,
    Path(id): Path<i64>,
    idem: crate::idempotency::Key, Json(req): Json<ReceiveRequest>,
) -> Result<Json<PoDetail>> {
    if req.lines.as_ref().is_some_and(|l| l.len() > 200) {
        return Err(AppError::BadRequest("a receipt can have at most 200 lines".into()));
    }
    let mut tx = db.begin().await?;
    crate::idempotency::once(&mut tx, me.id, &idem).await?;
    let order_branch: Option<i64> = sqlx::query_as::<_, (Option<i64>,)>(
        "SELECT branch_id FROM purchase_orders WHERE id=$1 AND business_id=$2 FOR UPDATE"
    ).bind(id).bind(me.business_id).fetch_optional(&mut *tx).await?
      .ok_or_else(|| AppError::NotFound("purchase order not found".into()))?.0;
    let branch_id = match req.branch_id.or(order_branch) {
        Some(id) => id,
        None => sqlx::query_scalar(
            "SELECT COALESCE((SELECT branch_id FROM users WHERE id=$1),
                             (SELECT MIN(branch_id) FROM user_branch_memberships WHERE user_id=$1 AND business_id=$2),
                             (SELECT MIN(id) FROM branches WHERE active AND business_id=$2))"
        ).bind(me.id).bind(me.business_id).fetch_one(&mut *tx).await?,
    };
    if order_branch.is_some_and(|existing| existing != branch_id) {
        return Err(AppError::Conflict("purchase order belongs to a different branch".into()));
    }
    let branch_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM branches WHERE id=$1 AND active AND business_id=$2)"
    ).bind(branch_id).bind(me.business_id).fetch_one(&mut *tx).await?;
    if !branch_active {
        return Err(AppError::BadRequest("branch does not exist or is inactive".into()));
    }
    crate::auth::ensure_branch_access(&mut *tx, &me, branch_id).await?;
    if order_branch.is_none() {
        sqlx::query("UPDATE purchase_orders SET branch_id=$1 WHERE id=$2")
            .bind(branch_id).bind(id).execute(&mut *tx).await?;
    }

    let status: String = sqlx::query_scalar(
        "SELECT status FROM purchase_orders WHERE id=$1 AND business_id=$2"
    )
    .bind(id).bind(me.business_id)
    .fetch_one(&mut *tx)
    .await?;
    if status != "open" && status != "partially_received" {
        return Err(AppError::Conflict(format!("purchase order is already {status}")));
    }

    let lines = sqlx::query_as::<_, PoLine>(
        "SELECT id,po_id,product_id,qty,unit_cost_cents,received_qty FROM purchase_order_lines WHERE po_id=$1 AND business_id=$2 ORDER BY id FOR UPDATE"
    )
    .bind(id).bind(me.business_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut requested: Vec<ReceiveLine> = match req.lines {
        Some(lines) => lines,
        None => lines.iter()
            .filter(|line| line.qty > line.received_qty)
            .map(|line| ReceiveLine { line_id: line.id, qty: line.qty - line.received_qty })
            .collect(),
    };
    if requested.is_empty() {
        return Err(AppError::BadRequest("enter at least one quantity to receive".into()));
    }

    // Lock products in the same order as checkout does, to avoid deadlocks.
    requested.sort_by_key(|item| lines.iter().find(|l| l.id == item.line_id).map(|l| l.product_id));

    let mut seen = std::collections::HashSet::new();
    let mut received_units = 0_i64;
    let mut received_total = 0_i64;
    // The first stock movement of this receipt identifies its journal entry.
    let mut receipt_id: Option<i64> = None;
    for item in &requested {
        if item.qty <= 0 {
            return Err(AppError::BadRequest("received quantities must be positive whole numbers".into()));
        }
        if !seen.insert(item.line_id) {
            return Err(AppError::BadRequest("a purchase-order line may only appear once per receipt".into()));
        }
        let line = lines.iter().find(|line| line.id == item.line_id)
            .ok_or_else(|| AppError::BadRequest("purchase-order line does not belong to this order".into()))?;
        let outstanding = line.qty - line.received_qty;
        if item.qty > outstanding {
            return Err(AppError::BadRequest(format!(
                "received quantity for line {} exceeds outstanding quantity {}", line.id, outstanding
            )));
        }

        sqlx::query(
            "UPDATE purchase_order_lines SET received_qty=received_qty+$1 WHERE id=$2"
        )
        .bind(item.qty)
        .bind(line.id)
        .execute(&mut *tx)
        .await?;
        crate::inventory::blend_cost(&mut tx, line.product_id, item.qty, line.unit_cost_cents).await?;
        let movement_id: i64 = sqlx::query_scalar(
            "INSERT INTO stock_movements (product_id, branch_id, qty, kind, ref_id) VALUES ($1,$2,$3,'purchase',$4) RETURNING id"
        )
        .bind(line.product_id)
        .bind(branch_id)
        .bind(item.qty)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        receipt_id.get_or_insert(movement_id);
        received_units = received_units.checked_add(item.qty)
            .ok_or_else(|| AppError::BadRequest("received quantity exceeds the supported limit".into()))?;
        let amount = item.qty.checked_mul(line.unit_cost_cents)
            .and_then(|v| received_total.checked_add(v))
            .ok_or_else(|| AppError::BadRequest("received amount exceeds the supported limit".into()))?;
        received_total = amount;
    }

    if let Some(receipt_id) = receipt_id.filter(|_| received_total > 0) {
        crate::accounting::post_system_journal(
            &mut tx, me.id, "po_receipt", receipt_id,
            &format!("Goods received on purchase order #{id}"),
            Some(&format!("po-receipt:{receipt_id}")),
            vec![
                crate::accounting::SystemJournalLine {
                    account_code: "1200", description: Some("Inventory received".into()),
                    debit_cents: received_total, credit_cents: 0,
                },
                crate::accounting::SystemJournalLine {
                    account_code: "2050", description: Some("Awaiting supplier bill".into()),
                    debit_cents: 0, credit_cents: received_total,
                },
            ],
        ).await?;
    }

    let complete = lines.iter().all(|line| {
        let added = requested.iter()
            .find(|item| item.line_id == line.id)
            .map(|item| item.qty)
            .unwrap_or(0);
        line.received_qty + added == line.qty
    });
    let next_status = if complete { "received" } else { "partially_received" };
    if complete {
        sqlx::query(&format!(
            "UPDATE purchase_orders SET status='received', received_at={} WHERE id=$1",
            crate::db::NOW
        ))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("UPDATE purchase_orders SET status='partially_received' WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }

    audit::log(
        &mut tx,
        Some(&me),
        "po.receive",
        "purchase_order",
        Some(id),
        json!({
            "lines": requested.len(),
            "units": received_units,
            "total_cents": received_total,
            "status": next_status,
            "branch_id": branch_id
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(load(&db, id, me.business_id).await?))
}
