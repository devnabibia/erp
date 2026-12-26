# Nabibia One

**Putting this on the internet? Read [GOING-LIVE.md](GOING-LIVE.md) first**: HTTPS proxy, database roles, backups, and what is and isn't protected.

Nabibia One is a shop-management system built with Rust, Axum, SQLx and PostgreSQL. It includes point of sale, branch-aware stock, purchasing, returns, staff shifts, cash tills, expenses, customer invoices, supplier bills, audit history and management reports.

**Deployment model:** one deployment serves several client businesses, each in its own PostgreSQL schema. See *Platform owner and clients* below.

    docker compose up -d                       # local Postgres (or use your own)
    DATABASE_URL=postgres://owner:pass@localhost/erp cargo run -- migrate
    ADMIN_PASSWORD='choose-one' cargo run      # http://0.0.0.0:3000

    APP_DATABASE_URL=postgres://erp_app:pass@host/db BIND=127.0.0.1:8080 cargo run

Configure `APP_DATABASE_URL` for the restricted runtime role, `DATABASE_URL` (or `MIGRATE_DATABASE_URL`) for the schema-owner migration command, and `BIND` for the listen address. `DB_MAX_CONNECTIONS` (default 10) sets the database pool size. For local development, the app falls back to `DATABASE_URL` if `APP_DATABASE_URL` is not set. Migrations are explicit: run `erp migrate` as the schema owner before starting a release; the server does not migrate on startup. Use the stable Rust toolchain; CI verifies formatting, compilation, tests, PostgreSQL migrations and the production image.

Open http://localhost:3000 for the web UI (embedded in the binary from `web/index.html`, no separate frontend build step). The interface includes Overview, POS, Transactions, Stock, Branches, Purchasing, Returns, Till, Shifts, Expenses, Invoices, Supplier Bills, Contacts, Reports, Users, Audit and Account. Tabs and actions depend on the signed-in role.

Cashiers can sell (including credit sales and discounts), pay cash out of their till, manage their own shifts and tills, and view all receipts. Managers can manage catalogue, purchasing, stock, branches, expenses, invoices, supplier bills and reports. Admins can manage users, password resets and audit history.

Money is integer cents everywhere. Stock is an append-only ledger (`stock_movements`);
on-hand = SUM(qty). Purchases, sales, returns and adjustments all write to it, inside transactions. Checkout snapshots each line's unit cost; returns reverse revenue/payment and COGS using that snapshot. Receiving a purchase order debits inventory and credits Goods received not invoiced (2050); the supplier bill moves that amount to accounts payable. Stock cost is a weighted average across branches. A return on a credit sale pays back anything paid beyond what is still owed (`refund_method`, default: the latest payment's method). Negative stock adjustments post inventory shrinkage expense; positive adjustments post inventory gains. Historical sale costs migrated from current product costs are estimates because original checkout costs were not retained.

| Module | Endpoints |
|---|---|
| Master data | `POST/GET /products`, `GET /products/:id`, `PATCH /products/:id` (manager), `GET /products/by-barcode/:code`, `POST/GET /customers`, `PATCH /customers/:id`, `GET /customers/:id/sales` (manager), `POST/GET /suppliers`, `PATCH /suppliers/:id` (manager) |
| POS | `POST /sales` (checkout; optional `branch_id`), `GET /sales` (manager), `GET /sales/mine`, `GET /sales/:id` (receipt), `GET /transactions` |
| Inventory | `GET /inventory` (combined total), `GET /inventory/low-stock?branch_id=`, `GET /inventory/movements` (manager), `POST /inventory/adjust` (manager; optional `branch_id`) |
| Branches | `GET/POST /branches`, `GET /branches/:id/stock`, `GET/POST /stock-transfers` (manager for create/transfer). Transfers write paired ledger entries atomically. |
| Purchasing | `POST/GET /purchase-orders`, `GET /purchase-orders/:id`, `POST /purchase-orders/:id/receive` (optional `branch_id`) |
| Returns (manager) | `POST/GET /sales/:id/returns`; returned stock goes back to the original sale branch and automatically reverses revenue/payment and historical COGS in the ledger |
| Shifts | Staff: `GET /shifts/current`, `GET /shifts/mine`, `POST /shifts/start`, `POST /shifts/end`; managers: `GET /shifts`, `GET /shifts/:id` |
| Till | `POST /till/open`, `GET /till/current`, `POST /till/movements`, `POST /till/close`, `GET /till/mine`; managers: `GET /till/sessions`, `GET /till/sessions/:id`, `POST /till/sessions/:id/force-close` |
| Expenses | `POST/GET /expenses`, `GET /expenses/summary` (manager) |
| Customer invoices | `POST/GET /invoices`, `GET /invoices/:id`, `POST /invoices/:id/payments` (manager) |
| Supplier bills | `POST/GET /supplier-bills`, `GET /supplier-bills/:id`, `POST /supplier-bills/:id/payments` (manager) |
| Audit (admin) | `GET /audit?from=&to=&action=&entity=&username=&before=&limit=` (newest first; paged with `next_before`) |
| Reports (manager) | `GET /reports/summary`, `GET /reports/range?from=&to=&branch_id=`, `GET /reports/export/sales.csv?from=&to=&branch_id=`, `GET /reports/export/inventory.csv?branch_id=` |

