BEGIN;
-- cash_part: cash taken on a sale whose main method is M-Pesa or card
ALTER TABLE sales ADD COLUMN cash_part INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mpesa ADD COLUMN cash INTEGER NOT NULL DEFAULT 0;
CREATE TABLE orders(id INTEGER PRIMARY KEY, supplier_id INTEGER NOT NULL REFERENCES suppliers(id),
  product_id INTEGER NOT NULL REFERENCES products(id), branch_id INTEGER NOT NULL, qty INTEGER NOT NULL CHECK(qty>0),
  unit_cost INTEGER NOT NULL CHECK(unit_cost>=0), status TEXT NOT NULL DEFAULT 'open', at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE supplier_payments(id INTEGER PRIMARY KEY, supplier_id INTEGER NOT NULL REFERENCES suppliers(id),
  amount INTEGER NOT NULL CHECK(amount>0), method TEXT NOT NULL CHECK(method IN ('till','mpesa','bank')),
  shift_id INTEGER REFERENCES shifts(id), user_id INTEGER NOT NULL, at TEXT NOT NULL DEFAULT (datetime('now')));
PRAGMA user_version=11;
COMMIT;
