> **Update:** the app now uses one schema per client in a shared database (see the README). The plan below describes the earlier separate-database approach.

# Tenant isolation and customer provisioning

## Current production boundary

The current application is **one business per database and deployment**. This is a deliberate safety boundary, not multi-tenancy. Do not add unrelated customer businesses to the existing production database. The current login model identifies a user inside one database; it does not carry a business/tenant identity.

The first customer-provisioning release should preserve this isolation model: one customer installation gets its own database and application deployment. A shared-database tenant model is a later, separate architecture change and must not be enabled by adding tenant columns alone.

## Recommended rollout

### Phase 0 — protect the existing installation

- Keep the existing production database and deployment as the Nabibia ERP installation.
- Take a verified backup before every schema or application release.
- Keep Vercel preview deployments away from the production database. A preview must use a separate database/schema and separate credentials.
- Run the app with a restricted runtime database role; use a separate owner role only for migrations.
- Do not create a customer database or deployment by copying production secrets or data.

### Phase 1 — customer provisioning control plane

Build a separate operator-only provisioning service. It must not be exposed through the shop ERP's normal admin role.

Each customer record should contain:
- immutable customer/tenant UUID;
- legal/business display name and unique URL slug;
- deployment identifier and database identifier (references only, never plaintext credentials);
- lifecycle state: requested, provisioning, active, suspended, failed, decommissioning;
- plan identifier, trial/renewal timestamps and billing status;
- created/updated timestamps and operator audit trail.

Provisioning workflow:
1. Validate and reserve the business slug.
2. Create a dedicated database and owner/runtime/backup roles.
3. Generate credentials in a secret manager; store only secret references in the control plane.
4. Deploy the ERP with customer-specific environment variables and a unique deployment URL.
5. Run migrations as the owner role, then start the application using the restricted runtime role.
6. Run health, login, schema, and data-isolation smoke tests.
7. Create the first administrator through a one-time, expiring setup link; never return a generated password in logs or API responses.
8. Mark active only after every check succeeds. On failure, mark failed and clean up only resources created by that provisioning attempt.
9. Record every state transition and operator action.

Provisioning must be idempotent: retries for the same customer request must resume or safely reconcile the existing operation rather than create duplicate databases or deployments.

### Phase 2 — customer lifecycle

- Suspend access without deleting business data.
- Support plan changes and renewal state independently from shop staff roles.
- Decommission only after explicit approval, export/backup, retention checks, and a cooling-off period.
- Provide customer data export and a documented restore procedure.
- Keep billing/payment credentials outside the ERP database and never log them.

### Phase 3 — optional shared-database tenancy (not approved for production)

A future shared-database architecture requires a complete tenant-boundary audit before any migration is enabled. Every request must resolve a tenant from a trusted server-side session/claim, never from a caller-supplied `tenant_id`, query parameter, or request body.

Required safeguards:
- Add tenant identity to the authenticated principal and enforce it centrally.
- Add tenant ownership to every business-owned row and enforce it in every read, write, join, aggregate, export, background task and lock query.
- Use composite foreign keys and unique constraints that include tenant identity.
- Add PostgreSQL row-level security with a transaction-scoped tenant context as defence in depth; ensure pooled connections cannot leak tenant context between requests.
- Keep platform operator identity and shop-level admin identity separate.
- Test cross-tenant access denial for every endpoint, including IDOR attempts, reports, CSV exports, barcode lookups, background cleanup and nested resources.
- Use synthetic tenants A and B with deliberately overlapping IDs and prove that no read or mutation crosses the boundary.
- Deploy behind a feature flag to an isolated staging database first. Production must remain single-tenant until all tests and an independent review pass.

## Data ownership inventory (current schema)

The following tables are business data or security state and must be accounted for before any shared-database tenant release:

| Area | Tables | Tenant treatment |
|---|---|---|
| Identity and sessions | users, sessions, MFA state/recovery codes | Users belong to one business; sessions inherit that business. Platform operators are separate identities. |
| Catalogue and contacts | products, customers, suppliers | Business-owned; SKU/barcode uniqueness is scoped to a business. |
| Inventory | stock_movements, branches, stock_transfers | Business-owned; branch and product references must be tenant-consistent. |
| Sales and returns | sales, sale_lines, sale_returns, sale_return_lines | Business-owned; all linked customer, user, product, sale and branch references must share tenant. |
| Purchasing | purchase_orders, purchase_order_lines | Business-owned; supplier/product references must share tenant. |
| Cash operations | shifts, till_sessions, till_movements | Business-owned; staff, sales and sessions must share tenant. |
| Finance | expenses, invoices, invoice_payments, supplier_bills, supplier_bill_payments | Business-owned; references must share tenant. |
| Security/audit | audit_log, login_throttle, MFA recovery data | Partition or scope by business where applicable; avoid cross-business username/IP leakage. |
| Migration metadata | _sqlx_migrations | Installation-level metadata, not tenant business data. |

The exact table list must be reconciled against every migration before implementation; the list above is an architectural inventory, not proof that all current SQL queries are tenant-safe.

## Release gates

A tenant/provisioning change is not ready to merge or deploy until:
- migrations are additive, reversible by restore, and tested against a copy of production data;
- no production data is deleted, reassigned, or made visible to another customer;
- all SQL paths and background tasks are covered by isolation tests;
- preview and production use separate database credentials and targets;
- backups and a restore drill are verified;
- deployment rollback and failed-provisioning cleanup are tested;
- operator actions and tenant lifecycle changes are auditable.

## Immediate next engineering task

Implement the Phase 1 provisioning control plane as a separate service and infrastructure workflow. Do not modify the live ERP authentication or business tables as a shortcut. The existing ERP remains one business per database until a complete isolation implementation is reviewed and tested.
