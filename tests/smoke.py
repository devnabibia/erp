"""End-to-end checks on a throwaway database. From the project root:
   (cd backend && cargo build) && python3 tests/smoke.py"""
import json, os, subprocess, tempfile, time, urllib.request, urllib.error

BIN = os.path.abspath("backend/target/debug/supermarket-erp")
URL = "http://127.0.0.1:8099/api/"
work = tempfile.mkdtemp()
env = {k: v for k, v in os.environ.items() if not k.startswith("MPESA_")}
env.update(ADMIN_PASSWORD="test-pass-123", BIND="127.0.0.1:8099", BACKUP_DIR=work + "/backups")
server = subprocess.Popen([BIN], cwd=work, env=env)
token = ""

def call(path, body=None, expect=200):
    req = urllib.request.Request(URL + path, None if body is None else json.dumps(body).encode(),
                                 {"content-type": "application/json", "authorization": "Bearer " + token})
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            status, data = r.status, json.load(r)
    except urllib.error.HTTPError as e:
        status, data = e.code, json.load(e)
    assert status == expect, f"{path}: got {status} {data}, wanted {expect}"
    return data

def stock():
    return call("products")[0]["stock"]

try:
    for _ in range(50):
        try:
            call("health"); break
        except (urllib.error.URLError, ConnectionError):
            time.sleep(0.2)
    call("products", expect=401)
    token = call("login", {"username": "admin", "password": "test-pass-123"})["token"]
    call("products", {"barcode": "1", "name": "Milk", "price": 6000, "vat_bps": 1600, "reorder_at": 2})
    call("suppliers", {"name": "Dairy", "phone": "0700"})
    call("purchases", {"supplier_id": 1, "product_id": 1, "qty": 10, "unit_cost": 4000})
    sale = {"method": "cash", "items": [{"product_id": 1, "qty": 3}], "key": "abc"}
    call("sales", sale, 400)  # no shift
    call("shifts/open", {"amount": 1000})
    first = call("sales", sale)
    assert call("sales", sale)["id"] == first["id"] and stock() == 7, "retry created a second sale"
    call("sales", {"method": "cash", "items": [{"product_id": 1, "qty": 8}]}, 400)
    assert stock() == 7, "failed sale changed stock"
    call("returns", {"sale_id": 1, "barcode": "1", "qty": 1})
    call("returns", {"sale_id": 1, "barcode": "1", "qty": 3}, 400)
    call("voids", {"sale_id": 1, "reason": "x"}, 400)  # has returns
    second = call("sales", {"method": "cash", "items": [{"product_id": 1, "qty": 1}]})
    call("shifts/close", {"amount": 19000})
    assert call("shifts")[0]["expected"] == 1000 + 18000 - 6000 + 6000
    call("voids", {"sale_id": second["id"], "reason": "late"}, 400)  # shift closed
    assert stock() == 7
    assert os.listdir(work + "/backups"), "no backup written"
    csv = "barcode,name,price,category,cost,stock\n2,Bread,65,Bakery,50,4\n"
    assert call("import", {"csv": csv})["count"] == 1
    call("import", {"csv": "barcode,name,price\n3,Ok,10\n4,Bad,abc\n"}, 400)
    assert len(call("products")) == 2, "a failed import saved rows"
    report = call("profit?from=2000-01-01&to=2100-01-01")
    assert sum(l["qty"] for l in report["sales"]) == 3 and report["sales"][0]["cost"] > 0
    call("shifts/open", {"amount": 0})
    call("products", {"barcode": "9", "name": "Beef", "price": 80000, "vat_bps": 0, "reorder_at": 500})
    beef = [p for p in call("products") if p["barcode"] == "9"][0]["id"]
    call("options", {"product_id": beef, "per": 1000, "promo_buy": 0, "promo_free": 0})
    call("purchases", {"supplier_id": 1, "product_id": beef, "qty": 5000, "unit_cost": 60000})
    assert call("sales", {"method": "cash", "items": [{"product_id": beef, "qty": 250}]})["total"] == 20000
    call("options", {"product_id": 1, "per": 1, "promo_buy": 2, "promo_free": 1})
    promo = call("sales", {"method": "cash", "items": [{"product_id": 1, "qty": 3, "discount": 10}]})
    assert promo["total"] == 10800, promo  # pay for 2, then 10% off
    for _ in range(2):
        call("returns", {"sale_id": promo["id"], "barcode": "1", "qty": 1})
    assert call("returns", {"sale_id": promo["id"], "barcode": "1", "qty": 1})["refund"] == 3600
    print("ALL CHECKS PASSED")
finally:
    server.terminate()
    assert server.wait(timeout=10) == 0, "server did not shut down cleanly"
