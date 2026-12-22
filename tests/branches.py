# Needs a fresh server on :3000 with admin/adminpass123.
import json, urllib.request as u, urllib.error
def call(path, body=None, tok=None, method=None):
    h = {'content-type': 'application/json'}
    if tok: h['authorization'] = 'Bearer ' + tok
    data = json.dumps(body).encode() if body is not None else (b'' if method == 'POST' else None)
    try:
        r = u.urlopen(u.Request('http://127.0.0.1:3000' + path, data, h, method=method)); return r.status, json.load(r)
    except urllib.error.HTTPError as e: return e.code, None
def ok(c, m): print(('PASS ' if c else 'FAIL ') + m)
def login(n, p): return call('/login', {'username': n, 'password': p})[1]['token']
a = login('admin', 'adminpass123')
p = call('/products', {'sku': 'NAIL', 'name': 'Nails', 'price_cents': 100}, a)[1]['id']
call('/inventory/adjust', {'product_id': p, 'qty': 10}, a)
s, b = call('/branches', {'name': 'Kondele'}, a); ok(s == 200, 'admin adds a branch'); b = b['id']
ok(call('/branches', {'name': 'Kondele'}, a)[0] == 409, 'duplicate name refused')
cid = call('/users', {'username': 'c1', 'password': 'cashierpass1', 'role': 'cashier'}, a)[1]['id']
ok(call('/users/%d/branch' % cid, {'branch_id': b}, a)[0] == 200, 'cashier moved to it')
c = login('c1', 'cashierpass1')
stock = lambda t: call('/inventory', tok=t)[1][0]['on_hand']
sale = {'payment_method': 'cash', 'lines': [{'product_id': p, 'qty': 3}]}
ok(stock(c) == 0 and call('/sales', sale, c)[0] == 409, 'new branch cannot sell Main stock')
ok(call('/inventory/transfer', {'product_id': p, 'to_branch': b, 'qty': 11}, a)[0] == 409, 'cannot send more than is there')
ok(call('/inventory/transfer', {'product_id': p, 'to_branch': b, 'qty': 4}, a)[0] == 200, 'transfer 4')
ok((stock(a), stock(c)) == (6, 4), 'Main 6, branch 4')
s, r = call('/sales', sale, c); ok(s == 200 and (stock(a), stock(c)) == (6, 1), 'sale comes out of the branch')
call('/sales/%d/returns' % r['id'], {'lines': [{'product_id': p, 'qty': 2}]}, a)
ok((stock(a), stock(c)) == (6, 3), 'return goes back to the branch that sold, not the refunder')
sup = call('/suppliers', {'name': 'S'}, a)[1]['id']
po = call('/purchase-orders', {'supplier_id': sup, 'lines': [{'product_id': p, 'qty': 5, 'unit_cost_cents': 50}]}, a)[1]['id']
call('/users/1/branch', {'branch_id': b}, a)
call('/purchase-orders/%d/receive' % po, tok=a, method='POST')
ok(stock(c) == 3, 'order raised at Main is received into Main even if the receiver moved')
call('/users/1/branch', {'branch_id': 1}, a); ok(stock(a) == 11, 'Main has 11')
ok(call('/branches/%d' % b, {'name': 'Kondele', 'active': False}, a, 'PATCH')[0] == 409, 'cannot close a branch with staff and stock')
ok(call('/branches', {'name': 'X'}, c)[0] == 403, 'cashier cannot add branches')
