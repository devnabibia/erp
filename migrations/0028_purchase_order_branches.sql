-- Assign each purchase order to one receiving branch so managers cannot
-- enumerate or receive another branch's orders.
ALTER TABLE purchase_orders
  ADD COLUMN IF NOT EXISTS branch_id BIGINT REFERENCES branches(id);

-- Backfill orders whose historical receipts all went to one branch. Mixed or
-- never-received legacy orders remain unassigned and are visible to business admins.
UPDATE purchase_orders po
SET branch_id = (
  SELECT MIN(sm.branch_id)
  FROM stock_movements sm
  WHERE sm.kind = 'purchase' AND sm.ref_id = po.id
  GROUP BY sm.ref_id
  HAVING COUNT(DISTINCT sm.branch_id) = 1
)
WHERE po.branch_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_purchase_orders_branch_created
  ON purchase_orders(branch_id, id DESC);
