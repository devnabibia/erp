mod audit;
mod accounting;
mod branches;
mod auth;
mod db;
mod dbtools;
mod error;
mod expenses;
mod idempotency;
mod inventory;
mod invoices;
mod limits;
mod masters;
mod pos;
mod password_reset;
mod platform;
mod purchasing;
mod reports;
mod returns;
mod security;
mod shifts;
mod supplier_bills;
mod till;

use auth::Role;

/// The code of the business a router serves.
#[derive(Clone)]
pub struct Business(pub String);
use axum::{
    extract::DefaultBodyLimit,
    middleware::{from_fn, from_fn_with_state},
    routing::{get, patch, post},
    Router,
};

fn idle_secs() -> i64 { std::env::var("IDLE_TIMEOUT_SECS").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(7200).max(1) }

/// Liveness check used by Render to confirm that the HTTP process is running.
async fn health() -> &'static str {
    "ok"
}

/// Readiness check: the database and latest purchase-receiving schema must be available.
async fn ready(
    axum::extract::State(db): axum::extract::State<db::Db>,
) -> (axum::http::StatusCode, &'static str) {
    let ready = sqlx::query_scalar::<_, bool>(
        "SELECT to_regclass('erp.users') IS NOT NULL
            AND to_regclass('erp.products') IS NOT NULL
            AND to_regclass('erp.purchase_order_lines') IS NOT NULL
            AND to_regclass('erp.stock_balances') IS NOT NULL
            AND to_regclass('erp.idempotency_keys') IS NOT NULL
            AND EXISTS (
                SELECT 1 FROM information_schema.columns
                WHERE table_schema='erp'
                  AND table_name='purchase_order_lines'
                  AND column_name='received_qty'
            )
            AND EXISTS (
                SELECT 1 FROM information_schema.columns
                WHERE table_schema='erp'
                  AND table_name='sale_lines'
                  AND column_name='unit_cost_cents'
            )
            AND EXISTS (
                SELECT 1 FROM information_schema.columns
                WHERE table_schema='erp'
                  AND table_name='sale_returns'
                  AND column_name='paid_back_cents'
            )
            AND EXISTS (
                SELECT 1 FROM erp.gl_accounts WHERE code='2050'
            )",
    )
    .fetch_one(&db)
    .await
    .unwrap_or(false);

    if ready {
        (axum::http::StatusCode::OK, "ok")
    } else {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "database schema is not ready",
        )
    }
}

/// Listens with a deeper accept queue than the default, for when many clients connect at the same moment.
async fn listen(addr: &str) -> anyhow::Result<tokio::net::TcpListener> {
    let mut last = None;
    for a in tokio::net::lookup_host(addr).await? {
        let socket = if a.is_ipv4() {
            tokio::net::TcpSocket::new_v4()?
        } else {
            tokio::net::TcpSocket::new_v6()?
        };
        #[cfg(unix)]
        socket.set_reuseaddr(true)?;
        match socket.bind(a).and_then(|()| socket.listen(4096)) {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) => e.into(),
        None => anyhow::anyhow!("cannot resolve {addr}"),
    })
}

