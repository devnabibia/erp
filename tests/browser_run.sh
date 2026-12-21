#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; B=localhost:3000; URL=postgres://erp:erp@localhost/erp
full(){ curl -s $J -d "{\"username\":\"$1\",\"password\":\"$2\"}" $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'; }
pkill erp 2>/dev/null; sleep 1; su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp'" 2>&1 | grep -v NOTICE
(env DATABASE_URL=$URL BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 "$@" ./target/debug/erp >/tmp/br.log 2>&1 &); sleep 3
AT=$(full admin adminpass123); A="Authorization: Bearer $AT"
curl -s -o /dev/null -H "$A" $J -d '{"sku":"COLA","name":"Cola","price_cents":150}' $B/products
curl -s -o /dev/null -H "$A" $J -d '{"sku":"XSS1","name":"<img src=x onerror=\"window.__pwned=1\">","price_cents":100}' $B/products
curl -s -o /dev/null -H "$A" $J -d '{"sku":"XSS2","name":"\"><script>window.__pwned=2</script>","price_cents":100}' $B/products
for p in 1 2 3; do curl -s -o /dev/null -H "$A" $J -d "{\"product_id\":$p,\"qty\":50}" $B/inventory/adjust; done
curl -s -o /dev/null -H "$A" $J -d '{"name":"<svg onload=\"window.__pwned=3\">"}' $B/customers
