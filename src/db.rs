use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

pub type Db = PgPool;

/// Set SKIP_MIGRATIONS=true when the schema has already been provisioned externally.
fn migrations_skipped() -> bool {
    std::env::var("SKIP_MIGRATIONS").map(|v| v.eq_ignore_ascii_case("true")).unwrap_or(false)
}

/// SQL expression for "now" as UTC text (same expression the schema uses for column defaults).
pub const NOW: &str = "to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')";
/// SQL expression for today's date (UTC) as text, to compare with LEFT(created_at, 10).
pub const TODAY: &str = "to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD')";

/// Creates the application pool and pins every connection to the isolated ERP schema.
/// Supabase's pooler does not reliably apply URL search_path options, so set it on connect.
fn app_pool() -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(8))
        .idle_timeout(Some(std::time::Duration::from_secs(30)))
        .after_connect(|conn, _meta| Box::pin(async move {
            sqlx::query("SET search_path TO erp")
                .execute(conn)
                .await?;
            Ok(())
        }))
}

/// Connects and applies any pending migrations from ./migrations (embedded in the binary at compile time).
/// sqlx takes a lock while migrating, so several instances starting at once is safe.
/// `erp migrate`: apply pending migrations and exit (a deploy step; run it as the schema-owner role).
pub async fn migrate_only(url: &str) -> anyhow::Result<()> {
    let pool = PgPoolOptions::new().max_connections(1).connect(url).await?;
    if !migrations_skipped() {
        sqlx::migrate!("./migrations").run(&pool).await?;
    }
    pool.close().await;
    Ok(())
}

/// With MIGRATE_DATABASE_URL set, migrations run as that (owner) role and the app itself runs as the
/// restricted DATABASE_URL role, which cannot alter tables or remove the audit-log triggers.
pub async fn connect(url: &str, migrate_url: Option<&str>) -> anyhow::Result<Db> {
    if let Some(m) = migrate_url {
        let owner = PgPoolOptions::new().max_connections(1).connect(m).await?;
        if !migrations_skipped() {
            sqlx::migrate!("./migrations").run(&owner).await?;
        }
        owner.close().await;
    }

    let pool = app_pool().connect(url).await?;
    if migrate_url.is_none() && !migrations_skipped() {
        sqlx::migrate!("./migrations").run(&pool).await?;
    }
    Ok(pool)
}
