BEGIN;
CREATE TABLE batches(id INTEGER PRIMARY KEY, branch_id INTEGER NOT NULL, product_id INTEGER NOT NULL REFERENCES products(id),
  expiry TEXT NOT NULL, qty INTEGER NOT NULL CHECK(qty>0));
CREATE INDEX batches_product ON batches(branch_id,product_id);
PRAGMA user_version=12;
COMMIT;
