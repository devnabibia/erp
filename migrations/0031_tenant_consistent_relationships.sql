-- Enforce tenant-consistent relationships at the database boundary.
-- All existing rows were assigned to legacy business 1 by migration 0030.
-- NOT VALID is used for creation so the constraint is installed atomically;
-- validation below confirms historical rows before the migration completes.

DO $$
DECLARE t TEXT;
BEGIN
  FOREACH t IN ARRAY ARRAY[
    'users','branches','products','suppliers','customers','stock_transfers',
    'purchase_orders','purchase_order_lines','sales','sale_returns',
    'cash_sessions','cash_movements','staff_shifts','business_expenses',
    'invoices','invoice_payments','supplier_bills','supplier_bill_payments',
    'gl_accounts','journal_entries','journal_lines','audit_log'
  ] LOOP
    IF NOT EXISTS (
      SELECT 1 FROM pg_constraint
      WHERE conrelid = to_regclass('erp.' || t)
        AND conname = t || '_id_business_key'
    ) THEN
      EXECUTE format('ALTER TABLE %I ADD CONSTRAINT %I UNIQUE (id, business_id)', t, t || '_id_business_key');
    END IF;
  END LOOP;
END $$;

DO $$
DECLARE r RECORD;
BEGIN
  FOR r IN SELECT * FROM (VALUES
    ('users','branches','branch_id','id','users_branch_tenant_fk'),
    ('stock_movements','products','product_id','id','stock_movements_product_tenant_fk'),
    ('stock_movements','branches','branch_id','id','stock_movements_branch_tenant_fk'),
    ('stock_balances','products','product_id','id','stock_balances_product_tenant_fk'),
    ('stock_balances','branches','branch_id','id','stock_balances_branch_tenant_fk'),
    ('stock_transfers','branches','from_branch_id','id','stock_transfers_from_tenant_fk'),
    ('stock_transfers','branches','to_branch_id','id','stock_transfers_to_tenant_fk'),
    ('stock_transfers','users','created_by','id','stock_transfers_user_tenant_fk'),
    ('purchase_orders','suppliers','supplier_id','id','purchase_orders_supplier_tenant_fk'),
    ('purchase_orders','branches','branch_id','id','purchase_orders_branch_tenant_fk'),
    ('purchase_order_lines','purchase_orders','po_id','id','po_lines_order_tenant_fk'),
    ('purchase_order_lines','products','product_id','id','po_lines_product_tenant_fk'),
    ('sales','customers','customer_id','id','sales_customer_tenant_fk'),
    ('sales','users','user_id','id','sales_user_tenant_fk'),
    ('sales','branches','branch_id','id','sales_branch_tenant_fk'),
    ('sale_returns','sales','sale_id','id','returns_sale_tenant_fk'),
    ('sale_returns','users','user_id','id','returns_user_tenant_fk'),
    ('sale_lines','sales','sale_id','id','sale_lines_sale_tenant_fk'),
    ('sale_lines','products','product_id','id','sale_lines_product_tenant_fk'),
    ('sale_return_lines','sale_returns','return_id','id','return_lines_return_tenant_fk'),
    ('sale_return_lines','products','product_id','id','return_lines_product_tenant_fk'),
    ('cash_sessions','users','user_id','id','cash_sessions_user_tenant_fk'),
    ('cash_sessions','branches','branch_id','id','cash_sessions_branch_tenant_fk'),
    ('cash_movements','cash_sessions','session_id','id','cash_movements_session_tenant_fk'),
    ('cash_movements','users','user_id','id','cash_movements_user_tenant_fk'),
    ('staff_shifts','users','user_id','id','staff_shifts_user_tenant_fk'),
    ('staff_shifts','branches','branch_id','id','staff_shifts_branch_tenant_fk'),
    ('business_expenses','users','user_id','id','expenses_user_tenant_fk'),
    ('invoices','sales','sale_id','id','invoices_sale_tenant_fk'),
    ('invoices','customers','customer_id','id','invoices_customer_tenant_fk'),
    ('invoices','users','created_by','id','invoices_user_tenant_fk'),
    ('invoice_payments','invoices','invoice_id','id','invoice_payments_invoice_tenant_fk'),
    ('invoice_payments','users','received_by','id','invoice_payments_user_tenant_fk'),
    ('supplier_bills','purchase_orders','purchase_order_id','id','supplier_bills_order_tenant_fk'),
    ('supplier_bills','suppliers','supplier_id','id','supplier_bills_supplier_tenant_fk'),
    ('supplier_bills','users','created_by','id','supplier_bills_user_tenant_fk'),
    ('supplier_bill_payments','supplier_bills','bill_id','id','supplier_payments_bill_tenant_fk'),
    ('supplier_bill_payments','users','paid_by','id','supplier_payments_user_tenant_fk'),
    ('journal_entries','users','created_by','id','journals_user_tenant_fk'),
    ('journal_lines','journal_entries','journal_entry_id','id','journal_lines_entry_tenant_fk'),
    ('journal_lines','gl_accounts','account_id','id','journal_lines_account_tenant_fk'),
    ('audit_log','users','user_id','id','audit_user_tenant_fk'),
    ('idempotency_keys','users','user_id','id','idempotency_user_tenant_fk'),
    ('user_branch_memberships','users','user_id','id','memberships_user_tenant_fk'),
    ('user_branch_memberships','branches','branch_id','id','memberships_branch_tenant_fk')
  ) AS x(child_table,parent_table,child_column,parent_column,constraint_name)
  LOOP
    IF NOT EXISTS (
      SELECT 1 FROM pg_constraint
      WHERE conrelid = to_regclass('erp.' || r.child_table)
        AND conname = r.constraint_name
    ) THEN
      EXECUTE format(
        'ALTER TABLE %I ADD CONSTRAINT %I FOREIGN KEY (%I, business_id) REFERENCES %I (%I, business_id) NOT VALID',
        r.child_table, r.constraint_name, r.child_column, r.parent_table, r.parent_column
      );
    END IF;
    EXECUTE format('ALTER TABLE %I VALIDATE CONSTRAINT %I', r.child_table, r.constraint_name);
  END LOOP;
END $$;
