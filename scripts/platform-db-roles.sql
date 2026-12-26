-- Run as a schema owner after migrations. Create platform_app separately as a LOGIN role.
-- Example (superuser): CREATE ROLE platform_app LOGIN PASSWORD '<strong-secret>';
-- This role is exclusively for the isolated platform service; never reuse erp_app.
GRANT USAGE ON SCHEMA platform, erp TO platform_app;
GRANT SELECT, INSERT, UPDATE
  ON platform.admins TO platform_app;
GRANT SELECT, INSERT, UPDATE, DELETE
  ON platform.sessions TO platform_app;
GRANT SELECT, INSERT
  ON platform.audit_events TO platform_app;
GRANT SELECT, INSERT, UPDATE, DELETE
  ON platform.login_failures TO platform_app;
GRANT USAGE, SELECT
  ON ALL SEQUENCES IN SCHEMA platform TO platform_app;
GRANT SELECT ON erp.businesses TO platform_app;
GRANT UPDATE (status) ON erp.businesses TO platform_app;
REVOKE ALL ON SCHEMA platform FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA platform FROM PUBLIC;
REVOKE ALL ON ALL SEQUENCES IN SCHEMA platform FROM PUBLIC;
