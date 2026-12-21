#!/bin/bash
cd /home/claude/erp
J='-H content-type:application/json'; URL=postgres://erp:erp@localhost/erp
psqla(){ su postgres -c "psql -d erp -qAtc \"$1\""; }
pkill nginx 2>/dev/null; pkill erp 2>/dev/null; sleep 1
mkdir -p /tmp/ng && cd /tmp/ng
openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -days 2 -subj "/CN=localhost" >/dev/null 2>&1
# the deployed file, with only ports / names / certs swapped for the sandbox
sed -e 's/listen 80;/listen 8080;/' -e 's/listen 443 ssl;/listen 8443 ssl;/' -e 's/server_name erp.example.com;/server_name localhost;/' \
    -e "s#/etc/letsencrypt/live/erp.example.com/fullchain.pem#/tmp/ng/cert.pem#" -e "s#/etc/letsencrypt/live/erp.example.com/privkey.pem#/tmp/ng/key.pem#" \
    /home/claude/erp/deploy/nginx-erp.conf > /tmp/ng/erp.conf
cat > /tmp/ng/nginx.conf <<EOF
pid /tmp/ng/nginx.pid; error_log /tmp/ng/error.log; events {}
http { access_log /tmp/ng/access.log; include /tmp/ng/erp.conf; }
EOF
echo "nginx -t: $(nginx -t -c /tmp/ng/nginx.conf 2>&1 | tr '\n' ' ')"
nginx -c /tmp/ng/nginx.conf; sleep 1
cd /home/claude/erp
su postgres -c "psql -qc 'DROP DATABASE IF EXISTS erp WITH (FORCE)' -c 'CREATE DATABASE erp OWNER erp'" 2>&1 | grep -v NOTICE
(env DATABASE_URL=$URL BIND=127.0.0.1:3000 TRUST_PROXY=1 ADMIN_PASSWORD=adminpass123 ./target/debug/erp >/tmp/ng/app.log 2>&1 &); sleep 3
S=https://localhost:8443
echo "== TLS + headers through nginx"
curl -sk -D - -o /dev/null $S/ | tr -d '\r' | grep -i -E "^(HTTP|strict-transport|content-security|x-frame|server)" | cut -c1-90
echo "same request straight to the app (no proxy header): HSTS present? $(curl -s -D - -o /dev/null localhost:3000/ | grep -ci strict-transport) (want 0: it only appears when the proxy says the request was https)"
echo "== http -> https redirect: $(curl -s -o /dev/null -w '%{http_code} -> %{redirect_url}' http://localhost:8080/x)"
echo "== client address can't be forged through the proxy"
for i in 1 2 3 4; do curl -sk -o /dev/null -H "X-Real-IP: 6.6.6.6" -H "X-Forwarded-For: 7.7.7.7" $J -d "{\"username\":\"admin\",\"password\":\"bad$i\"}" $S/login; done
echo "audit ip for those attempts: $(psqla "select string_agg(distinct details->>'ip', ',') from audit_log where action='login.failed'")  (want 127.0.0.1 = what nginx saw; never 6.6.6.6 / 7.7.7.7)"
echo "== nginx login rate limit (30/min, burst 10): 40 rapid requests"
R=$(for i in $(seq 1 40); do curl -sk -o /tmp/ng/b.txt -w '%{http_code}' $J -H "X-Real-IP: x" -d "{\"username\":\"u$i\",\"password\":\"x\"}" $S/login; echo " $(head -c 12 /tmp/ng/b.txt | tr -d '\n<')"; done | sort | uniq -c | sort -rn); echo "$R"
echo "(HTML-bodied 429 = answered by nginx before reaching the app; JSON 429 = the app's own limiter)"
echo "== body cap: 300 KB -> $(python3 -c 'print("{\"name\":\""+"x"*300000+"\"}")' | curl -sk -o /dev/null -w '%{http_code}' $J --data-binary @- $S/customers)  (413)"
echo "== slow client: opens a connection, sends half a request, waits 12 s"
python3 - <<'EOF'
import socket,ssl,time
c=ssl.create_default_context(); c.check_hostname=False; c.verify_mode=ssl.CERT_NONE
s=c.wrap_socket(socket.create_connection(('127.0.0.1',8443)),server_hostname='localhost'); s.send(b"GET / HTTP/1.1\r\nHost: localhost\r\n"); t=time.time()
s.settimeout(15)
try: data=s.recv(200)
except Exception as e: data=b'closed/'+type(e).__name__.encode()
print("   server reaction after %.1fs: %s"%(time.time()-t, data.split(b'\r\n')[0].decode(errors='replace')))
EOF
pkill nginx; pkill erp