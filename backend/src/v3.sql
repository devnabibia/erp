BEGIN;
CREATE TABLE mpesa(checkout_id TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id), phone TEXT NOT NULL,
  amount INTEGER NOT NULL, items TEXT NOT NULL, failed TEXT, sale_id INTEGER REFERENCES sales(id),
  at TEXT NOT NULL DEFAULT (datetime('now')));
PRAGMA user_version=3;
COMMIT;
