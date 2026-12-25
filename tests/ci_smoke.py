#!/usr/bin/env python3
"""CI smoke test: authenticate and exercise read paths as the restricted app role."""
import json
import os
import time
import urllib.error
import urllib.request

BASE = os.environ.get("ERP_BASE_URL", "http://127.0.0.1:3000")
USERNAME = os.environ.get("ERP_ADMIN_USERNAME", "admin")
PASSWORD = os.environ.get("ERP_ADMIN_PASSWORD", "")


def request(path, method="GET", payload=None, token=None):
    data = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(BASE + path, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=5) as response:
        body = response.read()
        if not body:
            return None
        try:
            return json.loads(body)
        except json.JSONDecodeError:
            return body.decode()


deadline = time.monotonic() + 45
while True:
    try:
        if request("/health") == "ok":
            break
    except (OSError, urllib.error.URLError):
        if time.monotonic() >= deadline:
            raise SystemExit("server did not become healthy within 45 seconds")
        time.sleep(1)

if request("/ready") != "ok":
    raise SystemExit("database readiness check did not return ok")

login = request("/login", "POST", {"username": USERNAME, "password": PASSWORD})
token = login.get("token") if isinstance(login, dict) else None
if not token:
    raise SystemExit(f"login did not return a bearer token: {login!r}")

me = request("/me", token=token)
if me.get("username") != USERNAME or me.get("role") != "admin":
    raise SystemExit(f"unexpected /me response: {me!r}")

# Unknown usernames have no trustworthy tenant. A failed login must not be
# attributed to business 1 or create an unscoped business audit record.
audit_before = request("/audit?limit=1", token=token).get("entries", [])
try:
    request("/login", "POST", {
        "username": "ci-unknown-tenant-user",
        "password": "ci-invalid-password-12345",
    })
    raise SystemExit("unknown-user login unexpectedly succeeded")
except urllib.error.HTTPError as exc:
    if exc.code != 401:
        raise SystemExit(f"unknown-user login returned {exc.code}, expected 401")
audit_after = request("/audit?limit=1", token=token).get("entries", [])
before_id = audit_before[0]["id"] if audit_before else None
after_id = audit_after[0]["id"] if audit_after else None
if before_id != after_id:
    raise SystemExit("unknown-user login created a tenant audit entry")

# HTTP-level tenant isolation: a tenant-one admin must not read or mutate
# tenant-two records even when their numeric IDs are known.
FOREIGN_PRODUCT = 990000001
FOREIGN_BRANCH = 990000001
def expect_hidden(path, method="GET", payload=None, statuses=(403, 404)):
    try:
        request(path, method, payload, token=token)
        raise SystemExit(f"cross-tenant request unexpectedly succeeded: {method} {path}")
    except urllib.error.HTTPError as exc:
        if exc.code not in statuses:
            raise SystemExit(f"expected {statuses} for {method} {path}, got {exc.code}")

expect_hidden(f"/products/{FOREIGN_PRODUCT}")
expect_hidden(f"/products/{FOREIGN_PRODUCT}", "PATCH", {"name": "Tampered tenant-two product"})
expect_hidden(f"/branches/{FOREIGN_BRANCH}/stock")
expect_hidden("/sales", "POST", {
    "branch_id": 1, "payment_method": "cash",
    "lines": [{"product_id": FOREIGN_PRODUCT, "qty": 1}],
}, statuses=(400, 403, 404))
expect_hidden("/inventory/adjust", "POST", {
    "product_id": FOREIGN_PRODUCT, "qty": 1, "branch_id": 1, "note": "cross-tenant API test",
})
visible_products = request("/products", token=token)
if any(row.get("id") == FOREIGN_PRODUCT for row in visible_products):
    raise SystemExit("tenant-two product leaked into tenant-one product listing")
visible_customers = request("/customers", token=token)
if any(row.get("name") == "Tenant Two Secret Customer" for row in visible_customers):
    raise SystemExit("tenant-two customer leaked into tenant-one customer listing")
visible_suppliers = request("/suppliers", token=token)
if any(row.get("name") == "Tenant Two Secret Supplier" for row in visible_suppliers):
    raise SystemExit("tenant-two supplier leaked into tenant-one supplier listing")
visible_accounts = request("/accounts", token=token)
if any(row.get("name") == "Tenant Two Secret Cash Account" for row in visible_accounts):
    raise SystemExit("tenant-two ledger account leaked into tenant-one account listing")

