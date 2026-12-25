-- Database-level tenant isolation regression tests.
-- Run after all migrations against a disposable CI database only.
BEGIN;

DO $$
DECLARE
  tenant_two BIGINT;
  branch_two BIGINT;
  product_one BIGINT;
  supplier_one BIGINT;
  customer_one BIGINT;
  supplier_two BIGINT;
  product_two BIGINT;
  user_two BIGINT;
  sale_two BIGINT;
  po_two BIGINT;
  journal_two BIGINT;
  account_one BIGINT;
BEGIN
  INSERT INTO businesses(name) VALUES ('Tenant isolation CI') RETURNING id INTO tenant_two;

  INSERT INTO branches(code,name,business_id)
  VALUES ('CI-TENANT-2','Tenant Two CI Branch',tenant_two)
  RETURNING id INTO branch_two;

  INSERT INTO products(sku,name,price_cents,cost_cents,business_id)
  VALUES ('CI-TENANT-SKU','Tenant One CI Product',100,50,1)
  RETURNING id INTO product_one;

  INSERT INTO suppliers(name,business_id) VALUES ('Tenant One CI Supplier',1) RETURNING id INTO supplier_one;
  INSERT INTO customers(name,business_id) VALUES ('Tenant One CI Customer',1) RETURNING id INTO customer_one;
  INSERT INTO suppliers(name,business_id) VALUES ('Tenant Two CI Supplier',tenant_two) RETURNING id INTO supplier_two;
  INSERT INTO products(sku,name,price_cents,cost_cents,business_id)
  VALUES ('CI-TENANT-2-SKU','Tenant Two CI Product',200,75,tenant_two)
  RETURNING id INTO product_two;
  INSERT INTO users(username,password_hash,role,business_id,branch_id)
  VALUES ('ci-tenant-two-user','not-used-in-test','admin',tenant_two,branch_two)
  RETURNING id INTO user_two;
  SELECT id INTO account_one FROM gl_accounts WHERE code='1000' AND business_id=1 LIMIT 1;

  -- Same catalog SKU must be valid in a different tenant.
  INSERT INTO products(sku,name,price_cents,cost_cents,business_id)
  VALUES ('CI-TENANT-SKU','Tenant Two CI Product',200,75,tenant_two);

  -- A movement may not combine a tenant-one product with a tenant-two branch.
  BEGIN
    INSERT INTO stock_movements(product_id,qty,kind,branch_id,business_id)
    VALUES (product_one,1,'tenant-isolation-ci',branch_two,tenant_two);
    RAISE EXCEPTION 'cross-tenant stock movement unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two sale cannot attach a tenant-one customer.
  BEGIN
    INSERT INTO sales(customer_id,branch_id,subtotal_cents,discount_cents,total_cents,payment_method,business_id)
    VALUES (customer_one,branch_two,100,0,100,'cash',tenant_two);
    RAISE EXCEPTION 'cross-tenant sale/customer relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two purchase order cannot attach a tenant-one supplier.
  BEGIN
    INSERT INTO purchase_orders(supplier_id,status,business_id)
    VALUES (supplier_one,'open',tenant_two);
    RAISE EXCEPTION 'cross-tenant purchase-order/supplier relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two sale cannot point at a branch owned by tenant one.
  BEGIN
    INSERT INTO sales(branch_id,subtotal_cents,discount_cents,total_cents,payment_method,business_id)
    VALUES (1,100,0,100,'cash',tenant_two);
    RAISE EXCEPTION 'cross-tenant sale/branch relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two sale cannot contain a tenant-one product.
  INSERT INTO sales(branch_id,user_id,subtotal_cents,discount_cents,total_cents,payment_method,business_id)
  VALUES (branch_two,user_two,100,0,100,'cash',tenant_two) RETURNING id INTO sale_two;
  BEGIN
    INSERT INTO sale_lines(sale_id,product_id,qty,unit_price_cents,business_id)
    VALUES (sale_two,product_one,1,100,tenant_two);
    RAISE EXCEPTION 'cross-tenant sale-line/product relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two purchase order cannot contain a tenant-one product.
  INSERT INTO purchase_orders(supplier_id,status)
  VALUES (supplier_two,'open') RETURNING id INTO po_two;
  IF (SELECT business_id FROM purchase_orders WHERE id=po_two) <> tenant_two THEN
    RAISE EXCEPTION 'derived tenant was not assigned from the purchase-order supplier';
  END IF;
  BEGIN
    INSERT INTO purchase_order_lines(po_id,product_id,qty,unit_cost_cents,business_id)
    VALUES (po_two,product_one,1,50,tenant_two);
    RAISE EXCEPTION 'cross-tenant purchase-line/product relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;

  -- A tenant-two journal cannot post against a tenant-one ledger account.
  INSERT INTO journal_entries(entry_date,description,created_by,business_id)
  VALUES (CURRENT_DATE,'Tenant isolation CI journal',user_two,tenant_two)
  RETURNING id INTO journal_two;
  BEGIN
    INSERT INTO journal_lines(journal_entry_id,account_id,debit_cents,credit_cents,business_id)
    VALUES (journal_two,account_one,100,0,tenant_two);
    RAISE EXCEPTION 'cross-tenant journal-line/account relationship unexpectedly succeeded';
  EXCEPTION WHEN foreign_key_violation THEN
    NULL;
  END;
END $$;

ROLLBACK;
