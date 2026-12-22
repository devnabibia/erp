-- Track cumulative quantities received for each purchase-order line.
ALTER TABLE purchase_order_lines
  ADD COLUMN received_qty BIGINT NOT NULL DEFAULT 0 CHECK (received_qty >= 0 AND received_qty <= qty);

-- Existing fully received orders remain complete; their historical line quantities
-- are treated as received because the old workflow received every line atomically.
UPDATE purchase_order_lines pol
SET received_qty = pol.qty
FROM purchase_orders po
WHERE po.id = pol.po_id AND po.status = 'received';
