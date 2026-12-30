BEGIN;
ALTER TABLE mpesa ADD COLUMN customer_id INTEGER;
-- ref groups the lines of one purchase order
ALTER TABLE orders ADD COLUMN ref INTEGER NOT NULL DEFAULT 0;
UPDATE orders SET ref=id;
PRAGMA user_version=14;
COMMIT;
