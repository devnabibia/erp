ALTER TABLE sale_lines ADD COLUMN unit_cost_cents BIGINT NOT NULL DEFAULT 0 CHECK (unit_cost_cents >= 0);
-- Historical values are estimates because checkout-time cost was not previously retained.
UPDATE sale_lines sl SET unit_cost_cents=p.cost_cents FROM products p
WHERE p.id=sl.product_id AND sl.unit_cost_cents=0 AND p.cost_cents>0;
INSERT INTO gl_accounts(code,name,account_type,is_system)
VALUES ('6100','Inventory shrinkage','expense',TRUE) ON CONFLICT(code) DO NOTHING;