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
adm = call('/login', {'username': 'admin', 'password': 'adminpass123'})[1]['token']
me = call('/me', tok=adm)[1]['id']
ok(call('/users/%d/password' % me, {'password': 'another-long-pass-1'}, adm)[0] == 409, 'admin cannot reset own password without the current one')
ok(call('/users/%d/mfa/reset' % me, tok=adm, method='POST')[0] == 409, 'admin cannot remove own 2FA through the reset endpoint')
ok(call('/users', {'username': 'x' * 101, 'password': 'long-enough-pw-1', 'role': 'cashier'}, adm)[0] == 400, 'over-long username refused')
codes = [call('/me/password', {'current': 'wrong%d' % i, 'new': 'another-long-pass-1'}, adm)[0] for i in range(6)]
ok(codes == [400] * 5 + [429], 'current-password guessing is rate limited %s' % codes)
