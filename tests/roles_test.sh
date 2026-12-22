#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; B=localhost:3000
export PGOPTIONS="-c search_path=erp"
OWNER=postgres://erp_owner:ownerpw@localhost/erp; APP=postgres://erp_app:apppw@localhost/erp
pkill erp 2>/dev/null; sleep 1
su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'DROP ROLE IF EXISTS erp_app' -c 'DROP ROLE IF EXISTS erp_owner' -c \"CREATE ROLE erp_owner LOGIN PASSWORD 'ownerpw'\" -c \"CREATE ROLE erp_app LOGIN PASSWORD 'apppw'\" -c 'CREATE DATABASE erp OWNER erp_owner'" 2>&1 | grep -v NOTICE
echo "== deploy: migrate as owner, then grant the app role"
MIGRATE_DATABASE_URL=$OWNER ./target/debug/erp migrate
psql $OWNER -qv ON_ERROR_STOP=1 -v app=erp_app -v owner=erp_owner -f scripts/db-roles.sql && echo "grants applied (and re-run is harmless: $(psql $OWNER -qv app=erp_app -v owner=erp_owner -f scripts/db-roles.sql 2>&1 | grep -c ERROR) errors)"
echo "== the restricted role tries to do damage"
try(){ printf '%-62s -> ' "$1"; out=$(psql $APP -qAtc "$1" 2>&1 | head -1); echo "${out:-OK (allowed)}"; }
try "update audit_log set action='x'"
try "delete from audit_log"
try "truncate audit_log"
try "drop trigger audit_log_no_change on audit_log"
try "alter table audit_log disable trigger audit_log_no_change"
try "alter table audit_log disable trigger all"
try "set session_replication_role = replica"
try "alter table products add column evil int"
try "drop table sales"
try "create table evil(x int)"
try "select count(*) from _sqlx_migrations"
try "update users set role='admin'"
try "select count(*) from sales"
try "insert into audit_log(action,entity) values ('manual','x')"
echo "== and as a table owner would? (shows why the split matters): owner can drop the trigger: $(psql $OWNER -qAtc 'alter table audit_log disable trigger audit_log_no_change' 2>&1 | head -1 | sed 's/^$/yes/')"; psql $OWNER -qc 'alter table audit_log enable trigger audit_log_no_change'
echo "== the app runs fully as the restricted role"
(env DATABASE_URL=$APP MIGRATE_DATABASE_URL=$OWNER BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 ./target/debug/erp >/tmp/r.log 2>&1 &); sleep 3; cat /tmp/r.log | grep -v '^note' 
sh /tmp/seed.sh
AT=$(curl -s $J -d '{"username":"admin","password":"adminpass123"}' $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'); A="Authorization: Bearer $AT"
CT=$(curl -s $J -d '{"username":"cash1","password":"cashierpass1"}' $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'); C="Authorization: Bearer $CT"
echo "sale as cashier: $(curl -s -o /dev/null -w '%{http_code}' -H "$C" $J -d '{"payment_method":"cash","lines":[{"product_id":1,"qty":1}]}' $B/sales)  till open: $(curl -s -o /dev/null -w '%{http_code}' -H "$C" $J -d '{"opening_float_cents":100}' $B/till/open)  report: $(curl -s -o /dev/null -w '%{http_code}' -H "$A" "$B/reports/range")  audit: $(curl -s -o /dev/null -w '%{http_code}' -H "$A" $B/audit)  csv: $(curl -s -o /dev/null -w '%{http_code}' -H "$A" $B/reports/export/inventory.csv)"
echo "backup+verify as the restricted role's URL: $(DATABASE_URL=$APP BACKUP_DIR=/tmp/bk_roles ./scripts/backup.sh 2>&1 | tail -1 | cut -c1-60)"
echo "integrity checks readable by app role: $(psql $APP -At -F'|' -f scripts/integrity.sql 2>&1 | awk -F'|' '$2!=0' | head -2 | tr '\n' ' ') (migrations table is owner-only, so that one check needs the owner/backup role)"
pkill erp
