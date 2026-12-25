#!/usr/bin/env python3
"""Retry safety, discount and branch limits. Run against a THROWAWAY server started with
MAX_CASHIER_DISCOUNT_PERCENT=10 and ADMIN_PASSWORD=$ERP_ADMIN_PASSWORD."""
import concurrent.futures as cf, json, os, sys, urllib.request, urllib.error, uuid
B = os.environ.get("ERP_BASE_URL", "http://127.0.0.1:3000")
failed = []
def call(p, body=None, tok=None, key=None, m=None):
    h = {"content-type": "application/json"}
    if tok: h["authorization"] = "Bearer " + tok
    if key: h["idempotency-key"] = key
    req = urllib.request.Request(B + p, None if body is None else json.dumps(body).encode(), h, method=m or ("GET" if body is None else "POST"))
    try:
        with urllib.request.urlopen(req, timeout=30) as r: return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e: return e.code, e.read().decode()
def check(name, ok, info=""):
    print("PASS" if ok else "FAIL", name, "" if ok else info)
    if not ok: failed.append(name)

adm = call("/login", {"username": "admin", "password": os.environ["ERP_ADMIN_PASSWORD"]})[1]["token"]
tag = uuid.uuid4().hex[:6]
uid = call("/users", {"username": "t" + tag, "password": "Cashier-pass-2026", "role": "cashier"}, adm)[1]["id"]
c = call("/login", {"username": "t" + tag, "password": "Cashier-pass-2026"})[1]["token"]
pid = call("/products", {"sku": tag, "name": tag, "price_cents": 1000, "cost_cents": 600}, adm)[1]["id"]
call("/inventory/adjust", {"product_id": pid, "qty": 50}, adm)
sale = {"payment_method": "cash", "lines": [{"product_id": pid, "qty": 1}]}
on_hand = lambda: next(x for x in call("/inventory", tok=adm)[1] if x["id"] == pid)["on_hand"]

k = uuid.uuid4().hex
with cf.ThreadPoolExecutor(20) as ex: r = list(ex.map(lambda _: call("/sales", sale, c, k), range(20)))
check("20 simultaneous retries make one sale", all(s == 200 for s, _ in r) and len({b["id"] for _, b in r}) == 1 and on_hand() == 49, r[:2])
check("exactly one is not marked as a replay", sum(not b["replayed"] for _, b in r) == 1)
check("same key, different sale is refused", call("/sales", {**sale, "discount_cents": 1}, c, k)[0] == 409)
k2 = uuid.uuid4().hex
check("failed attempt", call("/sales", {"payment_method": "cash", "lines": [{"product_id": pid, "qty": 999}]}, c, k2)[0] == 409)
check("key is free again after a failure", call("/sales", sale, c, k2)[0] == 200)
exp = {"category": "x", "description": "x", "amount_cents": 100, "payment_method": "bank"}
k3 = uuid.uuid4().hex
check("expense once", call("/expenses", exp, adm, k3)[0] == 200 and call("/expenses", exp, adm, k3)[0] == 409)
check("cashier 20% discount refused", call("/sales", {**sale, "discount_cents": 200}, c)[0] == 400)
check("cashier 10% discount allowed", call("/sales", {**sale, "discount_cents": 100}, c)[0] == 200)
check("manager/admin not limited", call("/sales", {**sale, "discount_cents": 500}, adm)[0] == 200)
bid = call("/branches", {"code": tag, "name": tag}, adm)[1]["id"]
check("cashier cannot assign branches", call(f"/users/{uid}/branch", {"branch_id": bid}, c)[0] == 403)
check("admin assigns branch", call(f"/users/{uid}/branch", {"branch_id": bid}, adm)[0] == 200)
check("sale from another branch refused", call("/sales", {**sale, "branch_id": 1}, c)[0] == 403)
call("/inventory/adjust", {"product_id": pid, "qty": 2, "branch_id": bid}, adm)
check("sale defaults to assigned branch", call("/sales", sale, c)[0] == 200)
sys.exit(1 if failed else 0)
