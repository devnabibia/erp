use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

pub type Db = PgPool;

/// Set SKIP_MIGRATIONS=true when the schema has already been provisioned externally.
fn migrations_skipped() -> bool {
    std::env::var("SKIP_MIGRATIONS")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// SQL expression for "now" as UTC text (same expression the schema uses for column defaults).
pub const NOW: &str = "to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')";
/// SQL expression for today's date (UTC) as text, to compare with LEFT(created_at, 10).
pub const TODAY: &str = "to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD')";

/// DB_MAX_CONNECTIONS sets the app pool size. The default of 1 suits small hosted pool limits (e.g. Supabase).
fn max_connections() -> u32 {
    std::env::var("DB_MAX_CONNECTIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(1)
}

/// Creates the application pool and pins every connection to the isolated ERP schema.
/// Supabase's pooler does not reliably apply URL search_path options, so set it on connect.
fn app_pool() -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(max_connections())
        .acquire_timeout(std::time::Duration::from_secs(8))
        .idle_timeout(Some(std::time::Duration::from_secs(30)))
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SET search_path TO erp").execute(conn).await?;
                Ok(())
            })
        })
}

/// Creates the `erp` schema if needed, then applies pending migrations inside it.
/// Every migration path goes through here so tables always land where the app looks for them.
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
    if !migrations_skipped() {
        migrate_in_erp(&pool).await?;
    }
    pool.close().await;
    Ok(())
}

/// With MIGRATE_DATABASE_URL set, migrations run as that (owner) role and the app itself runs as the
/// restricted DATABASE_URL role, which cannot alter tables or remove the audit-log triggers.
pub async fn connect(url: &str, migrate_url: Option<&str>) -> anyhow::Result<Db> {
    if let Some(m) = migrate_url {
        let owner = app_pool().connect(m).await?;
        if !migrations_skipped() {
            migrate_in_erp(&owner).await?;
        }
        owner.close().await;
    }

    let pool = app_pool().connect(url).await?;
    if migrate_url.is_none() && !migrations_skipped() {
        migrate_in_erp(&pool).await?;
    }
    Ok(pool)
}
