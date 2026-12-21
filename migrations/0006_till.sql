-- Till (cash drawer) sessions. A session belongs to one user; sales and refunds made while it is open are linked to it.
CREATE TABLE IF NOT EXISTS cash_sessions (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id),
  opened_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'),
  opening_float_cents BIGINT NOT NULL CHECK (opening_float_cents >= 0),
  closed_at TEXT,
  counted_cash_cents BIGINT,
  expected_cash_cents BIGINT,
  variance_cents BIGINT,
  note TEXT
);
-- At most one open till per user.
CREATE UNIQUE INDEX IF NOT EXISTS idx_one_open_till ON cash_sessions(user_id) WHERE closed_at IS NULL;
-- Paid in (+) / paid out (-) of the drawer outside of sales, e.g. petty cash.
CREATE TABLE IF NOT EXISTS cash_movements (
  id BIGSERIAL PRIMARY KEY,
  session_id BIGINT NOT NULL REFERENCES cash_sessions(id),
  user_id BIGINT NOT NULL REFERENCES users(id),
  amount_cents BIGINT NOT NULL CHECK (amount_cents <> 0),
  reason TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
);
ALTER TABLE sales ADD COLUMN IF NOT EXISTS session_id BIGINT REFERENCES cash_sessions(id);
ALTER TABLE sale_returns ADD COLUMN IF NOT EXISTS session_id BIGINT REFERENCES cash_sessions(id);
CREATE INDEX IF NOT EXISTS idx_sales_session ON sales(session_id);
CREATE INDEX IF NOT EXISTS idx_returns_session ON sale_returns(session_id);
CREATE INDEX IF NOT EXISTS idx_movements_session ON cash_movements(session_id);
