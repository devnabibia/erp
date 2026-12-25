-- Data integrity checks. Every row is (check, violations); anything above 0 is a problem.
-- Run against production any time:  psql "$DATABASE_URL" -At -F'|' -f scripts/integrity.sql
-- verify-restore.sh runs it against a freshly restored backup.
\set QUIET on
SET search_path TO erp;
SELECT 'products with negative stock', COUNT(*) FROM (
  SELECT p.id FROM products p JOIN stock_movements m ON m.product_id = p.id GROUP BY p.id HAVING SUM(m.qty) < 0) t
UNION ALL
SELECT 'sales whose lines do not add up to the subtotal', COUNT(*) FROM sales s
  WHERE s.subtotal_cents <> COALESCE((SELECT SUM(qty * unit_price_cents) FROM sale_lines WHERE sale_id = s.id), 0)
UNION ALL
SELECT 'sales where total <> subtotal - discount', COUNT(*) FROM sales WHERE total_cents <> subtotal_cents - discount_cents
UNION ALL
SELECT 'sales with no lines', COUNT(*) FROM sales s WHERE NOT EXISTS (SELECT 1 FROM sale_lines WHERE sale_id = s.id)
UNION ALL
SELECT 'sales without exactly one matching stock-out per line', COUNT(*) FROM sale_lines l
  WHERE (SELECT COALESCE(SUM(-qty), 0) FROM stock_movements WHERE kind = 'sale' AND ref_id = l.sale_id AND product_id = l.product_id)
      <> (SELECT SUM(qty) FROM sale_lines WHERE sale_id = l.sale_id AND product_id = l.product_id)
UNION ALL
SELECT 'returns of more units than were sold', COUNT(*) FROM (
  SELECT r.sale_id, rl.product_id FROM sale_return_lines rl JOIN sale_returns r ON r.id = rl.return_id
  GROUP BY r.sale_id, rl.product_id
  HAVING SUM(rl.qty) > (SELECT COALESCE(SUM(qty), 0) FROM sale_lines sl WHERE sl.sale_id = r.sale_id AND sl.product_id = rl.product_id)) t
UNION ALL
SELECT 'returns whose refund <> sum of their lines', COUNT(*) FROM sale_returns r
  WHERE r.refund_cents <> COALESCE((SELECT SUM(refund_cents) FROM sale_return_lines WHERE return_id = r.id), 0)
UNION ALL
SELECT 'closed tills whose stored expected cash is wrong', COUNT(*) FROM cash_sessions c
  WHERE c.closed_at IS NOT NULL AND c.expected_cash_cents <> c.opening_float_cents
      + COALESCE((SELECT SUM(total_cents) FROM sales WHERE session_id = c.id AND payment_method = 'cash'), 0)
      - COALESCE((SELECT SUM(r.refund_cents) FROM sale_returns r JOIN sales s ON s.id = r.sale_id WHERE r.session_id = c.id AND s.payment_method = 'cash'), 0)
      + COALESCE((SELECT SUM(amount_cents) FROM cash_movements WHERE session_id = c.id), 0)
UNION ALL
SELECT 'closed tills whose variance <> counted - expected', COUNT(*) FROM cash_sessions
  WHERE closed_at IS NOT NULL AND variance_cents <> counted_cash_cents - expected_cash_cents
UNION ALL
SELECT 'users with more than one open till', COUNT(*) FROM (
  SELECT user_id FROM cash_sessions WHERE closed_at IS NULL GROUP BY user_id HAVING COUNT(*) > 1) t
UNION ALL
SELECT 'migrations that did not apply cleanly', COUNT(*) FROM _sqlx_migrations WHERE NOT success
UNION ALL
SELECT 'audit log protection missing or disabled (append-only triggers)', CASE WHEN (
  SELECT COUNT(*) FROM pg_trigger WHERE tgrelid = 'audit_log'::regclass AND NOT tgisinternal
    AND tgname IN ('audit_log_no_change', 'audit_log_no_truncate') AND tgenabled = 'O') = 2 THEN 0 ELSE 1 END
UNION ALL
SELECT 'goods received not invoiced differs from unbilled receipts', CASE
  WHEN NOT EXISTS (SELECT 1 FROM gl_accounts WHERE code = '2050') THEN 0
  WHEN (SELECT COALESCE(SUM(l.credit_cents - l.debit_cents), 0) FROM journal_lines l
          JOIN gl_accounts a ON a.id = l.account_id WHERE a.code = '2050')
     = (SELECT COALESCE(SUM(l.received_qty * l.unit_cost_cents), 0) FROM purchase_order_lines l
          WHERE NOT EXISTS (SELECT 1 FROM supplier_bills b WHERE b.purchase_order_id = l.po_id)) THEN 0 ELSE 1 END
UNION ALL
SELECT 'stock totals that differ from the movement history', COUNT(*) FROM (
  SELECT product_id, branch_id, SUM(qty) q FROM stock_movements GROUP BY 1, 2) h
  FULL JOIN stock_balances b USING (product_id, branch_id) WHERE COALESCE(h.q, 0) <> COALESCE(b.qty, 0)
UNION ALL
SELECT 'no active admin user', CASE WHEN EXISTS (SELECT 1 FROM users WHERE role = 'admin' AND active) THEN 0 ELSE 1 END;
