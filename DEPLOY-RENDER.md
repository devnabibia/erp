# Deploy Nabibia ERP on Render

This repository includes a Render Blueprint for a **free web service**. The database is deliberately external: the app requires PostgreSQL, while free web instances have ephemeral filesystems and must not store business data in a local SQLite/file database.

## Before deploying

1. Create a PostgreSQL database with a provider that supports your budget and retention needs.
2. Copy its connection string. Use the provider's SSL connection string (normally includes `sslmode=require`).
3. Keep the database private; do not commit the URL or password to GitHub.
4. Confirm the database provider's free-tier backup, storage, and expiry limits. Free database plans are not a production backup strategy.

## Deploy

1. In Render, choose **New → Blueprint** and connect this repository.
2. Render reads `render.yaml` and creates the `nabibia-erp` Docker web service.
3. Set `DATABASE_URL` to the PostgreSQL connection string.
4. Set `ADMIN_PASSWORD` to a unique password of at least 10 characters. Do not use a password from another service.
5. Apply the Blueprint and wait for the health check at `/health` to pass.
6. Open the service URL and sign in as `admin` using the configured initial password.
7. Change the password in Account, enrol an authenticator, then create individual staff accounts. Do not share the admin login.

The first application start applies pending migrations. For a hardened production setup, use a separate schema-owner connection for migrations and run the app with the restricted database role described in [GOING-LIVE.md](GOING-LIVE.md).

## Free-tier limitations

- A free Render web service may sleep when idle; the first request after sleep can be slow.
- The database is external and is not created by this Blueprint. Database free tiers can have storage, retention, and expiry restrictions.
- The default deployment is a **single business instance**. Do not put unrelated customer businesses in one shared database: tenant isolation is not implemented in this codebase.
- Before using this for live business operations, configure database backups, test a restore, enforce MFA for privileged roles, and review [GOING-LIVE.md](GOING-LIVE.md).

For a customer installation today, use a separate service and database per customer. A shared multi-tenant SaaS deployment requires tenant IDs and enforced tenant scoping across every table, query, background task, and report before it is safe.
