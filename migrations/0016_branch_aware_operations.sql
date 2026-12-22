-- Record the branch owning each sale and let receiving/adjustments target a branch.
ALTER TABLE sales ADD COLUMN IF NOT EXISTS branch_id BIGINT REFERENCES branches(id);
UPDATE sales SET branch_id=1 WHERE branch_id IS NULL;
ALTER TABLE sales ALTER COLUMN branch_id SET DEFAULT 1;
ALTER TABLE sales ALTER COLUMN branch_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sales_branch_created ON sales(branch_id, id DESC);