## Platform owner and clients

- Set `PLATFORM_OWNER_PASSWORD` once, start the app, and open `/platform` (username `owner`) to add, deactivate and reactivate clients.
- The existing business is client `main` (schema `erp`). Staff of other clients enter their business code when signing in; API clients send it as `X-Business`.
- Adding a client needs `MIGRATE_DATABASE_URL` on the running server. `erp migrate` upgrades every client.
- Use a direct or session-mode database connection. A transaction pooler breaks schema separation.
- All clients share one runtime database role, so separation relies on the application. Each active client can use up to `CLIENT_DB_MAX_CONNECTIONS` (default 3) connections.
- `erp check` covers only `main`. Admin recovery tokens apply only to `main`; reset other admins from `/platform`.

## Capacity

For 1,000 or more simultaneous clients:

- Set `DB_MAX_CONNECTIONS` to about 20-30, and keep instances x pool size within the database's connection limit.
- Behind a reverse proxy, set `TRUST_PROXY=1` and have the proxy overwrite `X-Real-IP`. Otherwise all users share one
  address, and a few wrong passwords block everyone.
- Raise file-descriptor and proxy connection limits (see `deploy/`).
- Retries are safe when the request carries the same `Idempotency-Key` header (the web UI does this).
- When overloaded the server answers `503` with `Retry-After`. After a `503` on a sale or payment, check whether it was
  recorded before sending it again.
- Measure with `tests/load.py` against a throwaway database.

Settings: `MAX_IN_FLIGHT`, `REQUEST_TIMEOUT_SECS`, `HASH_CONCURRENCY`, `REPORT_CONCURRENCY` (see `deploy/erp.env.example`).

## Database

```sh
erp migrate   # creates or updates tables, then sets the app role's permissions (needs APP_DATABASE_URL)
erp check     # says what is wrong, if anything
DATABASE_URL=<owner url> ./scripts/backup.sh   # backup with checksum (needs pg_dump)
```

First time only, create the restricted app role as the database owner:
`CREATE ROLE erp_app LOGIN PASSWORD 'choose-a-long-one';`

## Auth and roles

First run creates user `admin` (password from `ADMIN_PASSWORD`, or random and printed once if the variable is not set). Set a strong `ADMIN_PASSWORD` before the first production start; never commit it.
`POST /login` returns a bearer token (12h); send `Authorization: Bearer <token>`.
Tokens are stored hashed, passwords with Argon2, and each sale records the cashier (`user_id`).

| Role | Can do |
|---|---|
| cashier | `/me`, `/logout`, view products and branch stock, customers, ring up sales (including credit and discounts), view all sales and receipts, manage own shifts and till including cash out |
| manager | all cashier + manage products, suppliers, customers, branches, purchase orders/receiving, stock adjustments/transfers, returns, reports, expenses, customer invoices/payments, supplier bills/payments, and shop-wide shifts/tills |
| admin | all manager + `POST/GET /users`, activate/deactivate users, reset passwords, reset MFA, and search the audit log |

