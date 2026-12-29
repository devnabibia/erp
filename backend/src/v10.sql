BEGIN;
-- per: 1 = sold each; 1000 = sold by weight (stock and qty in grams, price per kg)
ALTER TABLE products ADD COLUMN per INTEGER NOT NULL DEFAULT 1;
ALTER TABLE products ADD COLUMN promo_buy INTEGER NOT NULL DEFAULT 0;
ALTER TABLE products ADD COLUMN promo_free INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sale_items ADD COLUMN amount INTEGER NOT NULL DEFAULT 0;
UPDATE sale_items SET amount=price*qty;
PRAGMA user_version=10;
COMMIT;
