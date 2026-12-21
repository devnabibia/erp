-- Least-privilege database roles. Run as the schema OWNER (the role in MIGRATE_DATABASE_URL), after `erp migrate`.
-- Safe to re-run (do it after upgrades that add tables, though default privileges already cover new ones):
--   psql -v app=erp_app -v owner=erp_owner -f scripts/db-roles.sql "$MIGRATE_DATABASE_URL"
-- The app then runs as :app (DATABASE_URL). It can read and write data but cannot alter the schema, drop the
-- audit-log triggers, disable them, or bypass them, because all of those need table ownership or superuser rights.
GRANT USAGE ON SCHEMA public TO :"app";
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO :"app";
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO :"app";
ALTER DEFAULT PRIVILEGES FOR ROLE :"owner" IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO :"app";
ALTER DEFAULT PRIVILEGES FOR ROLE :"owner" IN SCHEMA public GRANT USAGE, SELECT ON SEQUENCES TO :"app";
-- Defence in depth on top of the triggers: the audit log is insert + read only, and migration bookkeeping is the owner's.
REVOKE UPDATE, DELETE, TRUNCATE ON audit_log FROM :"app";
REVOKE ALL ON _sqlx_migrations FROM :"app";

-- Optional, recommended: a read-only role for backups (scripts/backup.sh, integrity checks). Create it once as a superuser:
--   CREATE ROLE erp_backup LOGIN PASSWORD '...';  GRANT pg_read_all_data TO erp_backup;      (PostgreSQL 14+)
-- It can read everything, including _sqlx_migrations, but cannot change anything.
