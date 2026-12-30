BEGIN;
CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT NOT NULL, phone TEXT UNIQUE NOT NULL, credit_limit INTEGER NOT NULL DEFAULT 0);
ALTER TABLE sales ADD COLUMN customer_id INTEGER REFERENCES customers(id);
-- credit: amount the customer owes for this sale (no money taken)
ALTER TABLE sales ADD COLUMN credit INTEGER NOT NULL DEFAULT 0;
CREATE INDEX sales_customer ON sales(customer_id);
CREATE TABLE repayments(id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), amount INTEGER NOT NULL CHECK(amount>0),
  method TEXT NOT NULL CHECK(method IN ('cash','mpesa','bank')), shift_id INTEGER REFERENCES shifts(id), user_id INTEGER NOT NULL,
  at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE redemptions(id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), points INTEGER NOT NULL CHECK(points>0),
  user_id INTEGER NOT NULL, at TEXT NOT NULL DEFAULT (datetime('now')));
PRAGMA user_version=13;
COMMIT;
