-- Derive tenant ownership for dependent rows from their authoritative parent.
-- This keeps older insert paths tenant-safe while they are being migrated to
-- pass business_id explicitly. Root/master rows still require an explicit tenant.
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
    NEW.business_id := tenant_id;
  END IF;
  RETURN NEW;
END $$;

DO $$
DECLARE t TEXT;
BEGIN
  FOREACH t IN ARRAY ARRAY[
    'stock_movements','stock_balances','stock_transfers',
    'purchase_orders','purchase_order_lines','sales','sale_returns','sale_lines',
    'sale_return_lines','cash_sessions','cash_movements','staff_shifts',
    'business_expenses','invoices','invoice_payments','supplier_bills',
    'supplier_bill_payments','journal_entries','journal_lines','audit_log',
    'idempotency_keys','user_branch_memberships'
  ] LOOP
    EXECUTE format('DROP TRIGGER IF EXISTS %I ON erp.%I', 'assign_business_id_' || t, t);
    EXECUTE format(
      'CREATE TRIGGER %I BEFORE INSERT OR UPDATE ON erp.%I FOR EACH ROW EXECUTE FUNCTION erp.assign_row_business_id()',
      'assign_business_id_' || t, t
    );
  END LOOP;
END $$;

-- The stock balance projection must carry the same tenant as its stock ledger row.
CREATE OR REPLACE FUNCTION erp.stock_balance_apply() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, erp AS $$
BEGIN
  IF TG_OP IN ('UPDATE','DELETE') THEN
    UPDATE erp.stock_balances
       SET qty = qty - OLD.qty
     WHERE product_id = OLD.product_id
       AND branch_id = OLD.branch_id
       AND business_id = OLD.business_id;
  END IF;
  IF TG_OP IN ('INSERT','UPDATE') THEN
    INSERT INTO erp.stock_balances AS b (product_id, branch_id, qty, business_id)
    VALUES (NEW.product_id, NEW.branch_id, NEW.qty, NEW.business_id)
    ON CONFLICT (product_id, branch_id)
    DO UPDATE SET qty = b.qty + EXCLUDED.qty;
  END IF;
  RETURN NULL;
END $$;
