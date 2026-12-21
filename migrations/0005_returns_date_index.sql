-- Date-range reports filter returns by date.
CREATE INDEX IF NOT EXISTS idx_returns_created ON sale_returns(created_at);
