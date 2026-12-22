#!/bin/bash
cd /home/claude/erp
CADDY=/tmp/mm/root/envs/cd/bin/caddy; export XDG_DATA_HOME=/tmp/caddydata XDG_CONFIG_HOME=/tmp/caddycfg; mkdir -p $XDG_DATA_HOME $XDG_CONFIG_HOME
J='-H content-type:application/json'; URL=postgres://erp:erp@localhost/erp
psqla(){ su postgres -c "psql -d erp -qAtc \"$1\""; }
echo "== validate the shipped Caddyfile exactly as written"
$CADDY validate --config deploy/Caddyfile --adapter caddyfile 2>&1 | tail -2
echo "== run it for real (only the hostname swapped; local CA instead of Let's Encrypt)"
{ printf '{\n\tadmin off\n\tskip_install_trust\n\tauto_https disable_redirects\n}\n'; sed 's/^erp.example.com {/localhost:8444 {/' deploy/Caddyfile; } > /tmp/Caddyfile.test
pkill caddy 2>/dev/null; pkill erp 2>/dev/null; sleep 1
(nohup $CADDY run --config /tmp/Caddyfile.test --adapter caddyfile >/tmp/caddy.log 2>&1 &)
su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp'" 2>&1 | grep -v NOTICE
(env DATABASE_URL=$URL BIND=127.0.0.1:3000 TRUST_PROXY=1 ADMIN_PASSWORD=adminpass123 ./target/debug/erp >/tmp/caddy_app.log 2>&1 &); sleep 5
S=https://localhost:8444
echo "== through Caddy (TLS)"
curl -sk -D - -o /dev/null $S/ | tr -d '\r' | grep -i -E "^(HTTP|strict-transport|content-security|x-frame|server|via)" | cut -c1-90
echo "login through the proxy: $(curl -sk -o /dev/null -w '%{http_code}' $J -d '{"username":"admin","password":"adminpass123"}' $S/login)"
echo "== forged client address is overwritten"
for i in 1 2 3; do curl -sk -o /dev/null -H "X-Real-IP: 6.6.6.6" -H "X-Forwarded-For: 7.7.7.7" $J -d "{\"username\":\"admin\",\"password\":\"bad$i\"}" $S/login; done
echo "audit ip: $(psqla "select string_agg(distinct details->>'ip', ',') from audit_log where action='login.failed'")  (want 127.0.0.1, never 6.6.6.6 or 7.7.7.7)"
echo "== body cap (256KB in the Caddyfile): 300 KB -> $(python3 -c 'print("{\"name\":\""+"x"*300000+"\"}")' | curl -sk -o /dev/null -w '%{http_code}' $J --data-binary @- $S/login)  (413, or 502 on older Caddy)"
echo "== the app is not reachable except through the proxy only if it binds to localhost: BIND=$(grep -o 'BIND=[^ ]*' /proc/$(pgrep -n erp)/environ 2>/dev/null | head -1 || true) $(ss -ltn 2>/dev/null | grep ':3000' | awk '{print $4}')"
pkill caddy; pkill erp
