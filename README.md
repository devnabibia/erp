# erp-rs

**Putting this on the internet? Read [GOING-LIVE.md](GOING-LIVE.md) first**: HTTPS proxy, database roles, backups, and what is and isn't protected.

Rust ERP backend: **inventory, multi-warehouse transfers, purchasing, POS, customer invoices, supplier bills, payment tracking, expenses, staff shifts, returns and reports** with a built-in web UI. Axum + SQLx + PostgreSQL.

    docker compose up -d                       # local Postgres (or use your own)
    ADMIN_PASSWORD='choose-one' cargo run      # http://0.0.0.0:3000

    DATABASE_URL=postgres://user:pass@host/db BIND=127.0.0.1:8080 cargo run

Configure with `DATABASE_URL` and `BIND` (above). Default `DATABASE_URL` is `postgres://erp:erp@localhost/erp`. Tables are created on startup. Use a recent Rust toolchain (built and tested with 1.97).

Open http://localhost:3000 for the web UI (embedded in the binary from `web/index.html`, no build step):
POS counter, stock, dashboard, purchasing and returns. Tabs shown depend on your role.

Money is integer cents everywhere. Stock is an append-only ledger (`stock_movements`);
on-hand = SUM(qty). Purchases, sales and adjustments all write to it, inside transactions.

| Module | Endpoints |
|---|---|
| Master data | `PATCH /customers/:id`, `PATCH /suppliers/:id` (manager; `""` clears email/phone), `GET /customers/:id/sales` (manager), `POST/GET /products`, `GET /products/:id`, `PATCH /products/:id` (manager), `GET /products/by-barcode/:code`, `POST/GET /suppliers`, `POST/GET /customers` |
| Inventory | `GET /inventory`, `GET /inventory/low-stock`, `POST /inventory/adjust`; warehouse stock: `GET /warehouses/:id/stock`; transfers: `POST /inventory/transfers` |\n| Warehouses (manager) | `GET /warehouses`, `POST /warehouses`; stock transfers are ledger entries and are audited. Existing stock is assigned to the seeded Main Store on upgrade. |
| Purchasing | `POST/GET /purchase-orders`, `GET /purchase-orders/:id`, `POST /purchase-orders/:id/receive` |
| POS and transactions | `POST /sales` (checkout), `GET /sales`, `GET /sales/:id` (receipt); all staff can use `GET /transactions` and the Transactions tab to review recent receipts. |
| Supplier bills (manager) | `POST/GET /supplier-bills`, `GET /supplier-bills/:id`, `POST /supplier-bills/:id/payments`; create bills from received purchase orders, record partial outgoing payments and track overdue/outstanding balances. |\n| Customer invoices (manager) | `POST/GET /invoices`, `GET /invoices/:id`, `POST /invoices/:id/payments`; create invoices from customer credit sales, accept partial payments and calculate overdue/outstanding balances. |\n| Expenses (manager) | `POST/GET /expenses`, `GET /expenses/summary`; CSV export: `GET /reports/export/expenses.csv?from=&to=`; records category, description, amount, payment method, reference and cashier with audit entries. Date/category filters are supported. Reports include operating expenses by category and revenue after expenses. |
| Staff shifts | `POST /shifts/start`, `POST /shifts/end`, `GET /shifts/current`, `GET /shifts/mine`; managers: `GET /shifts`, `GET /shifts/:id`. One active shift per staff account; clock-in/out notes and elapsed duration are recorded and audited. |
| Returns (manager) | `POST /sales/:id/returns` (restocks + refund), `GET /sales/:id/returns` |
| Till | `POST /till/open`, `GET /till/current`, `POST /till/movements`, `POST /till/close`, `GET /till/mine`; managers: `GET /till/sessions`, `GET /till/sessions/:id`, `POST /till/sessions/:id/force-close` |
| Audit (admin) | `GET /audit?from=&to=&action=&entity=&username=&before=&limit=` (newest first, page with `next_before`) |
| Reports (manager) | `GET /reports/summary`, `GET /reports/range?from=&to=`, `GET /reports/export/sales.csv?from=&to=`, `GET /reports/export/inventory.csv` |

## Auth and roles

First run creates user `admin` (password from `ADMIN_PASSWORD`, or random and printed once).
`POST /login` returns a bearer token (12h); send `Authorization: Bearer <token>`.
Tokens are stored hashed, passwords with Argon2, and each sale records the cashier (`user_id`).

| Role | Can do |
|---|---|
| cashier | `/me`, `/logout`, view products/stock, customers, ring up sales, view a receipt |
| manager | all cashier + create products, suppliers, purchase orders and receiving, stock adjustments, low-stock, sales list, reports |
| admin | all manager + `POST/GET /users`, `POST /users/:id/deactivate`, `/activate`, `/password` (reset; ends their sessions) |

Two-factor authentication (authenticator app + recovery codes) is on the Account tab; see GOING-LIVE.md.

Everyone can change their own password (`POST /me/password`, ends all their sessions). The UI has Users (admin) and
Account tabs for this. An admin cannot deactivate their own account, so the system can't be locked out.

Example checkout (needs `-H "Authorization: Bearer $TOKEN"`):

    curl -H content-type:application/json -d '{"payment_method":"cash","lines":[{"product_id":1,"qty":2}]}' localhost:3000/sales

## Audit log

The Audit tab (admin only) is a searchable record of who did what and when, with filters for dates, action and user. Shift clock-ins and clock-outs are included.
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

## Reports

The Reports tab (manager and up) has a date range (quick buttons for today / 7 / 30 days / this month), headline
figures, a net-revenue-by-day chart, breakdowns by payment method, cashier and product, and CSV downloads of sales
and of current inventory. Days are UTC calendar days; sales count on the day sold and refunds on the day given, so a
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

The schema lives in `migrations/NNNN_name.sql` and is embedded in the binary. On startup the app applies any
that are pending (sqlx records them in `_sqlx_migrations`, and takes a lock so several instances can start together).

- Change the schema by **adding** a new numbered file (e.g. `0003_add_barcode.sql`). Never edit one that has shipped:
  the app refuses to start if an applied migration was modified.
- `0001_init.sql` is idempotent, so a database created by an earlier version (before migrations existed) is adopted
  safely: nothing is lost, then newer migrations apply on top. This upgrade path was tested with data in place.
- Migrations only go forward; take a backup (`pg_dump`) before upgrading production.

## Docker

    docker build -t erp-rs .
    docker run -p 3000:3000 -e DATABASE_URL=postgres://... -e ADMIN_PASSWORD=... erp-rs

(The Dockerfile is untested; it is a plain two-stage build.)

Concurrency: checkout, adjustments, returns and PO receiving lock the rows they depend on
(`SELECT ... FOR UPDATE`, products in id order), so simultaneous tills cannot oversell or double-receive.
Tested: 60 parallel checkouts against 46 in stock -> exactly 46 succeed.

A SQLite version (zero setup, single file) is kept in `erp-rs-sqlite.zip`.

Next modules to add: tax/VAT configuration, double-entry general ledger, and full tenant isolation. The current app is single-business and must not be sold as a multi-tenant SaaS until tenant scoping is implemented across every data path.