for path in ("/products", "/branches", "/inventory"):
    result = request(path, token=token)
    if not isinstance(result, list):
        raise SystemExit(f"{path} did not return a JSON list")

# General ledger: seeded accounts, balanced journal posting and trial-balance totals.
accounts = request("/accounts", token=token)
if not isinstance(accounts, list) or not accounts:
    raise SystemExit("general ledger did not return seeded accounts")
by_code = {account.get("code"): account.get("id") for account in accounts}
if not by_code.get("1000") or not by_code.get("3000"):
    raise SystemExit("default cash and equity accounts are missing")
journal = request("/journal-entries", "POST", {
    "entry_date": time.strftime("%Y-%m-%d", time.gmtime()),
    "description": "CI general-ledger smoke test",
    "reference": "CI",
    "lines": [
        {"account_id": by_code["1000"], "debit_cents": 12500, "credit_cents": 0},
        {"account_id": by_code["3000"], "debit_cents": 0, "credit_cents": 12500},
    ],
}, token=token)
if journal.get("debit_cents") != 12500 or journal.get("credit_cents") != 12500:
    raise SystemExit(f"journal did not balance: {journal!r}")
trial = request("/reports/trial-balance", token=token)
if not isinstance(trial, list) or sum(x["debits_cents"] for x in trial) != sum(x["credits_cents"] for x in trial):
    raise SystemExit("trial balance is not balanced")

# Operational posting: a bank-paid expense must create a balanced system journal
# in the same database transaction as the expense.
expense_amount = 4321
expense = request("/expenses", "POST", {
    "category": "CI test",
    "description": "CI automatic ledger posting",
    "amount_cents": expense_amount,
    "payment_method": "bank",
    "reference": "CI-AUTO-LEDGER",
}, token=token)
if not expense.get("id"):
    raise SystemExit(f"expense creation failed: {expense!r}")
entries = request("/journal-entries?limit=500", token=token)
auto_entry = next((entry for entry in entries
                   if entry.get("description") == "Expense: CI automatic ledger posting"), None)
if not auto_entry or auto_entry.get("debit_cents") != expense_amount or auto_entry.get("credit_cents") != expense_amount:
    raise SystemExit(f"expense was not automatically journal-posted: {auto_entry!r}")
trial = request("/reports/trial-balance", token=token)
if sum(x["debits_cents"] for x in trial) != sum(x["credits_cents"] for x in trial):
    raise SystemExit("trial balance became unbalanced after operational posting")

# Financial statements: as-of balance sheet must balance and period P&L
# must include the bank-paid operating expense created above.
today = time.strftime("%Y-%m-%d", time.gmtime())
balance_sheet = request(f"/reports/balance-sheet?as_of={today}", token=token)
if balance_sheet.get("totals", {}).get("difference_cents") != 0:
    raise SystemExit(f"balance sheet does not balance: {balance_sheet!r}")
income_statement = request(
    f"/reports/income-statement?from={today}&to={today}", token=token
)
if income_statement.get("totals", {}).get("expenses_cents") != expense_amount:
    raise SystemExit(f"income statement did not include the expense: {income_statement!r}")
if income_statement.get("totals", {}).get("net_profit_cents") != -expense_amount:
    raise SystemExit(f"income statement net result is incorrect: {income_statement!r}")

# Return and stock-adjustment accounting: exercise a complete stock -> sale -> return cycle.
product = request("/products", "POST", {
    "sku": "CI-RETURN-001", "name": "CI return accounting item",
    "price_cents": 2500, "cost_cents": 1000, "reorder_level": 0,
}, token=token)
product_id = product.get("id")
if not product_id:
    raise SystemExit(f"could not create CI product: {product!r}")

adjustment = request("/inventory/adjust", "POST", {
    "product_id": product_id, "qty": 5, "branch_id": 1, "note": "CI opening stock",
}, token=token)
if adjustment.get("on_hand") != 5:
    raise SystemExit(f"positive stock adjustment failed: {adjustment!r}")

sale = request("/sales", "POST", {
    "branch_id": 1, "payment_method": "cash",
    "lines": [{"product_id": product_id, "qty": 2}],
}, token=token)
sale_id = sale.get("id")
if not sale_id:
    raise SystemExit(f"CI sale failed: {sale!r}")

