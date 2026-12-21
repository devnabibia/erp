CREATE TABLE IF NOT EXISTS warehouses (
  id BIGSERIAL PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  address TEXT,
  active BOOLEAN NOT NULL DEFAULT TRUE,
  is_default BOOLEAN NOT NULL DEFAULT FALSE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
INSERT INTO warehouses (name, is_default)
VALUES ('Main Store', TRUE)
ON CONFLICT (name) DO NOTHING;
CREATE UNIQUE INDEX IF NOT EXISTS idx_one_default_warehouse ON warehouses(is_default) WHERE is_default;
ALTER TABLE stock_movements ADD COLUMN IF NOT EXISTS warehouse_id BIGINT REFERENCES warehouses(id);
UPDATE stock_movements
SET warehouse_id = (SELECT id FROM warehouses WHERE is_default = TRUE LIMIT 1)
WHERE warehouse_id IS NULL;
ALTER TABLE stock_movements ALTER COLUMN warehouse_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS idx_stock_movements_warehouse_product ON stock_movements(warehouse_id, product_id);