Two-factor authentication (authenticator app + recovery codes) is on the Account tab; see GOING-LIVE.md.

Everyone can change their own password (`POST /me/password`, ends all their sessions). The UI has Users (admin) and
Account tabs for this. An admin cannot deactivate their own account, so the system can't be locked out.

Example checkout (needs `-H "Authorization: Bearer $TOKEN"`):

    curl -H content-type:application/json -d '{"payment_method":"cash","lines":[{"product_id":1,"qty":2}]}' localhost:3000/sales

## Audit log

The Audit tab (admin only) is a searchable record of who did what and when, with filters for dates, action and user.
Recorded: sign-ins and failed sign-ins, product creation and each field changed (old -> new, so price changes are
visible), stock adjustments (before/after), purchase orders created and received, refunds, user creation / deactivation /
reactivation, password changes and resets (never the passwords themselves), and till open / cash in-out / close /
force-close.

- Each entry is written **in the same transaction** as the change, so there is never a change without its entry, nor an
  entry for something that failed.
- The table is **append-only**: a database trigger rejects UPDATE, DELETE and TRUNCATE, even from the app's own database
  role. (A table owner can still drop the trigger. Run the app as the restricted database role from `scripts/db-roles.sql`, which
  cannot; see GOING-LIVE.md. Ship the log to an external store if you need to guard against database administrators.)
- Not recorded: the sales themselves (the sales table is the record), edits to customers / suppliers, and sign-outs.
- Failed sign-ins record the username typed (cut to 100 characters, shown as plain text) and the address. The app rate-limits
  them (see GOING-LIVE.md); plan to archive old entries.

## Till (cash drawer)

On the Till tab a cashier opens a till with an opening float, records cash paid in or out (petty cash), and closes it by
counting the drawer. The system compares the count with what should be there and records **over / short**:

    expected cash = opening float + cash sales - cash refunds + paid in - paid out

Card and mobile sales are shown but are not in the drawer, and refunds of card sales don't reduce it. Managers see
every session with its variance and details. Each user can have one open till; sales and refunds made while it is open
are linked to it, and a sale can never land in a till after it has been counted (closing takes a lock; if the system is
too busy to close within 5 seconds it asks you to retry). By default selling without a till is allowed; set
`REQUIRE_TILL=1` to refuse sales (and cash refunds) when the user has no open till. A cash refund comes out of the till
of the person giving it, usually the manager. A manager can force-close someone else's open till (count + written reason; the cashier's name stays on the session and
"closed by" records the manager).

## Branches

The Branches tab lets managers create locations, inspect branch-level stock and transfer products between branches.
Transfers are atomic: the source deduction and destination addition are written together. Existing inventory is assigned
to Main Branch by the migration. POS checkout, purchase receiving, manual adjustments and returns are branch-aware.
The Stock screen and dashboard show branch-specific stock and low-stock alerts; the dashboard's sales and financial
headline figures remain consolidated across branches.

## Shifts, expenses and payables

Staff can clock in and out with notes. Managers can review shifts, record operating expenses, create customer invoices
from sales, record invoice payments, and track supplier bills and payments against purchase orders.

## Reports

The Reports tab (manager and up) has a date range (quick buttons for today / 7 / 30 days / this month), an optional
branch filter, headline figures, a net-revenue-by-day chart, breakdowns by payment method, cashier and product, and
CSV downloads of sales and current inventory. Days are UTC calendar days; sales count on the day sold and refunds on the day given, so a
refund can make a day negative. Product revenue is before discounts. CSVs open cleanly in Excel (UTF-8 BOM), and text
cells starting with `=`, `+`, `-` or `@` are prefixed with `'` so a customer named `=cmd...` cannot run as a formula.

## Contacts

The Contacts tab (manager and up) lists customers and suppliers with search, add and edit, and shows a
customer's purchase history. At the POS a cashier can attach an optional customer to a sale; the receipt names them.

## Barcodes

