use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool};

/// Settings for each new connection, sent together so that they cost one round trip rather than four.
fn session_setup(schema: &str) -> String {
    format!(
        "SET search_path TO {schema}; SET statement_timeout = '20s'; \
         SET lock_timeout = '10s'; SET idle_in_transaction_session_timeout = '30s'"
    )
}

/// Checks only connections that have sat unused, instead of adding a round trip to every query.
fn ping_if_idle(
    conn: &mut PgConnection,
    meta: sqlx::pool::PoolConnectionMetadata,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, sqlx::Error>> + Send + '_>> {
    Box::pin(async move { Ok(meta.idle_for.as_secs() < 30 || conn.ping().await.is_ok()) })
}

pub type Db = PgPool;

/// SQL expression for "now" as UTC text (same expression the schema uses for column defaults).
pub const NOW: &str = "to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')";

/// DB_MAX_CONNECTIONS sets the app pool size. The default is 10; raise it for busy sites,
/// keeping (instances x pool size) below what PostgreSQL or the hosted pooler allows.
fn max_connections() -> u32 {
    std::env::var("DB_MAX_CONNECTIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(10)
}

/// Creates the application pool and pins every connection to the isolated ERP schema.
/// Supabase's pooler does not reliably apply URL search_path options, so set it on connect.
fn app_pool() -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(max_connections())
        .acquire_timeout(std::time::Duration::from_secs(8))
        .idle_timeout(Some(std::time::Duration::from_secs(300)))
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SET search_path TO erp").execute(conn).await?;
                Ok(())
            })
        })
}

/// Creates the `erp` schema if needed, then applies pending migrations inside it.
/// Every migration path goes through here so tables always land where the app looks for them.
/// The migrations as they apply to a client schema: some of them name "erp" outright.
fn migrator_for(schema: &str) -> sqlx::migrate::Migrator {
    let mut m = sqlx::migrate!("./migrations");
    if schema != "erp" {
        let changed = m
            .migrations
            .iter()
            .map(|x| {
                let sql = x
                    .sql
                    .replace("erp.", &format!("{schema}."))
                    .replace("pg_catalog, erp", &format!("pg_catalog, {schema}"));
                sqlx::migrate::Migration::new(x.version, x.description.clone(), x.migration_type, sql.into(), x.no_tx)
            })
            .collect::<Vec<_>>();
        m.migrations = changed.into();
    }
    m
}

/// Creates and updates one client's schema. `schema` must already be validated.
pub async fn migrate_schema(url: &str, schema: &str) -> anyhow::Result<()> {
    let path = schema.to_string();
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let sql = format!("SET search_path TO {path}");
            Box::pin(async move {
                sqlx::query(&sql).execute(conn).await?;
                Ok(())
            })
        })
        .connect(url)
        .await?;
    sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {schema}")).execute(&pool).await?;
    migrator_for(schema).run(&pool).await?;
    pool.close().await;
    Ok(())
}

/// A small pool pinned to one schema, so a connection is never shared between clients.
/// Idle clients hold no connections.
pub async fn client_pool(url: &str, schema: &str) -> anyhow::Result<Db> {
    let main = schema == "erp";
    let per_client = std::env::var("CLIENT_DB_MAX_CONNECTIONS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(3);
    let path = schema.to_string();
    Ok(PgPoolOptions::new()
        .max_connections(if main { max_connections() } else { per_client })
        .acquire_timeout(std::time::Duration::from_secs(8))
        .idle_timeout(Some(std::time::Duration::from_secs(600)))
        .test_before_acquire(false)
        .before_acquire(ping_if_idle)
        .after_connect(move |conn, _| {
            let setup = session_setup(&path);
            Box::pin(async move {
                conn.execute(setup.as_str()).await?;
                Ok(())
            })
        })
        .connect_lazy(url)?)
}

async fn migrate_in_erp(pool: &PgPool) -> anyhow::Result<()> {
    // Check first: CREATE SCHEMA IF NOT EXISTS needs CREATE on the database even when the schema exists.
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'erp')")
            .fetch_one(pool)
            .await?;
    if !exists {
        // The lock stops instances that start together from racing to create it.
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('erp.create_schema'))")
            .execute(&mut *tx)
            .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS erp")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    sqlx::migrate!("./migrations").run(pool).await?;
    Ok(())
}

/// Connects and applies any pending migrations from ./migrations (embedded in the binary at compile time).
/// sqlx takes a lock while migrating, so several instances starting at once is safe.
/// `erp migrate`: apply pending migrations and exit (a deploy step; run it as the schema-owner role).
pub async fn migrate_only(url: &str) -> anyhow::Result<()> {
    let pool = app_pool().connect(url).await?;
    migrate_in_erp(&pool).await?;
    pool.close().await;
    Ok(())
}

/// Opens only the application connection pool. Database migrations are deliberately excluded
/// from server startup: run the explicit `erp migrate` command once as a deployment step.
pub async fn connect(url: &str, _migrate_url: Option<&str>) -> anyhow::Result<Db> {
    // Limits so that one stuck query or transaction cannot hold connections and row locks for ever.
    // Not applied to `erp migrate`, which may legitimately run for longer.
    let pool = app_pool()
        .test_before_acquire(false)
        .before_acquire(ping_if_idle)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                conn.execute(session_setup("erp").as_str()).await?;
                Ok(())
            })
        })
        .connect(url)
        .await
        .map_err(|e| anyhow::anyhow!("cannot start: {}", crate::dbtools::explain(&e)))?;
    Ok(pool)
}
