-- Reject explicit tenant mismatches on every parent-derived row.
-- Remove DEFAULT 1 from dependent tables: the BEFORE trigger fills business_id
-- from the authoritative parent when omitted, and rejects a supplied mismatch.
ALTER TABLE stock_movements ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE stock_balances ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE stock_transfers ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE purchase_orders ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE purchase_order_lines ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE sales ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE sale_returns ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE sale_lines ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE sale_return_lines ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE cash_sessions ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE cash_movements ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE staff_shifts ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE business_expenses ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE invoices ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE invoice_payments ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE supplier_bills ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE supplier_bill_payments ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE journal_entries ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE journal_lines ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE audit_log ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE idempotency_keys ALTER COLUMN business_id DROP DEFAULT;
ALTER TABLE user_branch_memberships ALTER COLUMN business_id DROP DEFAULT;

CREATE OR REPLACE FUNCTION erp.assign_row_business_id() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, erp AS $$
DECLARE tenant_id BIGINT;
BEGIN
  CASE TG_TABLE_NAME
    WHEN 'stock_movements' THEN SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.branch_id;
    WHEN 'stock_balances' THEN SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.branch_id;
    WHEN 'stock_transfers' THEN SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.from_branch_id;
    WHEN 'purchase_orders' THEN SELECT business_id INTO tenant_id FROM erp.suppliers WHERE id=NEW.supplier_id;
    WHEN 'purchase_order_lines' THEN SELECT business_id INTO tenant_id FROM erp.purchase_orders WHERE id=NEW.po_id;
    WHEN 'sales' THEN
      SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.branch_id;
      IF tenant_id IS NULL AND NEW.user_id IS NOT NULL THEN
        SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
      END IF;
    WHEN 'sale_returns' THEN SELECT business_id INTO tenant_id FROM erp.sales WHERE id=NEW.sale_id;
    WHEN 'sale_lines' THEN SELECT business_id INTO tenant_id FROM erp.sales WHERE id=NEW.sale_id;
    WHEN 'sale_return_lines' THEN SELECT business_id INTO tenant_id FROM erp.sale_returns WHERE id=NEW.return_id;
    WHEN 'cash_sessions' THEN
      IF NEW.branch_id IS NOT NULL THEN
        SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.branch_id;
      ELSE
        SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
      END IF;
    WHEN 'cash_movements' THEN SELECT business_id INTO tenant_id FROM erp.cash_sessions WHERE id=NEW.session_id;
    WHEN 'staff_shifts' THEN
      IF NEW.branch_id IS NOT NULL THEN
        SELECT business_id INTO tenant_id FROM erp.branches WHERE id=NEW.branch_id;
      ELSE
        SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
      END IF;
    WHEN 'business_expenses' THEN SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
    WHEN 'invoices' THEN SELECT business_id INTO tenant_id FROM erp.sales WHERE id=NEW.sale_id;
    WHEN 'invoice_payments' THEN SELECT business_id INTO tenant_id FROM erp.invoices WHERE id=NEW.invoice_id;
    WHEN 'supplier_bills' THEN SELECT business_id INTO tenant_id FROM erp.purchase_orders WHERE id=NEW.purchase_order_id;
    WHEN 'supplier_bill_payments' THEN SELECT business_id INTO tenant_id FROM erp.supplier_bills WHERE id=NEW.bill_id;
    WHEN 'journal_entries' THEN SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.created_by;
    WHEN 'journal_lines' THEN SELECT business_id INTO tenant_id FROM erp.journal_entries WHERE id=NEW.journal_entry_id;
    WHEN 'audit_log' THEN
      IF NEW.user_id IS NOT NULL THEN
        SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
      END IF;
    WHEN 'idempotency_keys' THEN SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
    WHEN 'user_branch_memberships' THEN SELECT business_id INTO tenant_id FROM erp.users WHERE id=NEW.user_id;
  END CASE;

  IF tenant_id IS NOT NULL THEN
    IF NEW.business_id IS NOT NULL AND NEW.business_id <> tenant_id THEN
      RAISE EXCEPTION 'tenant mismatch on %.%: supplied %, parent %',
        TG_TABLE_NAME, 'business_id', NEW.business_id, tenant_id
        USING ERRCODE = '23503';
    END IF;
    NEW.business_id := tenant_id;
  END IF;
  RETURN NEW;
END $$;
