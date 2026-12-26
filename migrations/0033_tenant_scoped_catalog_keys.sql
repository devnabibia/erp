-- Business-owned catalog identifiers are unique within a tenant, not globally.
-- Usernames remain globally unique because the current sign-in form has no tenant
-- selector and must resolve an account unambiguously.
ALTER TABLE products DROP CONSTRAINT IF EXISTS products_sku_key;
CREATE UNIQUE INDEX IF NOT EXISTS products_business_sku_uidx
  ON products (business_id, sku);

ALTER TABLE branches DROP CONSTRAINT IF EXISTS branches_code_key;
CREATE UNIQUE INDEX IF NOT EXISTS branches_business_code_uidx
  ON branches (business_id, code);

ALTER TABLE gl_accounts DROP CONSTRAINT IF EXISTS gl_accounts_code_key;
CREATE UNIQUE INDEX IF NOT EXISTS gl_accounts_business_code_uidx
  ON gl_accounts (business_id, code);
