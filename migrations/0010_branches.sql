-- Shop branches. Everything that already exists belongs to branch 1.
CREATE TABLE IF NOT EXISTS branches (
    id      BIGSERIAL PRIMARY KEY,
    name    TEXT NOT NULL UNIQUE,
    address TEXT,
    active  BOOLEAN NOT NULL DEFAULT TRUE
);
INSERT INTO branches (name) VALUES ('Main') ON CONFLICT (name) DO NOTHING;
ALTER TABLE users ADD COLUMN IF NOT EXISTS branch_id BIGINT NOT NULL DEFAULT 1 REFERENCES branches(id);
ALTER TABLE stock_movements ADD COLUMN IF NOT EXISTS branch_id BIGINT NOT NULL DEFAULT 1 REFERENCES branches(id);
ALTER TABLE sales ADD COLUMN IF NOT EXISTS branch_id BIGINT NOT NULL DEFAULT 1 REFERENCES branches(id);
ALTER TABLE purchase_orders ADD COLUMN IF NOT EXISTS branch_id BIGINT NOT NULL DEFAULT 1 REFERENCES branches(id);
CREATE INDEX IF NOT EXISTS idx_mov_branch_product ON stock_movements(branch_id, product_id);