/// Lets requests in progress finish when the service is restarted or redeployed.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// All the shop routes, bound to one business's database pool.
fn business_router(pool: db::Db, business: &str) -> Router {
    let guard = |role: Role| from_fn_with_state((pool.clone(), role), auth::require);

    // Any signed-in user (cashier and up): POS counter work.
    let staff = Router::new()
        .route("/me", get(auth::me))
        .route("/me/email", post(password_reset::set_email))
        .route("/logout", post(auth::logout))
        .route("/me/password", post(auth::change_password))
        .route("/products", get(masters::list_products))
        .route("/products/:id", get(masters::get_product))
        .route("/products/by-barcode/:code", get(masters::by_barcode))
        .route(
            "/customers",
            post(masters::create_customer).get(masters::list_customers),
        )
        .route("/inventory", get(inventory::stock_levels))
        .route("/branches", get(branches::list))
        .route("/branches/:id/stock", get(branches::stock))
        .route("/transactions", get(pos::list))
        .route("/shifts/current", get(shifts::current))
        .route("/shifts/start", post(shifts::start))
        .route("/shifts/end", post(shifts::end))
        .route("/shifts/mine", get(shifts::mine))
        .route("/sales", post(pos::checkout))
        .route("/sales/mine", get(pos::list_mine))
        .route("/till/open", post(till::open))
        .route("/till/current", get(till::current))
        .route("/till/movements", post(till::movement))
        .route("/till/close", post(till::close))
        .route("/till/mine", get(till::mine))
        .route("/sales/:id", get(pos::get_one))
        .route_layer(guard(Role::Cashier));

    // Catalogue, purchasing, stock control, reporting. Open to every signed-in user.
    let manager = Router::new()
        .route("/products", post(masters::create_product))
        .route("/products/:id", patch(masters::patch_product))
        .route(
            "/suppliers",
            post(masters::create_supplier).get(masters::list_suppliers),
        )
        .route("/suppliers/:id", patch(masters::patch_supplier))
        .route("/customers/:id", patch(masters::patch_customer))
        .route("/customers/:id/sales", get(pos::list_by_customer))
        .route("/inventory/low-stock", get(inventory::low_stock))
        .route("/inventory/movements", get(inventory::movements))
        .route("/inventory/adjust", post(inventory::adjust))
        .route("/branches", post(branches::create))
        .route("/stock-transfers", post(branches::transfer).get(branches::transfers))
        .route(
            "/purchase-orders",
            post(purchasing::create).get(purchasing::list),
        )
        .route("/purchase-orders/:id", get(purchasing::get_one))
        .route("/purchase-orders/:id/receive", post(purchasing::receive))
        .route("/sales", get(pos::list))
        .route(
            "/sales/:id/returns",
            post(returns::create).get(returns::list_for_sale),
        )
        .route("/reports/summary", get(reports::summary))
        .route("/accounts", get(accounting::accounts).post(accounting::create_account))
        .route("/journal-entries", get(accounting::journals).post(accounting::create_journal))
        .route("/journal-entries/:id", get(accounting::journal_detail))
        .route("/reports/trial-balance", get(accounting::trial_balance))
        .route("/reports/balance-sheet", get(accounting::balance_sheet))
        .route("/reports/income-statement", get(accounting::income_statement))
        .route("/expenses", post(expenses::create).get(expenses::list))
        .route("/expenses/summary", get(expenses::summary))
        .route("/invoices", post(invoices::create).get(invoices::list))
        .route("/invoices/:id", get(invoices::detail))
        .route("/invoices/:id/payments", post(invoices::add_payment))
        .route("/supplier-bills", post(supplier_bills::create).get(supplier_bills::list))
        .route("/supplier-bills/:id", get(supplier_bills::detail))
        .route("/supplier-bills/:id/payments", post(supplier_bills::add_payment))
        .route("/shifts", get(shifts::all))
        .route("/shifts/:id", get(shifts::detail))
        .route("/till/sessions", get(till::all))
        .route("/till/sessions/:id", get(till::detail))
        .route("/till/sessions/:id/force-close", post(till::force_close))
        .route("/reports/range", get(reports::range))
        .route("/reports/export/sales.csv", get(reports::sales_csv))
        .route("/reports/export/inventory.csv", get(reports::inventory_csv))
        .route_layer(guard(Role::Cashier));

    // Users and audit. Open to every signed-in user; only the super admin console is separate.
    let admin = Router::new()
        .route("/users", post(auth::create_user).get(auth::list_users))
        .route("/users/:id/deactivate", post(auth::deactivate_user))
        .route("/users/:id/activate", post(auth::activate_user))
        .route("/users/:id/branch", post(auth::set_branch))
        .route("/users/:id/password", post(auth::reset_password))
        .route("/audit", get(audit::list))
        .route_layer(guard(Role::Cashier));

    let mut public = Router::new()
        .route("/login", post(auth::login))
        .route("/password/forgot", post(password_reset::forgot))
        .route("/password/reset", post(password_reset::reset));
    // The recovery token belongs to the operator's own business. Other clients are reset from the owner console.
    if business == platform::MAIN {
        public = public.route("/admin/recovery", post(auth::recover_admin_password));
    }
    public
        .merge(staff)
        .merge(manager)
        .merge(admin)
        .layer(from_fn(idempotency::capture))
        .layer(axum::Extension(Business(business.to_string())))
        .with_state(pool)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        let url = std::env::var("MIGRATE_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .map_err(|_| {
                anyhow::anyhow!("set MIGRATE_DATABASE_URL (or DATABASE_URL) for `erp migrate`")
            })?;
        db::migrate_only(&url).await?;
        platform::migrate_all(&url, std::env::var("APP_DATABASE_URL").ok().as_deref()).await?;
        println!("migrations are up to date");
        if let Ok(app) = std::env::var("APP_DATABASE_URL") {
            dbtools::grant(&url, &app).await?;
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("check") {
        let url = std::env::var("APP_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .map_err(|_| anyhow::anyhow!("set APP_DATABASE_URL or DATABASE_URL"))?;
        if !dbtools::check(&url).await? {
            std::process::exit(1);
        }
        return Ok(());
    }
    let default_url = "postgres://erp:erp@localhost/erp";
    let url = std::env::var("APP_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| default_url.into());
    if url == default_url {
        eprintln!("warning: using the built-in development DATABASE_URL (erp:erp); set DATABASE_URL to a real, strong credential");
    }
    // A transaction-mode pooler hands one server connection to different clients, which breaks schema separation.
    if url.contains(":6543") {
        anyhow::bail!("use a direct or session-mode database connection, not the transaction pooler (port 6543)");
    }
    let control = db::client_pool(&url, "platform").await?;
    let main_db = db::connect(&url, None).await?;
    auth::init_dummy_hash();
    auth::bootstrap_admin(&main_db).await?;
    platform::bootstrap_owner(&control)
        .await
        .map_err(|e| anyhow::anyhow!("cannot read platform tables (run `erp migrate` first): {e}"))?;

    let owner_url = std::env::var("MIGRATE_DATABASE_URL").ok().or_else(|| {
        std::env::var("APP_DATABASE_URL").is_err().then(|| url.clone())
    });
    let state = std::sync::Arc::new(platform::Platform {
        control: control.clone(),
        app_url: url.clone(),
        owner_url,
        routers: Default::default(),
        build: business_router,
    });
    let app = Router::new()
        .route("/", get(security::page))
        .route("/platform", get(security::page))
        .route("/health", get(health))
        .route("/ready", get(ready).with_state(main_db.clone()))
        .merge(platform::routes())
        .fallback(platform::dispatch)
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(from_fn(limits::guard))
        .layer(from_fn(security::headers))
        // Smaller page and lists on slow connections.
        .layer(tower_http::compression::CompressionLayer::new())
        .with_state(state);

    // Expired sessions are useless; delete them hourly so the tables stay small.
    tokio::spawn(async move {
        loop {
            platform::cleanup(&control, idle_secs()).await;
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    // Vercel assigns a per-instance PORT; BIND remains available for local/container deployments.
    let addr = std::env::var("BIND")
        .or_else(|_| std::env::var("PORT").map(|port| format!("0.0.0.0:{port}")))
        .unwrap_or_else(|_| "0.0.0.0:3000".into());
    let listener = listen(&addr).await?;
    println!("ERP listening on http://{addr}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}
