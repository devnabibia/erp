CREATE TABLE IF NOT EXISTS staff_shifts (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id),
  started_at TEXT NOT NULL DEFAULT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'),
  ended_at TEXT,
  start_note TEXT,
  end_note TEXT,
  CHECK (ended_at IS NULL OR ended_at >= started_at)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_shift_per_user ON staff_shifts(user_id) WHERE ended_at IS NULL;
CREATE INDEX IF NOT EXISTS staff_shifts_started_idx ON staff_shifts(started_at DESC);
