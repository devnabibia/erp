BEGIN;
CREATE TABLE expenses(id INTEGER PRIMARY KEY, branch_id INTEGER NOT NULL REFERENCES branches(id),
  user_id INTEGER NOT NULL REFERENCES users(id), category TEXT NOT NULL, note TEXT NOT NULL,
  amount INTEGER NOT NULL CHECK(amount>0), method TEXT NOT NULL CHECK(method IN ('till','mpesa','bank')),
  shift_id INTEGER REFERENCES shifts(id), cancelled INTEGER NOT NULL DEFAULT 0, at TEXT NOT NULL DEFAULT (datetime('now')));
PRAGMA user_version=5;
COMMIT;
