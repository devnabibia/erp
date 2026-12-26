-- Tenant ownership foundation.
-- Existing production records are assigned to one legacy tenant. This migration
-- does NOT enable multi-tenant provisioning: every tenant-sensitive query must
-- be scoped and verified before a second business can be created.
CREATE TABLE IF NOT EXISTS businesses (
  id BIGSERIAL PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 160),
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','suspended','closed')),
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO businesses (id, name, status)
VALUES (1, 'Existing Business', 'active')
ON CONFLICT (id) DO NOTHING;

SELECT setval(pg_get_serial_sequence('businesses','id'),
              GREATEST((SELECT COALESCE(MAX(id),1) FROM businesses), 1));

-- Every current row belongs to the original tenant. DEFAULT 1 preserves the
-- existing single-business application while application-level scoping is added.
-- New tenant creation remains disabled until that work is complete.
DO $$
DECLARE t TEXT;
BEGIN
  FOREACH t IN ARRAY ARRAY[
    'users','branches','products','suppliers','customers',
    'stock_movements','stock_balances','stock_transfers',
    'purchase_orders','purchase_order_lines',
    'sales','sale_lines','sale_returns','sale_return_lines',
    'cash_sessions','cash_movements','staff_shifts',
    'business_expenses','invoices','invoice_payments',
    'supplier_bills','supplier_bill_payments',
    'gl_accounts','journal_entries','journal_lines',
    'audit_log','idempotency_keys','user_branch_memberships'
  ] LOOP
    EXECUTE format('ALTER TABLE %I ADD COLUMN IF NOT EXISTS business_id BIGINT', t);
    EXECUTE format('UPDATE %I SET business_id = 1 WHERE business_id IS NULL', t);
    EXECUTE format('ALTER TABLE %I ALTER COLUMN business_id SET DEFAULT 1', t);
    EXECUTE format('ALTER TABLE %I ALTER COLUMN business_id SET NOT NULL', t);
    EXECUTE format(
      'ALTER TABLE %I ADD CONSTRAINT %I FOREIGN KEY (business_id) REFERENCES businesses(id)',
      t, t || '_business_id_fkey'
    );
    EXECUTE format(
      'CREATE INDEX IF NOT EXISTS %I ON %I (business_id)',
      'idx_' || t || '_business_id', t
    );
  END LOOP;
END $$;

-- Branch identifiers are tenant-local in the application. Keep legacy global
-- constraints until all branch lookups and writes use (business_id, code).
