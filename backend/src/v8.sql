BEGIN;
ALTER TABLE sales ADD COLUMN request_key TEXT;
CREATE UNIQUE INDEX sales_request ON sales(user_id,request_key);
PRAGMA user_version=8;
COMMIT;
