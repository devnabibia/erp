J='-H content-type:application/json'; B=localhost:3000
full(){ curl -s $J -d "{\"username\":\"$1\",\"password\":\"$2\"}" $B/login | python3 -c 'import sys,json;print(json.load(sys.stdin)["token"])'; }
AT=$(full admin adminpass123); A="Authorization: Bearer $AT"
curl -s -H "$A" $J -d '{"username":"cash1","password":"cashierpass1","role":"cashier"}' $B/users >/dev/null; CT=$(full cash1 cashierpass1); C="Authorization: Bearer $CT"
curl -s -H "$A" $J -d '{"sku":"COLA","name":"Cola","price_cents":150}' $B/products >/dev/null
curl -s -H "$A" $J -d '{"sku":"CHIP","name":"<i>Chips</i>","price_cents":250}' $B/products >/dev/null
curl -s -H "$A" $J -d '{"product_id":1,"qty":100}' $B/inventory/adjust >/dev/null; curl -s -H "$A" $J -d '{"product_id":2,"qty":100}' $B/inventory/adjust >/dev/null
curl -s -H "$A" $J -d '{"name":"Amina"}' $B/customers >/dev/null
s(){ curl -s -o /dev/null -H "$C" $J -d "$1" $B/sales; }
s '{"payment_method":"cash","lines":[{"product_id":1,"qty":2}]}'
s '{"customer_id":1,"payment_method":"card","discount_cents":50,"lines":[{"product_id":2,"qty":1},{"product_id":1,"qty":1}]}'
s '{"payment_method":"cash","lines":[{"product_id":2,"qty":4}]}'
curl -s -o /dev/null -H "$A" $J -d '{"lines":[{"product_id":2,"qty":1}]}' $B/sales/2/returns
su postgres -c "psql -d erp -qAtc \"update sales set created_at='2026-12-10 10:00:00' where id=1; update sales set created_at='2026-12-12 23:59:59' where id=2; update sale_returns set created_at='2026-12-13 00:00:00' where id=1;\""
