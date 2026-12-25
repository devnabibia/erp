-- Add branch ownership to shifts and till sessions without deleting historical activity.
ALTER TABLE staff_shifts ADD COLUMN IF NOT EXISTS branch_id BIGINT REFERENCES branches(id);
ALTER TABLE cash_sessions ADD COLUMN IF NOT EXISTS branch_id BIGINT REFERENCES branches(id);

-- Infer historic till ownership only where all linked sales belong to one branch.
-- Ambiguous and empty legacy sessions remain NULL for business-admin review.
UPDATE cash_sessions cs
SET branch_id = (
  SELECT MIN(s.branch_id)
  FROM sales s
  WHERE s.session_id = cs.id
  GROUP BY s.session_id
  HAVING COUNT(DISTINCT s.branch_id) = 1
)
WHERE cs.branch_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_staff_shifts_branch_started
  ON staff_shifts(branch_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_cash_sessions_branch_opened
  ON cash_sessions(branch_id, opened_at DESC);
