-- Run as a schema owner after migrations. Create platform_app separately as a LOGIN role.
-- Example (superuser): CREATE ROLE platform_app LOGIN PASSWORD '<strong-secret>';
-- Grant only the isolated control-plane capabilities required by the platform API.
GRANT USAGE ON SCHEMA platform, erp TO platform_app;
GRANT SELECT, INSERT, UPDATE, DELETE
  ON platform.admins, platform.sessions, platform.audit_events TO platform_app;
GRANT USAGE, SELECT
  ON ALL SEQUENCES IN SCHEMA platform TO platform_app;
GRANT SELECT ON erp.businesses TO platform_app;
GRANT UPDATE (status) ON erp.businesses TO platform_app;
REVOKE ALL ON SCHEMA platform FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA platform FROM PUBLIC;
REVOKE ALL ON ALL SEQUENCES IN SCHEMA platform FROM PUBLIC;
