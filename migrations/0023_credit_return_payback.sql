-- Money handed back when a return leaves a credit customer having paid more than they now owe.
ALTER TABLE sale_returns
  ADD COLUMN paid_back_cents BIGINT NOT NULL DEFAULT 0 CHECK (paid_back_cents >= 0),
  ADD COLUMN paid_back_method TEXT CHECK (paid_back_method IN ('cash','card','mobile','bank'));
