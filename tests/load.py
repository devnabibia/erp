#!/usr/bin/env python3
"""Concurrency test: N signed-in cashiers working at once. Needs aiohttp.

Sessions are inserted straight into the database (run against a THROWAWAY database only),
so the test measures the working system rather than the deliberately slow password hashing.
  DATABASE_URL=... python3 tests/load.py [--clients 1000] [--seconds 30] [--think 0]
"""
import argparse, asyncio, collections, hashlib, os, random, subprocess, time
import aiohttp

ap = argparse.ArgumentParser()
ap.add_argument("--base", default="http://127.0.0.1:3000")
ap.add_argument("--clients", type=int, default=1000)
ap.add_argument("--seconds", type=int, default=30)
ap.add_argument("--think", type=float, default=0, help="mean pause between a client's requests")
a = ap.parse_args()

def psql(sql):
    subprocess.run(["psql", "-qv", "ON_ERROR_STOP=1", os.environ["DATABASE_URL"]], input=f"SET search_path=erp;\n{sql};", text=True, check=True)

tokens = [f"load-{i}" for i in range(a.clients)]
values = ",".join(f"('{hashlib.sha256(t.encode()).hexdigest()}',{i})" for i, t in enumerate(tokens))
psql("INSERT INTO users(username,password_hash,role) SELECT 'load'||g,'x','cashier' FROM generate_series(0,%d) g ON CONFLICT DO NOTHING" % (a.clients - 1))
psql("DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE username LIKE 'load%')")
psql(f"INSERT INTO sessions(token_hash,user_id,expires_at) SELECT v.h,u.id,now()+interval '1 hour' FROM (VALUES {values}) v(h,i) JOIN users u ON u.username='load'||v.i")

lat, codes = collections.defaultdict(list), collections.Counter()

async def client(s, token, end):
    h = {"Authorization": f"Bearer {token}"}
    while time.monotonic() < end:
        if a.think:
            await asyncio.sleep(random.uniform(0, 2 * a.think))
        r = random.random()
        pid = random.randint(1, 500)
        if r < .20:   name, m, p, body = "sale", "POST", "/sales", {"payment_method": "cash", "lines": [{"product_id": pid, "qty": 1}]}
        elif r < .50: name, m, p, body = "product", "GET", f"/products/{pid}", None
        elif r < .80: name, m, p, body = "me", "GET", "/me", None
        elif r < .99: name, m, p, body = "my sales", "GET", "/sales/mine", None
        else:         name, m, p, body = "stock list", "GET", "/inventory", None
        t = time.monotonic()
        try:
            async with s.request(m, a.base + p, json=body, headers=h) as res:
                await res.read()
                codes[res.status] += 1
        except Exception as e:
            codes[type(e).__name__] += 1
        lat[name].append(time.monotonic() - t)

async def main():
    conn = aiohttp.TCPConnector(limit=0)
    async with aiohttp.ClientSession(connector=conn, timeout=aiohttp.ClientTimeout(total=30)) as s:
        start = time.monotonic()
        await asyncio.gather(*(client(s, t, start + a.seconds) for t in tokens))
        el = time.monotonic() - start
    n = sum(codes.values())
    ok = codes[200]
    print(f"{a.clients} clients, {el:.1f}s: {n} requests, {ok/el:.0f} successful/s, {100*(n-ok)/max(n,1):.2f}% failed  {dict(codes)}")
    for k, v in sorted(lat.items()):
        v.sort()
        print(f"  {k:11} n={len(v):6} p50={v[len(v)//2]*1000:7.0f}ms p95={v[int(len(v)*.95)]*1000:7.0f}ms max={v[-1]*1000:7.0f}ms")

asyncio.run(main())
