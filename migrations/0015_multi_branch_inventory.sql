-- Multi-branch inventory foundation. Existing stock remains in the Main branch.
CREATE TABLE IF NOT EXISTS branches (
  id BIGSERIAL PRIMARY KEY,
  code TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  address TEXT,
  active BOOLEAN NOT NULL DEFAULT TRUE,
  created_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
);

INSERT INTO branches (id, code, name)
VALUES (1, 'MAIN', 'Main Branch')
ON CONFLICT (id) DO NOTHING;

SELECT setval(pg_get_serial_sequence('branches','id'),
              GREATEST((SELECT COALESCE(MAX(id),1) FROM branches), 1));

ALTER TABLE stock_movements ADD COLUMN IF NOT EXISTS branch_id BIGINT;
UPDATE stock_movements SET branch_id = 1 WHERE branch_id IS NULL;
ALTER TABLE stock_movements ALTER COLUMN branch_id SET DEFAULT 1;
ALTER TABLE stock_movements ALTER COLUMN branch_id SET NOT NULL;
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'stock_movements_branch_id_fkey') THEN
    ALTER TABLE stock_movements ADD CONSTRAINT stock_movements_branch_id_fkey
      FOREIGN KEY (branch_id) REFERENCES branches(id);
  END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_stock_movements_branch_product
  ON stock_movements(branch_id, product_id, id DESC);

CREATE TABLE IF NOT EXISTS stock_transfers (
  id BIGSERIAL PRIMARY KEY,
  from_branch_id BIGINT NOT NULL REFERENCES branches(id),
  to_branch_id BIGINT NOT NULL REFERENCES branches(id),
  status TEXT NOT NULL DEFAULT 'completed' CHECK (status IN ('completed')),
  note TEXT,
  created_by BIGINT REFERENCES users(id),
  created_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'),
  CHECK (from_branch_id <> to_branch_id)
);
