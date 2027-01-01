"""End-to-end checks on a throwaway database. From the project root:
   (cd backend && cargo build) && python3 tests/smoke.py"""
import json, os, socket, subprocess, tempfile, threading, time, urllib.request, urllib.error
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# Stands in for Safaricom: every payment request is accepted and then reports as paid.
class Safaricom(BaseHTTPRequestHandler):
    def reply(self):
        self.rfile.read(int(self.headers.get("content-length") or 0))
        body = json.dumps({"access_token": "t", "CheckoutRequestID": "ws_%d" % time.time_ns(),
                           "ResponseCode": "0", "ResultCode": "0"}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = reply
    def log_message(self, *args): pass

safaricom = ThreadingHTTPServer(("127.0.0.1", 0), Safaricom)
threading.Thread(target=safaricom.serve_forever, daemon=True).start()

BIN = os.path.abspath("backend/target/debug/supermarket-erp")
URL = "http://127.0.0.1:8099/api/"
work = tempfile.mkdtemp()
env = {k: v for k, v in os.environ.items() if not k.startswith("MPESA_")}
printer = socket.create_server(("127.0.0.1", 0))
env.update(PRINTER_ADDR="127.0.0.1:%d" % printer.getsockname()[1])
env.update(ADMIN_PASSWORD="test-pass-123", BIND="127.0.0.1:8099", BACKUP_DIR=work + "/backups")
env.update(MPESA_BASE="http://127.0.0.1:%d" % safaricom.server_port, MPESA_CONSUMER_KEY="k", MPESA_CONSUMER_SECRET="s",
           MPESA_SHORTCODE="1", MPESA_PASSKEY="p", MPESA_CALLBACK_URL="https://example.com/cb",
           NO_PROXY="127.0.0.1", no_proxy="127.0.0.1", TRUST_PROXY="1")
server = subprocess.Popen([BIN], cwd=work, env=env)
token = ""

def call(path, body=None, expect=200, ip="10.0.0.1"):
    req = urllib.request.Request(URL + path, None if body is None else json.dumps(body).encode(),
                                 {"content-type": "application/json", "authorization": "Bearer " + token, "x-forwarded-for": ip})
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
    bread = lambda: [p for p in call("products") if p["barcode"] == "2"][0]
    call("import", {"csv": "barcode,name,price,vat,reorder,category,cost\n2,Bread,65,16,9,Bakery,50\n"})
    for again in ("barcode,name,price\n2,Bread,70\n", "barcode,name,price,vat,reorder,category,cost\n2,Bread,70,,,,\n"):
        call("import", {"csv": again})
        b = bread()
        assert (b["price"], b["vat_bps"], b["reorder_at"], b["category"], b["stock"]) == (7000, 1600, 9, "Bakery", 4), b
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
    call("shifts/close", {"amount": 0})
    call("shifts/open", {"amount": 0})
    split = call("sales", {"method": "card", "cash": 1000, "items": [{"product_id": 1, "qty": 1}]})
    call("orders", {"supplier_id": 1, "lines": [{"product_id": 1, "qty": 1, "unit_cost": 4000}] * 2})
    owed = call("supply")["balances"][0]["owed"]
    call("orders/close", {"id": 1, "received": True})
    call("orders/close", {"id": 1, "received": True}, 400)
    call("supplier-payments", {"supplier_id": 1, "amount": 500, "method": "till"})
    assert call("supply")["balances"][0]["owed"] == owed + 8000 - 500
    call("shifts/close", {"amount": 500})
    assert call("shifts")[0]["expected"] == 500, call("shifts")[0]
    have = [p for p in call("products") if p["id"] == 1][0]["stock"]
    call("batches", {"product_id": 1, "expiry": "2020-01-01", "qty": 100})
    call("batches", {"product_id": 1, "expiry": "2099-01-01", "qty": have - 1})
    assert [(x["qty"], x["expired"]) for x in call("expiring")] == [(1, True)]
    call("count", {"items": [{"product_id": 1, "qty": 2, "expected": have + 5}]}, 400)
    assert call("count", {"items": [{"product_id": 1, "qty": 2, "expected": have}]})["changed"] == 1 and [p for p in call("products") if p["id"] == 1][0]["stock"] == 2
    call("customers", {"name": "Amina", "phone": "0700000000", "limit": 10000})
    call("shifts/open", {"amount": 0})
    call("customers", {"name": "Amina W", "phone": "0700000000"})
    assert (call("customers")[0]["name"], call("customers")[0]["limit"]) == ("Amina W", 10000), "blank limit erased it"
    on_credit = {"method": "cash", "credit": True, "customer": 1, "items": [{"product_id": 1, "qty": 1}]}
    call("sales", on_credit)
    call("products", {"barcode": "1", "name": "Milk", "price": 20000, "vat_bps": 1600, "reorder_at": 2})
    call("sales", on_credit, 400)  # over limit
    assert call("customers")[0]["owed"] == 6000
    call("repayments", {"customer_id": 1, "amount": 7000, "method": "cash"}, 400)
    call("repayments", {"customer_id": 1, "amount": 2000, "method": "cash"})
    call("shifts/close", {"amount": 2000})
    assert call("customers")[0]["owed"] == 4000 and call("shifts")[0]["expected"] == 2000
    call("shifts/open", {"amount": 0})
    new = call("sales", {"method": "cash", "items": [{"product_id": 1, "qty": 1}]})
    assert call("print", {"sale_id": new["id"]})["printed"]
    conn, _ = printer.accept()
    paper = b"".join(iter(lambda: conn.recv(4096), b""))
    assert b"TOTAL 200.00" in paper and paper.endswith(b"\x1bp\x00\x19\xfa"), paper
    call("purchases", {"supplier_id": 1, "product_id": 1, "qty": 1, "unit_cost": 4000})
    call("remove", {"kind": "product", "id": 1}, 400)  # has stock
    call("remove", {"kind": "customer", "id": 1}, 400)  # owes money
    call("products", {"barcode": "77", "name": "Typo", "price": 100, "vat_bps": 0, "reorder_at": 1})
    new_id = [p for p in call("products") if p["barcode"] == "77"][0]["id"]
    call("edit", {"kind": "product", "id": new_id, "name": "Fixed", "code": "78", "price": 200})
    assert [p["name"] for p in call("products") if p["barcode"] == "78"] == ["Fixed"]
    call("remove", {"kind": "product", "id": new_id})
    assert all(p["id"] != new_id for p in call("products"))
    call("sales", {"method": "cash", "items": [{"product_id": new_id, "qty": 1}]}, 400)
    # An admin confirming a cashier's M-Pesa payment must not move it to the admin's shift.
    call("purchases", {"supplier_id": 1, "product_id": 1, "qty": 5, "unit_cost": 4000})
    call("users", {"username": "jane", "password": "jane-pass-123", "role": "cashier"})
    admin, token = token, call("login", {"username": "jane", "password": "jane-pass-123"})["token"]
    cashier = token
    call("shifts/open", {"amount": 0})
    cart = {"phone": "0700000000", "cash": 5000, "items": [{"product_id": 1, "qty": 1}]}
    open_one = call("mpesa/start", cart)["checkout_id"]
    late_one = call("mpesa/start", cart)["checkout_id"]
    token = admin
    assert call("mpesa/check", {"checkout_id": open_one})["status"] == "paid"
    assert call("transactions")[0]["cashier"] == "jane"
    token = cashier
    call("shifts/close", {"amount": 10000})
    assert call("shifts")[0]["expected"] == 5000
    token = admin
    assert call("mpesa/check", {"checkout_id": late_one})["status"] == "paid"
    token = cashier
    assert call("shifts")[0]["expected"] == 10000, "late confirmation missed the closed shift"

    # Wrong passwords from one address must not lock the same name out elsewhere.
    for _ in range(5):
        call("login", {"username": "admin", "password": "wrong"}, 401, ip="203.0.113.9")
    good = {"username": "admin", "password": "test-pass-123"}
    call("login", good, 400, ip="203.0.113.9")
    call("login", good, ip="10.0.0.1")
    print("ALL CHECKS PASSED")
finally:
    server.terminate()
    assert server.wait(timeout=10) == 0, "server did not shut down cleanly"
