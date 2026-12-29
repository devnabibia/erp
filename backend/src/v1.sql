BEGIN;
CREATE TABLE branches(id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL);
INSERT INTO branches VALUES(1,'Main');
CREATE TABLE stock(branch_id INTEGER NOT NULL REFERENCES branches(id), product_id INTEGER NOT NULL REFERENCES products(id),
  qty INTEGER NOT NULL CHECK(qty>=0), PRIMARY KEY(branch_id,product_id));
INSERT INTO stock SELECT 1,id,stock FROM products;
CREATE TABLE shifts(id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id),
  branch_id INTEGER NOT NULL REFERENCES branches(id), float INTEGER NOT NULL, opened_at TEXT NOT NULL DEFAULT (datetime('now')),
  closed_at TEXT, counted INTEGER, expected INTEGER);
CREATE UNIQUE INDEX one_open_shift ON shifts(user_id) WHERE closed_at IS NULL;
ALTER TABLE users ADD COLUMN branch_id INTEGER NOT NULL DEFAULT 1;
ALTER TABLE sales ADD COLUMN branch_id INTEGER NOT NULL DEFAULT 1;
ALTER TABLE sales ADD COLUMN shift_id INTEGER;
ALTER TABLE purchases ADD COLUMN branch_id INTEGER NOT NULL DEFAULT 1;
ALTER TABLE moves ADD COLUMN branch_id INTEGER NOT NULL DEFAULT 1;
DROP TRIGGER sold;
DROP TRIGGER received;
CREATE TRIGGER sold AFTER INSERT ON sale_items BEGIN
  INSERT INTO moves(product_id,qty,reason,branch_id) SELECT NEW.product_id,-NEW.qty,'Sale #'||id,branch_id FROM sales WHERE id=NEW.sale_id; END;
CREATE TRIGGER received AFTER INSERT ON purchases BEGIN
  INSERT INTO moves(product_id,qty,reason,branch_id) VALUES(NEW.product_id,NEW.qty,'Purchase #'||NEW.id,NEW.branch_id); END;
PRAGMA user_version=1;
COMMIT;
