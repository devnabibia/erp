#!/usr/bin/env python3
"""Smoke test the isolated platform-admin service using its dedicated DB role."""
import json
import os
import time
import urllib.error
import urllib.request

BASE = os.environ.get("PLATFORM_BASE_URL", "http://127.0.0.1:3001")
USERNAME = os.environ["PLATFORM_ADMIN_USERNAME"]
PASSWORD = os.environ["PLATFORM_ADMIN_PASSWORD"]
ERP_BASE = os.environ.get("ERP_BASE_URL", "http://127.0.0.1:3000")
ERP_USERNAME = os.environ.get("ERP_ADMIN_USERNAME", "admin")
ERP_PASSWORD = os.environ["ERP_ADMIN_PASSWORD"]


def request(path, method="GET", payload=None, token=None, base=BASE):
    data = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)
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
            raise SystemExit("platform service did not become healthy within 45 seconds")
        time.sleep(1)

page = request("/")
script = request("/platform.js")
if "NABIBIA ONE" not in page or 'src="/platform.js"' not in page:
    raise SystemExit("platform dashboard page did not render")
if "loadBusinesses" not in script:
    raise SystemExit("platform dashboard script did not render")

login = request("/platform/login", "POST", {"username": USERNAME, "password": PASSWORD})
token = login.get("token") if isinstance(login, dict) else None
if not token:
    raise SystemExit("platform login did not return a token")

admin = request("/platform/me", token=token)
if admin.get("username") != USERNAME or admin.get("role") != "super_admin":
    raise SystemExit(f"unexpected platform identity: {admin!r}")

businesses = request("/platform/businesses", token=token)
if not isinstance(businesses, list) or not businesses:
    raise SystemExit("platform business directory is empty")
# Keep an authenticated ERP session while the platform admin suspends its tenant.
erp_login = request("/login", "POST", {"username": ERP_USERNAME, "password": ERP_PASSWORD}, base=ERP_BASE)
erp_token = erp_login.get("token") if isinstance(erp_login, dict) else None
if not erp_token:
    raise SystemExit(f"ERP login did not return a token: {erp_login!r}")
erp_me = request("/me", token=erp_token, base=ERP_BASE)
business_id = erp_me.get("business_id")
if not business_id or business_id not in [item["id"] for item in businesses]:
    raise SystemExit(f"ERP user business is missing from platform directory: {erp_me!r}")

suspended = request(f"/platform/businesses/{business_id}/status", "PATCH",
                    {"status": "suspended"}, token=token)
if suspended.get("status") != "suspended":
    raise SystemExit(f"business suspension failed: {suspended!r}")
try:
    request("/me", token=erp_token, base=ERP_BASE)
    raise SystemExit("suspended business retained access through an existing ERP session")
except urllib.error.HTTPError as exc:
    if exc.code != 401:
        raise SystemExit(f"expected ERP 401 while tenant is suspended, got {exc.code}")

active = request(f"/platform/businesses/{business_id}/status", "PATCH",
                 {"status": "active"}, token=token)
if active.get("status") != "active":
    raise SystemExit(f"business reactivation failed: {active!r}")
restored = request("/me", token=erp_token, base=ERP_BASE)
if restored.get("business_id") != business_id:
    raise SystemExit("ERP session did not recover after tenant reactivation")

events = request("/platform/audit", token=token)
if not isinstance(events, list) or not any(
    event.get("action") == "business.status.suspended" and event.get("target_id") == business_id
    for event in events
):
    raise SystemExit("platform audit history did not include the suspension event")
if not any(
    event.get("action") == "business.status.active" and event.get("target_id") == business_id
    for event in events
):
    raise SystemExit("platform audit history did not include the reactivation event")

# Unknown usernames receive the same password-hash work and are throttled after five failures.
for _ in range(5):
    try:
        request("/platform/login", "POST", {"username": "unknown-ci-admin", "password": "wrong-password"})
        raise SystemExit("invalid platform login unexpectedly succeeded")
    except urllib.error.HTTPError as exc:
        if exc.code != 401:
            raise SystemExit(f"unexpected failed-login status: {exc.code}")
try:
    request("/platform/login", "POST", {"username": "unknown-ci-admin", "password": "wrong-password"})
    raise SystemExit("platform login throttle did not activate")
except urllib.error.HTTPError as exc:
    if exc.code != 429:
        raise SystemExit(f"expected 429 after repeated failures, got {exc.code}")

request("/platform/logout", "POST", token=token)
try:
    request("/platform/me", token=token)
    raise SystemExit("platform logout did not revoke the session")
except urllib.error.HTTPError as exc:
    if exc.code != 401:
        raise SystemExit(f"expected 401 after logout, got {exc.code}")

print("PASS: platform dashboard, login, identity, business controls, audit, throttling and session revocation")
