#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; B=localhost:3000; URL=postgres://erp:erp@localhost/erp
code(){ curl -s -o /dev/null -w '%{http_code}' "$@"; }
login(){ local u=$1 p=$2; shift 2; code $J "$@" -d "{\"username\":\"$u\",\"password\":\"$p\"}" $B/login; }
psqla(){ su postgres -c "psql -d erp -qAtc \"$1\""; }
fresh(){ pkill erp 2>/dev/null; sleep 1; su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp' -c 'CREATE DATABASE erp OWNER erp'" 2>/dev/null; }
start(){ (env DATABASE_URL=$URL BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 "$@" ./target/debug/erp >/tmp/h.log 2>&1 &); sleep 3; }

echo "=== A. one username from one address: 5 failures block it; a spoofed X-Real-IP must not help (no proxy trust)"
fresh; start LOGIN_BLOCK_SECS=4
A1=""; for i in 1 2 3 4 5 6; do A1="$A1 $(login admin wrong$i -H "X-Real-IP: 9.9.9.$i")"; done; echo "6 wrong guesses, fake X-Real-IP each time:$A1   (expect 401 x5 then 429)"
echo "correct password while blocked: $(login admin adminpass123)  (429)"
echo "retry-after header: $(curl -s -D - -o /dev/null $J -d '{"username":"admin","password":"wrong"}' $B/login | tr -d '\r' | grep -i retry-after)"
echo "different username, same address: $(login nobody x)  (401: only per-address cap would stop it)"
sleep 5; echo "after the block expires, correct password works: $(login admin adminpass123)  (200)"
echo "audit: login.blocked=$(psqla "select count(*) from audit_log where action='login.blocked'") (want 1, not one per refused attempt) | login.failed=$(psqla "select count(*) from audit_log where action='login.failed'") (5 real failures + 'nobody' = 6; 429s add none)"
echo "block entry: $(psqla "select details::text from audit_log where action='login.blocked' limit 1")"
echo "failures carry the address: $(psqla "select count(*) from audit_log where action='login.failed' and details->>'ip'='127.0.0.1'") of $(psqla "select count(*) from audit_log where action='login.failed'")"

echo; echo "=== B. per-address cap: 10 failures across usernames"
fresh; start LOGIN_BLOCK_SECS=4
B1=""; for i in $(seq 1 12); do B1="$B1 $(login ghost$i x)"; done; echo "12 attempts, 12 usernames:$B1  (expect ten 401 then 429 429)"
echo "legit admin from the same address now: $(login admin adminpass123)  (429: shared-address trade-off, documented)"

echo; echo "=== C. TRUST_PROXY=1: the proxy's X-Real-IP separates addresses"
fresh; start TRUST_PROXY=1 LOGIN_BLOCK_SECS=4
for i in 1 2 3 4 5; do login admin bad$i -H "X-Real-IP: 203.0.113.7" >/dev/null; done
echo "attacker 203.0.113.7 after 5 bad guesses, correct password: $(login admin adminpass123 -H 'X-Real-IP: 203.0.113.7')  (429)"
echo "real admin from 198.51.100.20 meanwhile: $(login admin adminpass123 -H 'X-Real-IP: 198.51.100.20')  (200: not locked out by the attacker's address)"
echo "malformed X-Real-IP ignored (falls back to socket address): $(login admin adminpass123 -H 'X-Real-IP: not-an-ip')  (200)"
echo "addresses in audit: $(psqla "select string_agg(distinct details->>'ip', ',') from audit_log where action in ('login.failed','login.blocked')")"

echo; echo "=== D. a correct login resets only that address+username counter"
fresh; start LOGIN_BLOCK_SECS=4
for i in 1 2 3 4; do login admin bad$i >/dev/null; done; echo "4 bad then correct: $(login admin adminpass123)  (200)"
D=""; for i in 1 2 3 4; do D="$D $(login admin bad$i)"; done; echo "4 more bad after the reset:$D  (expect 401 x4, not blocked)"

echo; echo "=== E. distributed guessing: 1 username, 30 addresses, then the real owner from a new address"
fresh; start TRUST_PROXY=1 LOGIN_BLOCK_SECS=4
for i in $(seq 1 30); do login admin guess$i -H "X-Real-IP: 10.0.$((i/250)).$((i%250+1))" >/dev/null; done
echo "owner from a fresh address: $(login admin adminpass123 -H 'X-Real-IP: 192.0.2.50')  (429: per-username cap, clears after the block)"; sleep 5
echo "after the block: $(login admin adminpass123 -H 'X-Real-IP: 192.0.2.50')  (200)"
pkill erp
