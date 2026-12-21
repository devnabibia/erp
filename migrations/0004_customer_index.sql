-- Customer purchase history looks sales up by customer.
CREATE INDEX IF NOT EXISTS idx_sales_customer ON sales(customer_id);
