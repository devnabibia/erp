#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; B=localhost:3000; URL=postgres://erp:erp@localhost/erp
psqla(){ su postgres -c "psql -d erp -qAtc \"$1\""; }
pkill erp 2>/dev/null; sleep 1; su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp' -c 'CREATE DATABASE erp OWNER erp'" 2>/dev/null
(env DATABASE_URL=$URL BIND=127.0.0.1:3000 ADMIN_PASSWORD=adminpass123 TRUST_PROXY=1 ./target/debug/erp >/tmp/h.log 2>&1 &); sleep 3
t(){ curl -s -o /dev/null -w '%{time_total}\n' $J -H "X-Real-IP: 10.1.$((RANDOM%250)).$((RANDOM%250+1))" -d "{\"username\":\"$1\",\"password\":\"wrongpassword\"}" $B/login; }
med(){ sort -n | awk '{a[NR]=$1} END{printf "%.0f ms", a[int((NR+1)/2)]*1000}'; }
for i in 1 2 3; do t admin >/dev/null; t nosuchuser$i >/dev/null; done   # warm up
K=$(for i in $(seq 1 15); do t admin; done | med); U=$(for i in $(seq 1 15); do t "nosuchuser$RANDOM"; done | med)
echo "== timing (median of 15): existing user, wrong password = $K | unknown user = $U"
echo "(without the equaliser an unknown user would return in a few ms; the two should now be close)"
echo "== session cleanup"
AT=$(curl -s $J -d '{"username":"admin","password":"adminpass123"}' $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])')
psqla "insert into sessions(token_hash, user_id, expires_at) values ('expired-1',1, now() - interval '1 hour'),('expired-2',1, now() - interval '3 days'),('alive-1',1, now() + interval '2 hours')"
echo "before restart: $(psqla "select count(*) from sessions") sessions ($(psqla "select count(*) from sessions where expires_at < now()") expired)"
pkill erp; sleep 1; (env DATABASE_URL=$URL BIND=127.0.0.1:3000 ./target/debug/erp >/tmp/h.log 2>&1 &); sleep 3
echo "after start:    $(psqla "select count(*) from sessions") sessions ($(psqla "select count(*) from sessions where expires_at < now()") expired)  (want expired=0, live ones kept)"
echo "live token still works: $(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $AT" $B/me)"
pkill erp
