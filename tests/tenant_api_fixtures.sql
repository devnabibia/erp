-- Committed fixtures for HTTP-level tenant isolation tests.
-- Run only against the disposable PostgreSQL database used by CI.
INSERT INTO businesses(id,name,status)
VALUES (990000001,'Tenant Two API Isolation Fixture','active');

INSERT INTO branches(id,code,name,business_id)
VALUES (990000001,'API-TENANT-2','Tenant Two API Branch',990000001);

INSERT INTO products(id,sku,name,price_cents,cost_cents,reorder_level,active,business_id)
VALUES (990000001,'API-TENANT-2-SKU','Tenant Two Secret Product',12345,6789,0,TRUE,990000001);

INSERT INTO customers(id,name,business_id)
VALUES (990000001,'Tenant Two Secret Customer',990000001);

INSERT INTO suppliers(id,name,business_id)
VALUES (990000001,'Tenant Two Secret Supplier',990000001);

INSERT INTO gl_accounts(id,code,name,account_type,business_id)
VALUES (990000001,'1000','Tenant Two Secret Cash Account','asset',990000001);
