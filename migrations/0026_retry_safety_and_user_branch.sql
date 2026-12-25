-- One row per client-supplied Idempotency-Key, written in the same transaction as the change it protects.
CREATE TABLE idempotency_keys (
  user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  key          TEXT NOT NULL,
  request_hash TEXT NOT NULL,
  ref_id       BIGINT,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, key)
);
CREATE INDEX idx_idempotency_created ON idempotency_keys(created_at);

-- NULL = may sell from any branch (the behaviour before this column existed).
ALTER TABLE users ADD COLUMN branch_id BIGINT REFERENCES branches(id);
