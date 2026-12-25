-- Running stock balance per product and branch. The ledger (stock_movements) stays the source of truth;
-- this table is maintained by a trigger so that reading stock no longer means summing the whole history.
-- Block stock writes while the balances are built so that none is missed.
LOCK TABLE stock_movements IN SHARE ROW EXCLUSIVE MODE;

CREATE TABLE stock_balances (
  product_id BIGINT NOT NULL REFERENCES products(id),
  branch_id  BIGINT NOT NULL REFERENCES branches(id),
  qty        BIGINT NOT NULL,
  PRIMARY KEY (product_id, branch_id)
);
CREATE INDEX idx_stock_balances_branch ON stock_balances(branch_id);

-- SECURITY DEFINER: the app role needs no write access to the balances themselves.
CREATE FUNCTION stock_balance_apply() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, erp AS $$
BEGIN
  IF TG_OP IN ('UPDATE','DELETE') THEN
    UPDATE erp.stock_balances SET qty = qty - OLD.qty
     WHERE product_id = OLD.product_id AND branch_id = OLD.branch_id;
  END IF;
  IF TG_OP IN ('INSERT','UPDATE') THEN
    INSERT INTO erp.stock_balances AS b (product_id, branch_id, qty)
    VALUES (NEW.product_id, NEW.branch_id, NEW.qty)
    ON CONFLICT (product_id, branch_id) DO UPDATE SET qty = b.qty + EXCLUDED.qty;
  END IF;
  RETURN NULL;
END $$;

CREATE TRIGGER stock_movements_balance AFTER INSERT OR UPDATE OR DELETE ON stock_movements
  FOR EACH ROW EXECUTE FUNCTION stock_balance_apply();

INSERT INTO stock_balances (product_id, branch_id, qty)
SELECT product_id, branch_id, SUM(qty)::BIGINT FROM stock_movements GROUP BY 1, 2;

-- Lists that were scanning or sorting whole tables.
CREATE INDEX IF NOT EXISTS idx_sales_user_id_desc ON sales(user_id, id DESC);
CREATE INDEX IF NOT EXISTS idx_sales_customer_id_desc ON sales(customer_id, id DESC);
