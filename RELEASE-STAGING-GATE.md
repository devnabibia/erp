# Nabibia One pre-release staging gate

This checklist is mandatory before PR #56 is merged or the Render production service is updated. A green CI run is necessary, but it is not a substitute for testing against a restored copy of the real database.

## Safety rules

- Do not point staging at the production database.
- Do not run migrations manually against production as part of this checklist.
- Keep the production Render service on `master` until every gate below is signed off.
- Preserve the original backup unchanged. Restore into a separate staging Supabase project/database.
- Use separate staging credentials for the migration owner, `erp_app`, and `platform_app`. Never use a database-owner URL as the runtime URL.
- Do not create a second real customer tenant until all tenant-owned API routes and background jobs have been reviewed and tested.

## 1. Prepare an isolated staging copy

1. Take a fresh Supabase backup/export using the supported Supabase backup process.
2. Create a separate staging database/project in the same region where practical.
3. Restore the backup into staging and record the backup timestamp and restore result.
4. Keep production secrets out of staging. Generate separate staging database passwords, API keys, and platform bootstrap credentials.
5. Configure staging with:
   - `MIGRATE_DATABASE_URL`: staging schema-owner connection.
   - `APP_DATABASE_URL`: staging restricted `erp_app` connection.
   - `PLATFORM_DATABASE_URL`: staging restricted `platform_app` connection.
   - staging-only `PLATFORM_BOOTSTRAP_USERNAME` and `PLATFORM_BOOTSTRAP_PASSWORD`.

## 2. Apply and verify migrations in staging

Run the same release startup/migration path used by the Render service, against staging only. The Render start script requires the migration-owner and restricted runtime URLs and runs migrations before starting the ERP API.

After migrations, verify:

- All migrations through `0037_reject_tenant_mismatch.sql` are recorded as applied.
- Existing business, user, branch, product, supplier, customer, sales, stock, shift, till, invoice, supplier-bill, and ledger row counts are compared with the restored pre-migration snapshot.
- No previously populated tenant-owned row has a null `business_id`.
- Historical cash sessions and shifts with ambiguous or null branch assignments remain visible to the original business administrators and are not silently assigned to another branch.
- Existing users can sign in and retain their original role and branch access.
- Existing sales, stock balances, purchase orders, invoices, supplier bills, and financial reports reconcile with the pre-migration snapshot.

Any unexplained row-count or financial difference is a release blocker.

## 3. Verify tenant isolation

Use disposable test tenants and test identities in staging. Do not use a real customer's data.

- Verify reads and writes for products, branches, customers, suppliers, inventory, sales, purchase orders, cash sessions, shifts, invoices, supplier bills, audit records, and ledger accounts are scoped to the authenticated business.
- Verify a request cannot attach another tenant's product, branch, customer, supplier, user, or ledger account to a record.
- Verify the database rejects explicitly mismatched `business_id` values.
- Verify dependent records derive their tenant from the authoritative parent row.
- Verify a suspended or closed business cannot continue using an already-issued ERP session; reactivation restores access without changing its data.
- Verify the ERP runtime role cannot read the `platform` schema and the platform role cannot read business operational or financial tables.
- Verify Super Admin identities and sessions exist only in the separate `platform` schema.

The CI checks for the current branch must remain green after any fixes.

## 4. Verify platform control-plane operations

Against staging only:

- Bootstrap the first Super Admin using staging-only secrets.
- Confirm invalid credentials are throttled and valid login works.
- Confirm the platform dashboard, business directory, status changes, and append-only audit history work.
- Confirm suspension and reactivation are audited and affect existing ERP sessions.
- Confirm logout revokes the platform session.
- Confirm the platform service is deployed separately from the ERP API and uses only `platform_app`.

Business provisioning is not yet enabled. Do not manually insert customer businesses or owner accounts as a workaround.

## 5. Additional launch gates

- Implement and test safe business + first-owner provisioning before accepting customer signups.
- Review every tenant-owned API route and background job for tenant scoping.
- Run progressive load tests (including the intended concurrent-client target) on isolated staging; do not infer production capacity from compilation or smoke tests.
- Confirm monitoring, backup retention, and an operator recovery procedure.

## 6. Release decision

Merge and production deployment remain blocked until all of the following are true:

- [ ] Latest PR head has green CI checks.
- [ ] Staging restore completed and is documented.
- [ ] Migrations applied successfully in staging.
- [ ] Existing-data counts and financial reconciliations pass.
- [ ] Tenant isolation tests pass at API and database layers.
- [ ] Restricted database-role checks pass.
- [ ] Platform control-plane tests pass in staging.
- [ ] Business provisioning and first-owner onboarding are implemented and tested.
- [ ] Load and operational-readiness tests pass.
- [ ] Rollback/recovery procedure has been rehearsed on staging.
- [ ] Production backup and maintenance window are confirmed.

If any check fails, stop, preserve logs, fix the branch, and repeat the staging gate. Do not merge or deploy to bypass a failed check.

## Current state

- Branch: `feature/official-user-roles`
- PR: #56 (open; not merged)
- Latest branch commit: `4d31237029b602972555ce05772971a8e0e4dd06`
- CI: Rust CI passed for the latest branch commit (GitHub Actions run `51836337568`, completed successfully).
- Production database: latest verified migration is version 26; versions 27–37 have not been applied.
- Staging restore and real-data migration validation: not yet performed; a recent production backup/export is required.
- Platform control plane: code and CI tests exist, but separate Render deployment is not complete.
- Business provisioning and first-owner onboarding: not implemented.
- Load testing at the intended concurrency target: not performed.
- Production Render service: remains on `master`, Free plan, auto-deploy enabled; no production migration or deployment has been performed.
