CREATE TABLE IF NOT EXISTS supplier_bills (
  id BIGSERIAL PRIMARY KEY,
  purchase_order_id BIGINT NOT NULL UNIQUE REFERENCES purchase_orders(id),
  supplier_id BIGINT NOT NULL REFERENCES suppliers(id),
  due_date DATE NOT NULL,
  total_cents BIGINT NOT NULL CHECK (total_cents >= 0),
  created_by BIGINT REFERENCES users(id),
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS supplier_bill_payments (
  id BIGSERIAL PRIMARY KEY,
  bill_id BIGINT NOT NULL REFERENCES supplier_bills(id),
  amount_cents BIGINT NOT NULL CHECK (amount_cents > 0),
  payment_method TEXT NOT NULL CHECK (payment_method IN ('cash','card','mobile','bank')),
  reference TEXT,
  paid_by BIGINT REFERENCES users(id),
  paid_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_supplier_bills_due_date ON supplier_bills(due_date);
CREATE INDEX IF NOT EXISTS idx_supplier_bill_payments_bill ON supplier_bill_payments(bill_id, paid_at);