returned = request(f"/sales/{sale_id}/returns", "POST", {
    "reason": "CI return accounting", "lines": [{"product_id": product_id, "qty": 1}],
}, token=token)
if not returned.get("id") or returned.get("refund_cents") != 2500:
    raise SystemExit(f"CI sales return failed: {returned!r}")

entries = request("/journal-entries?limit=500", token=token)
expected = {
    f"Sale #{sale_id}": 7000,
    f"Return #{returned.get('id')} for sale #{sale_id}": 3500,
}
adjustment_entry = next((item for item in entries
                         if item.get("description", "").startswith("Stock adjustment #")), None)
if not adjustment_entry or adjustment_entry.get("debit_cents") != 5000 or adjustment_entry.get("credit_cents") != 5000:
    raise SystemExit(f"stock adjustment was not journal-posted: {adjustment_entry!r}")
for description, amount in expected.items():
    entry = next((item for item in entries if item.get("description") == description), None)
    if not entry or entry.get("debit_cents") != amount or entry.get("credit_cents") != amount:
        raise SystemExit(f"missing or unbalanced operational journal {description!r}: {entry!r}")

# A negative adjustment must book shrinkage expense and reduce inventory value.
shrinkage = request("/inventory/adjust", "POST", {
    "product_id": product_id, "qty": -1, "branch_id": 1, "note": "CI damaged unit",
}, token=token)
entries = request("/journal-entries?limit=500", token=token)
shrinkage_entry = next((item for item in entries
                        if item.get("description", "").startswith("Stock adjustment #")
                        and item.get("debit_cents") == 1000), None)
if not shrinkage_entry or shrinkage_entry.get("credit_cents") != 1000:
    raise SystemExit(f"negative stock adjustment was not journal-posted: {shrinkage_entry!r}")

# One returned unit was restored, then one damaged unit was written off.
stock = request("/branches/1/stock", token=token)
stock_row = next((item for item in stock if item.get("product_id") == product_id), None)
if not stock_row or stock_row.get("on_hand") != 3:
    raise SystemExit(f"stock quantity after sale, return and write-off is incorrect: {stock_row!r}")

trial = request("/reports/trial-balance", token=token)
if sum(x["debits_cents"] for x in trial) != sum(x["credits_cents"] for x in trial):
    raise SystemExit("trial balance became unbalanced after return and stock adjustment posting")

# Returning a discounted sale one unit at a time must refund exactly what was paid.
def make_sale(payment_method, qty, discount=0, customer_id=None):
    return request("/sales", "POST", {
        "payment_method": payment_method, "discount_cents": discount, "customer_id": customer_id,
        "lines": [{"product_id": product_id, "qty": qty}],
    }, token=token)

def give_back(sale_id, qty):
    return request(f"/sales/{sale_id}/returns", "POST", {
        "lines": [{"product_id": product_id, "qty": qty}],
    }, token=token)["refund_cents"]

discounted = make_sale("cash", 3, discount=1)
refunds = [give_back(discounted["id"], 1) for _ in range(3)]
if sum(refunds) != discounted["total_cents"]:
    raise SystemExit(f"partial returns {refunds} do not add up to {discounted['total_cents']}")

# A return on an invoiced credit sale must reduce what the customer owes.
customer = request("/customers", "POST", {"name": "CI credit customer"}, token=token)
credit_sale = make_sale("credit", 2, customer_id=customer["id"])
invoice = request("/invoices", "POST", {"sale_id": credit_sale["id"], "due_date": "2099-01-31"}, token=token)
give_back(credit_sale["id"], 1)
after = request(f"/invoices/{invoice['id']}", token=token)["invoice"]
if after["balance_cents"] != 2500 or after["status"] != "unpaid":
    raise SystemExit(f"invoice ignored the return: {after!r}")
give_back(credit_sale["id"], 1)
after = request(f"/invoices/{invoice['id']}", token=token)["invoice"]
if after["balance_cents"] != 0 or after["status"] != "paid":
    raise SystemExit(f"fully returned invoice is still owed: {after!r}")
paid_list = request("/invoices?status=paid", token=token)
if invoice["id"] not in [row["id"] for row in paid_list]:
    raise SystemExit("fully returned invoice missing from the paid filter")

print("PASS: health, login, restricted-role reads, manual and automatic balanced journal posting, trial balance, financial statements, stock adjustments and sales returns")
