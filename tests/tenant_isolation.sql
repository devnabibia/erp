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
END $;

ROLLBACK;
