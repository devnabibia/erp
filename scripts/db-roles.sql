-- Least-privilege database roles. Run as the schema OWNER (the role in MIGRATE_DATABASE_URL), after `erp migrate`.
-- Safe to re-run after upgrades; default privileges cover new tables and sequences created by this owner.
--   psql -v app=erp_app -v owner=postgres -f scripts/db-roles.sql "$MIGRATE_DATABASE_URL"
-- The ERP lives in the private "erp" schema (not public). The app can read/write business data but cannot
-- alter the schema, disable audit protections, or change migration bookkeeping.
GRANT USAGE ON SCHEMA erp TO :"app";
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA erp TO :"app";
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA erp TO :"app";
ALTER DEFAULT PRIVILEGES FOR ROLE :"owner" IN SCHEMA erp GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO :"app";
ALTER DEFAULT PRIVILEGES FOR ROLE :"owner" IN SCHEMA erp GRANT USAGE, SELECT ON SEQUENCES TO :"app";

-- Defence in depth: audit entries are append-only and migration bookkeeping belongs to the schema owner.
REVOKE UPDATE, DELETE, TRUNCATE ON erp.audit_log FROM :"app";
REVOKE ALL ON erp._sqlx_migrations FROM :"app";

-- Optional read-only backup role (create once as a superuser):
--   CREATE ROLE erp_backup LOGIN PASSWORD '...';
--   GRANT CONNECT ON DATABASE postgres TO erp_backup;
--   GRANT USAGE ON SCHEMA erp TO erp_backup;
--   GRANT SELECT ON ALL TABLES IN SCHEMA erp TO erp_backup;
--   GRANT pg_read_all_data TO erp_backup; -- includes migration metadata
-- Keep backup credentials separate from the running application.

-- Stock balances are maintained only by the trigger on stock_movements.
REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON erp.stock_balances FROM :"app";

-- Platform owner and client list. The platform audit trail is append-only.
GRANT USAGE ON SCHEMA platform TO :"app";
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA platform TO :"app";
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO :"app";
REVOKE UPDATE, DELETE, TRUNCATE ON platform.audit FROM :"app";
