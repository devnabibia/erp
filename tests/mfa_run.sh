#!/bin/bash
cd /home/claude/erp
URL=postgres://erp:erp@localhost/erp
run(){ local section=$1; shift
  pkill erp 2>/dev/null; sleep 1; su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp'" 2>&1 | grep -v NOTICE
  (env DATABASE_URL=$URL BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 TRUST_PROXY=1 "$@" ./target/debug/erp >/tmp/m.log 2>&1 &); sleep 3
  echo "################ $section  ($*)"; python3 /tmp/mfa_test.py $section; }
run main LOGIN_BLOCK_SECS=3
run enforce REQUIRE_MFA=admin,manager
run idle IDLE_TIMEOUT_SECS=4
pkill erp
