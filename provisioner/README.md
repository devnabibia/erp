# Nabibia customer provisioning control plane (Phase 1A)

This is a separate operator-only service, not part of the shop ERP API. It stores customer installation metadata and lifecycle audit events. It does **not** connect to, migrate, or read the live Nabibia One ERP database.

## Required isolation

- Use a dedicated PostgreSQL database for `CONTROL_DATABASE_URL`; never point it at the ERP production database.
- Use a dedicated Render web service with this directory as its root directory.
- Set `PROVISIONER_OPERATOR_KEY` to a random secret of at least 32 characters. Do not reuse an ERP password, Resend key, or database credential.
- Keep this service private to operators. The bearer key is a bootstrap gate, not a substitute for network restrictions, key rotation, or an operator identity provider.
- Never store customer database passwords or API keys here. `database_ref` and `deployment_ref` are opaque references only.

## Build and run

From this directory:

```sh
cargo build --release
CONTROL_DATABASE_URL=postgres://... PROVISIONER_OPERATOR_KEY=... cargo run --release
```

The service applies its own SQLx migrations to its dedicated control-plane database. The ERP database is not touched.

## Render configuration

The repository root contains `render.yaml` for a separate free-tier service in Singapore. It deliberately disables automatic deployment and requires two manually supplied secrets:

- `CONTROL_DATABASE_URL`: connection string for a dedicated control-plane PostgreSQL database.
- `PROVISIONER_OPERATOR_KEY`: random secret of at least 32 characters.

Do not use the existing `nabibia-one` ERP database URL here. Create a separate Supabase project/database first, then configure these values in the new Render service. The `/ready` health check verifies database connectivity; `/health` only verifies process liveness.

## Initial API

All tenant-management endpoints require `Authorization: Bearer <PROVISIONER_OPERATOR_KEY>`.

- `GET /health` — process liveness.
- `GET /ready` — database readiness.
- `POST /tenants` — reserve a customer record. Body: `business_name`, `slug`, `request_key` (unique idempotency key of at least 16 characters), optional `plan_code`. Repeating the same request key returns the existing record.
- `GET /tenants` — list up to 500 records.
- `GET /tenants/:id` — read one record.
- `POST /tenants/:id/transition` — audited lifecycle transition. Body: `to_state`, `note`.
- `GET /provisioning/readiness` — operator-only boolean checklist showing whether provider configuration names are present. It never returns secret values.

Allowed lifecycle transitions are explicit in the service. Tenant activation is deliberately blocked until a verified infrastructure provisioning workflow is implemented. The service will not let an operator mark a tenant active just by changing metadata. Reusing an idempotency request key with different tenant details is rejected.

## Deliberate Phase 1A limits

This first slice is a customer registry and lifecycle ledger only. It does not yet create Supabase databases, Render services, secrets, administrator accounts, backups, or customer exports. Those adapters and their failure/retry/cleanup tests are the next milestone. The provider credentials above are not yet wired to create resources; setting them alone does not provision customers. Do not deploy until a separate control-plane database and private operator access are configured.
