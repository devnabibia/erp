-- Inventory is now posted when goods are received (Dr 1200, Cr 2050); the supplier bill moves 2050 to payables.
-- Stop the old app before running this: it does not accrue receipts and debits inventory again when billing.

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM gl_accounts WHERE code = '2050') THEN
    RAISE EXCEPTION 'account code 2050 is already in use; give that account another code, then re-run the migration';
  END IF;
END $$;

INSERT INTO gl_accounts(code,name,account_type,is_system)
VALUES ('2050','Goods received not invoiced','liability',TRUE);

-- Accrue everything already received but not yet billed, one entry per purchase order, dated today.
-- Billed orders are left alone: their bill already posted the inventory.
INSERT INTO journal_entries(entry_date,description,reference,created_by,source_type,source_id)
SELECT CURRENT_DATE,
       'Unbilled goods received on purchase order #' || po.id,
       'po-accrual:' || po.id,
       (SELECT id FROM users ORDER BY (role = 'admin') DESC, id LIMIT 1),
       'po_accrual_backfill', po.id
FROM purchase_orders po
WHERE NOT EXISTS (SELECT 1 FROM supplier_bills b WHERE b.purchase_order_id = po.id)
  AND (SELECT SUM(l.received_qty * l.unit_cost_cents) FROM purchase_order_lines l WHERE l.po_id = po.id) > 0;

INSERT INTO journal_lines(journal_entry_id,account_id,debit_cents,credit_cents)
SELECT j.id, a.id,
       CASE WHEN a.code = '1200' THEN t.amount ELSE 0 END,
       CASE WHEN a.code = '2050' THEN t.amount ELSE 0 END
FROM journal_entries j
JOIN (SELECT po_id, SUM(received_qty * unit_cost_cents)::BIGINT AS amount
      FROM purchase_order_lines GROUP BY po_id) t ON t.po_id = j.source_id
JOIN gl_accounts a ON a.code IN ('1200','2050')
WHERE j.source_type = 'po_accrual_backfill';