Products can have an optional, unique barcode (blank = none). At the POS counter, click the search box, scan
(or type) a barcode or SKU and press Enter: the item goes into the cart. If the text matches exactly one product
it is added too; unknown or ambiguous text is refused rather than guessed. Managers add barcodes when creating a
product or later via Stock > Edit product (`PATCH /products/:id`; send `barcode: ""` to remove one).
A USB scanner that types the code followed by Enter works as-is.

## Migrations

The schema lives in `migrations/NNNN_name.sql` and is embedded in the binary. Migrations are explicit: run
`erp migrate` with the schema-owner connection before starting a release. The web server does not run migrations
at startup. SQLx records applied versions in `_sqlx_migrations` and takes a lock so concurrent migration commands are safe.

- Change the schema by **adding** a new numbered file. Never edit one that has shipped: SQLx detects modified applied migrations.
- `0001_init.sql` can safely adopt a database created by an earlier version before migrations existed.
- Migrations only go forward; take a verified backup before upgrading production.

## Docker

    docker build -t erp-rs .
    docker run -p 3000:3000 -e DATABASE_URL=postgres://... -e ADMIN_PASSWORD=... erp-rs

The production image is built in CI on every pull request.

Concurrency: checkout, adjustments, returns and PO receiving lock the rows they depend on
(`SELECT ... FOR UPDATE`, products in id order), so simultaneous tills cannot oversell or double-receive.
Tested: 60 parallel checkouts against 46 in stock -> exactly 46 succeed.

A SQLite version (zero setup, single file) is kept in `erp-rs-sqlite.zip`.

Next major work: tenant isolation and per-business provisioning, Kenyan tax/eTIMS handling, bank reconciliation, automated backups and restore drills, Kenyan tax/eTIMS handling, multi-tenant provisioning, and optional offline-capable POS workflows.


## General ledger (manager)

The general ledger provides a starter chart of accounts and immutable, balanced journal posting. Amounts use integer cents. Operational journals are written in the same database transaction as their source event, with a unique source key to prevent duplicate postings.

- `GET /accounts` lists the chart of accounts; `POST /accounts` creates an account. Account types are `asset`, `liability`, `equity`, `income` and `expense`.
- `GET /journal-entries` lists posted entries; `GET /journal-entries/:id` returns the entry and its lines.
- `POST /journal-entries` posts a journal only when it has 2–100 valid lines and total debits equal total credits. Posted entries are not editable through the API.
- `GET /reports/trial-balance` returns debit, credit and natural-balance totals per account; `GET /reports/balance-sheet?as_of=YYYY-MM-DD` reports assets, liabilities, equity and current earnings as at a date; `GET /reports/income-statement?from=YYYY-MM-DD&to=YYYY-MM-DD` reports income, expenses and net profit/loss for an inclusive UTC date range.

The starter accounts include cash, bank, receivables, inventory, payables, owner equity, sales revenue, other income, cost of goods sold and operating expenses. They are templates, not a substitute for reviewing a business's actual chart of accounts.

Automatic posting currently covers sales (including cost of goods sold using the product's recorded unit cost), operating expenses, supplier bills and supplier-bill payments, and customer-invoice payments. Credit sales debit receivables; cash sales debit cash; card/mobile sales debit bank. Supplier-bill creation recognizes inventory and accounts payable; payments reduce the payable. Each operational posting is atomic with its source record and protected by a unique source identity. The balance sheet and income statement are management reports built from posted journals. Current earnings are shown separately in equity until a formal year-end close is implemented. Opening balances, full purchase/stock valuation policies, tax treatment, bank reconciliation, period close and statutory financial statement validation remain outstanding.


## Email password recovery

Users add a recovery email in **Account**. The sign-in page offers **Forgot password?** and sends a one-time reset link through Resend. Links expire after 30 minutes and are invalidated after use; completing a reset ends all active sessions for that user.

Configure `RESEND_API_KEY`, `RESEND_FROM_EMAIL=no-reply@nabibia.co.ke`, and `APP_BASE_URL` on the API service. Verify `nabibia.co.ke` in Resend before sending. The deployment start script runs pending database migrations before starting the API.
