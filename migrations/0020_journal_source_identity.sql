-- Add a stable source identity so each operational event can create at most one ledger entry.
ALTER TABLE journal_entries
  ADD COLUMN source_type TEXT,
  ADD COLUMN source_id BIGINT,
  ADD CONSTRAINT journal_entries_source_pair_check
    CHECK ((source_type IS NULL) = (source_id IS NULL));

CREATE UNIQUE INDEX idx_journal_entries_source
  ON journal_entries(source_type, source_id)
  WHERE source_type IS NOT NULL AND source_id IS NOT NULL;
