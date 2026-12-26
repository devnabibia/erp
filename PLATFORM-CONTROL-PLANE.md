# Nabibia One platform control plane

This is a separate service from the business ERP API. It uses the dedicated `platform` identity schema and a separate PostgreSQL role. Never set `PLATFORM_DATABASE_URL` to `APP_DATABASE_URL`, `erp_app`, or the database owner.

## Database setup

1. As a PostgreSQL administrator, create a dedicated login role with a unique strong password:

   ```sql
   CREATE ROLE platform_app LOGIN PASSWORD '<unique-strong-password>';
   ```

2. As the schema owner, apply the grants:

   ```sh
   psql "$MIGRATE_DATABASE_URL" -v ON_ERROR_STOP=1 -f scripts/platform-db-roles.sql
   ```

The platform role can manage platform administrators and sessions, append platform audit events, read the business directory, and change only a business status. It cannot access business users, sales, inventory, or financial records. The ERP runtime role cannot access the `platform` schema.

## Separate Render service

Create a new Web Service from the same repository and feature branch after the release is approved.

- Runtime: Docker
- Dockerfile path: `Dockerfile.platform`
- Health check path: `/health`
- Plan: Free for initial validation

Environment variables:

- `PLATFORM_DATABASE_URL`: connection string for the dedicated `platform_app` role.
- `PLATFORM_BOOTSTRAP_USERNAME`: initial Super Admin username; used only when no platform admin exists.
- `PLATFORM_BOOTSTRAP_PASSWORD`: initial password, 16-128 characters; used only when no platform admin exists.
- `PORT`: supplied by Render.

Keep the bootstrap password private. After the first admin is created, changing or removing the bootstrap variables does not change that account's password. Rotate the password through a future platform-admin credential workflow.

## API currently implemented

- `GET /health`
- `POST /platform/login`
- `GET /platform/me` (bearer token)
- `GET /platform/businesses` (bearer token)
- `GET /platform/audit` (bearer token; latest 100 append-only platform events)
- `PATCH /platform/businesses/:id/status` with `{"status":"active"}`, `{"status":"suspended"}`, or `{"status":"closed"}` (bearer token)

Business status changes are recorded in `platform.audit_events`. Suspended or closed businesses are denied new authenticated ERP requests. Dependent ERP records derive their tenant from an authoritative parent; an explicitly mismatched business ID is rejected by the database.

## Current limits

This is the first isolated control-plane API slice, not the finished Super Admin console. It does not yet provision new businesses, seed their initial owner/branch/chart of accounts, provide password rotation or session-revocation UI. Audit history is now available to Super Admins. Keep tenant provisioning disabled and do not deploy this service to production until the dedicated-role CI checks and staging validation pass.
