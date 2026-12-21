J='-H content-type:application/json'; B=localhost:3000
full(){ curl -s $J -d "{\"username\":\"$1\",\"password\":\"$2\"}" $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'; }
AT=$(full admin adminpass123); A="Authorization: Bearer $AT"
curl -s -H "$A" $J -d '{"username":"cash1","password":"cashierpass1","role":"cashier"}' $B/users >/dev/null
curl -s -H "$A" $J -d '{"username":"mgr1","password":"managerpass1","role":"manager"}' $B/users >/dev/null
MT=$(full mgr1 managerpass1); M="Authorization: Bearer $MT"; CT=$(full cash1 cashierpass1); C="Authorization: Bearer $CT"
curl -s -H "$M" $J -d '{"sku":"COLA","name":"Cola","price_cents":150}' $B/products >/dev/null
curl -s -H "$M" $J -d '{"product_id":1,"qty":10}' $B/inventory/adjust >/dev/null
curl -s -H "$C" $J -d '{"opening_float_cents":10000}' $B/till/open >/dev/null
curl -s -H "$C" $J -d '{"payment_method":"cash","lines":[{"product_id":1,"qty":1}]}' $B/sales >/dev/null
curl -s -X PATCH -H "$M" $J -d '{"price_cents":175}' $B/products/1 >/dev/null
# the server runs with TRUST_PROXY=1 here, so each attempt can come from its own address and none is rate limited
for i in $(seq 55); do curl -s -o /dev/null -H "X-Real-IP: 10.9.0.$i" $J -d "{\"username\":\"ghost$i\",\"password\":\"x\"}" $B/login; done
curl -s -o /dev/null -H "X-Real-IP: 10.9.1.1" $J -d '{"username":"<img src=x onerror=alert(1)>","password":"x"}' $B/login
