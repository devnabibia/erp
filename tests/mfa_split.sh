#!/bin/bash
cd /home/claude/erp
OWNER=postgres://erp_owner:ownerpw@localhost/erp; APP=postgres://erp_app:apppw@localhost/erp
run(){ local section=$1; shift
  pkill erp 2>/dev/null; sleep 1
  su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp_owner'" 2>&1 | grep -v NOTICE
  MIGRATE_DATABASE_URL=$OWNER ./target/debug/erp migrate >/dev/null
  psql $OWNER -qv ON_ERROR_STOP=1 -v app=erp_app -v owner=erp_owner -f scripts/db-roles.sql
  (env DATABASE_URL=$APP MIGRATE_DATABASE_URL=$OWNER BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 TRUST_PROXY=1 "$@" ./target/debug/erp >/tmp/m.log 2>&1 &); sleep 3
  printf '%-10s ' "$section"; python3 /tmp/mfa_test.py $section 2>&1 | awk '/^PASS/{p++} /^FAIL/{f++; print} END{printf "%d pass, %d fail\n", p+0, f+0}'; }
run main LOGIN_BLOCK_SECS=3
run enforce REQUIRE_MFA=admin,manager
run idle IDLE_TIMEOUT_SECS=4
pkill erp
