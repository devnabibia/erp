#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; B=localhost:3000
OWNER=postgres://erp_owner:ownerpw@localhost/erp; APP=postgres://erp_app:apppw@localhost/erp
full(){ curl -s $J -d "{\"username\":\"$1\",\"password\":\"$2\"}" $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'; }
fresh(){ pkill erp 2>/dev/null; sleep 1
  su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp_owner'" 2>&1 | grep -v NOTICE
  MIGRATE_DATABASE_URL=$OWNER ./target/debug/erp migrate >/dev/null
  psql $OWNER -qv ON_ERROR_STOP=1 -v app=erp_app -v owner=erp_owner -f scripts/db-roles.sql
  (env DATABASE_URL=$APP MIGRATE_DATABASE_URL=$OWNER BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 "$@" ./target/debug/erp >/tmp/r.log 2>&1 &); sleep 3
  AT=$(full admin adminpass123); A="Authorization: Bearer $AT"; }
sum(){ awk -v n="$1" '/PASS/{p++} /FAIL/{f++;print} /JS errors/{e=$0} END{printf "%-28s %2d pass, %d fail %s\n", n":", p+0, f+0, e}'; }
echo "all suites below run as the restricted role (erp_app), migrations by erp_owner"
fresh; curl -s -H "$A" $J -d '{"username":"c1","password":"cashierpass1","role":"cashier"}' $B/users >/dev/null; curl -s -H "$A" $J -d '{"username":"mgr1","password":"managerpass1","role":"manager"}' $B/users >/dev/null
curl -s -H "$A" $J -d '{"sku":"COLA","name":"Cola","price_cents":150}' $B/products >/dev/null; curl -s -H "$A" $J -d '{"product_id":1,"qty":100}' $B/inventory/adjust >/dev/null
(cd /tmp/uitest && node till.js | sum "till")
fresh; curl -s -H "$A" $J -d '{"sku":"COLA","name":"Cola <b>330</b>","price_cents":150,"reorder_level":5}' $B/products >/dev/null
curl -s -H "$A" $J -d '{"product_id":1,"qty":10}' $B/inventory/adjust >/dev/null; curl -s -H "$A" $J -d '{"name":"Fresh Wholesale"}' $B/suppliers >/dev/null
(cd /tmp/uitest && node run.js | sum "POS/stock/PO/returns")
fresh; (cd /tmp/uitest && node users.js | sum "users/account")
fresh; curl -s -H "$A" $J -d '{"sku":"COLA","name":"Cola","price_cents":150,"barcode":"5449000000996"}' $B/products >/dev/null
curl -s -H "$A" $J -d '{"sku":"CHIP","name":"Chips","price_cents":250}' $B/products >/dev/null
curl -s -H "$A" $J -d '{"product_id":1,"qty":10}' $B/inventory/adjust >/dev/null; curl -s -H "$A" $J -d '{"product_id":2,"qty":10}' $B/inventory/adjust >/dev/null
(cd /tmp/uitest && node scan.js | sum "barcode scanner")
fresh; curl -s -H "$A" $J -d '{"sku":"COLA","name":"Cola","price_cents":150}' $B/products >/dev/null; curl -s -H "$A" $J -d '{"product_id":1,"qty":10}' $B/inventory/adjust >/dev/null
(cd /tmp/uitest && node contacts.js | sum "contacts/customer picker")
fresh; sh /tmp/seed.sh; (cd /tmp/uitest && node reports.js | sum "reports")
fresh TRUST_PROXY=1; sh /tmp/seed_audit.sh; (cd /tmp/uitest && node audit.js | sum "audit/force-close")
pkill erp
