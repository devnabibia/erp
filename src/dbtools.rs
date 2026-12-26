//! Database housekeeping: permissions after `erp migrate`, and `erp check`.
use sqlx::{Connection, PgConnection};

/// The same file an operator could run by hand with psql, so there is one list of permissions.
const ROLES_SQL: &str = include_str!("../scripts/db-roles.sql");

/// Turns a driver error into something a person can act on. Never prints the URL, which holds the password.
pub fn explain(e: &sqlx::Error) -> String {
    let code = e.as_database_error().and_then(|d| d.code()).map(|c| c.into_owned());
    let hint = match (code.as_deref(), e) {
        (Some("28P01" | "28000"), _) => "wrong username or password in the database URL",
        (Some("3D000"), _) => "that database does not exist",
        (Some("53300"), _) => "too many connections: lower DB_MAX_CONNECTIONS",
        (Some("42501"), _) => "permission denied: run `erp migrate` with APP_DATABASE_URL set",
        (_, sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut) => {
            "cannot reach the database: check the host, port and that it is running"
        }
        (_, sqlx::Error::Tls(_)) => "secure connection failed: check sslmode in the database URL",
        (_, sqlx::Error::Configuration(_)) => {
            "the database URL is not valid (special characters in the password must be percent-encoded)"
        }
        _ => "database error",
    };
    format!("{hint} ({e})")
}

async fn current_user(url: &str) -> anyhow::Result<String> {
    let mut c = PgConnection::connect(url)
        .await
        .map_err(|e| anyhow::anyhow!("APP_DATABASE_URL: {}", explain(&e)))?;
    let user = sqlx::query_scalar("SELECT current_user::text").fetch_one(&mut c).await?;
    c.close().await?;
    Ok(user)
}

fn quote(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

/// Gives the restricted app role its permissions. Does nothing when the app and owner are the same role.
pub async fn grant(owner_url: &str, app_url: &str) -> anyhow::Result<()> {
    grant_schema(owner_url, app_url, "erp").await
}

/// The platform tables: the app may use them, but its audit trail is append-only.
pub async fn grant_platform(owner_url: &str, app_url: &str) -> anyhow::Result<()> {
    let app = quote(&current_user(app_url).await?);
    let mut c = PgConnection::connect(owner_url).await?;
    let owner: String = sqlx::query_scalar("SELECT current_user::text").fetch_one(&mut c).await?;
    if app != quote(&owner) {
        sqlx::raw_sql(&format!(
            "GRANT USAGE ON SCHEMA platform TO {app}; \
             GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA platform TO {app}; \
             GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO {app}; \
             REVOKE UPDATE, DELETE ON platform.audit FROM {app};"
        ))
        .execute(&mut c)
        .await?;
    }
    Ok(())
}

pub async fn grant_schema(owner_url: &str, app_url: &str, schema: &str) -> anyhow::Result<()> {
    let app = current_user(app_url).await?;
    let mut c = PgConnection::connect(owner_url).await?;
    let owner: String = sqlx::query_scalar("SELECT current_user::text").fetch_one(&mut c).await?;
    if app != owner {
        let sql = ROLES_SQL
            .replace("SCHEMA erp", &format!("SCHEMA {schema}"))
            .replace("erp.", &format!("{schema}."))
            .replace(":\"app\"", &quote(&app))
            .replace(":\"owner\"", &quote(&owner));
        let mut tx = c.begin().await?;
        sqlx::raw_sql(&sql).execute(&mut *tx).await?;
        tx.commit().await?;
        println!("permissions updated for {app}");
    }
    Ok(())
}

fn report(ok: bool, good: &str, bad: &str) -> bool {
    println!("{} {}", if ok { "OK  " } else { "FAIL" }, if ok { good } else { bad });
    ok
}

/// Read-only health report. Returns false if anything needs attention.
pub async fn check(url: &str) -> anyhow::Result<bool> {
    let mut c = match PgConnection::connect(url).await {
        Ok(c) => c,
        Err(e) => {
            report(false, "", &explain(&e));
            return Ok(false);
        }
    };
    report(true, "connected", "");

    let wanted = sqlx::migrate!("./migrations")
        .iter()
        .map(|m| m.version)
        .max()
        .unwrap_or(0);
    // Judged by the newest objects, because the app role may not read the migration table.
    let current: bool = sqlx::query_scalar(
        "SELECT to_regclass('erp.stock_balances') IS NOT NULL AND to_regclass('erp.idempotency_keys') IS NOT NULL",
    )
    .fetch_one(&mut c)
    .await
    .unwrap_or(false);
    if !report(current, &format!("tables are present (version {wanted})"), "tables are missing or out of date: run `erp migrate`") {
        return Ok(false);
    }

    let denied: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace \
         WHERE n.nspname='erp' AND c.relkind='r' AND c.relname<>'_sqlx_migrations' \
         AND NOT has_table_privilege(c.oid,'SELECT') ORDER BY 1",
    )
    .fetch_all(&mut c)
    .await?;
    if !report(
        denied.is_empty(),
        "permissions",
        &format!("no access to {}: run `erp migrate` with APP_DATABASE_URL set", denied.join(", ")),
    ) {
        return Ok(false);
    }

    let stock: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT product_id,branch_id,sum(qty) q FROM erp.stock_movements GROUP BY 1,2) l \
         FULL JOIN erp.stock_balances b USING (product_id,branch_id) WHERE COALESCE(l.q,0) <> COALESCE(b.qty,0)",
    )
    .fetch_one(&mut c)
    .await?;
    let journals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT journal_entry_id FROM erp.journal_lines GROUP BY journal_entry_id \
         HAVING sum(debit_cents) <> sum(credit_cents)) x",
    )
    .fetch_one(&mut c)
    .await?;
    let a = report(stock == 0, "stock totals match history", &format!("{stock} stock totals differ from history"));
    let b = report(journals == 0, "accounts balance", &format!("{journals} journal entries do not balance"));
    Ok(a && b)
}
