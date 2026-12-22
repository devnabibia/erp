-- Harden the append-only audit trigger function and index foreign-key columns flagged by Supabase advisors.
-- The ERP backend uses the private erp schema; this does not grant access to Supabase API roles.
ALTER FUNCTION erp.audit_log_immutable() SET search_path = pg_catalog, erp;

CREATE INDEX IF NOT EXISTS idx_business_expenses_user ON business_expenses(user_id);
CREATE INDEX IF NOT EXISTS idx_cash_movements_user ON cash_movements(user_id);
CREATE INDEX IF NOT EXISTS idx_cash_sessions_closed_by ON cash_sessions(closed_by);
CREATE INDEX IF NOT EXISTS idx_invoice_payments_received_by ON invoice_payments(received_by);
CREATE INDEX IF NOT EXISTS idx_invoices_created_by ON invoices(created_by);
CREATE INDEX IF NOT EXISTS idx_invoices_customer_id ON invoices(customer_id);
CREATE INDEX IF NOT EXISTS idx_purchase_order_lines_product ON purchase_order_lines(product_id);
CREATE INDEX IF NOT EXISTS idx_purchase_orders_supplier ON purchase_orders(supplier_id);
CREATE INDEX IF NOT EXISTS idx_sale_returns_user ON sale_returns(user_id);
CREATE INDEX IF NOT EXISTS idx_sales_user ON sales(user_id);
CREATE INDEX IF NOT EXISTS idx_stock_transfers_created_by ON stock_transfers(created_by);
CREATE INDEX IF NOT EXISTS idx_stock_transfers_from_branch ON stock_transfers(from_branch_id);
CREATE INDEX IF NOT EXISTS idx_stock_transfers_to_branch ON stock_transfers(to_branch_id);
CREATE INDEX IF NOT EXISTS idx_supplier_bill_payments_paid_by ON supplier_bill_payments(paid_by);
CREATE INDEX IF NOT EXISTS idx_supplier_bills_created_by ON supplier_bills(created_by);
CREATE INDEX IF NOT EXISTS idx_supplier_bills_supplier ON supplier_bills(supplier_id);
