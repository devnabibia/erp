-- Double-entry general ledger foundation. Posted journal entries are immutable through the API.
CREATE TABLE gl_accounts (
  id BIGSERIAL PRIMARY KEY,
  code TEXT NOT NULL UNIQUE CHECK (length(trim(code)) BETWEEN 1 AND 20),
  name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 120),
  account_type TEXT NOT NULL CHECK (account_type IN ('asset','liability','equity','income','expense')),
  parent_id BIGINT REFERENCES gl_accounts(id),
  is_system BOOLEAN NOT NULL DEFAULT FALSE,
  active BOOLEAN NOT NULL DEFAULT TRUE,
  created_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS')
);

CREATE TABLE journal_entries (
  id BIGSERIAL PRIMARY KEY,
  entry_date DATE NOT NULL,
  description TEXT NOT NULL CHECK (length(trim(description)) BETWEEN 1 AND 500),
  reference TEXT,
  status TEXT NOT NULL DEFAULT 'posted' CHECK (status = 'posted'),
  created_by BIGINT NOT NULL REFERENCES users(id),
  created_at TEXT NOT NULL DEFAULT to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS')
);

CREATE TABLE journal_lines (
  id BIGSERIAL PRIMARY KEY,
  journal_entry_id BIGINT NOT NULL REFERENCES journal_entries(id),
  account_id BIGINT NOT NULL REFERENCES gl_accounts(id),
  description TEXT,
  debit_cents BIGINT NOT NULL DEFAULT 0 CHECK (debit_cents >= 0),
  credit_cents BIGINT NOT NULL DEFAULT 0 CHECK (credit_cents >= 0),
  CHECK ((debit_cents > 0 AND credit_cents = 0) OR (credit_cents > 0 AND debit_cents = 0))
);

CREATE INDEX idx_journal_entries_date ON journal_entries(entry_date DESC, id DESC);
CREATE INDEX idx_journal_lines_entry ON journal_lines(journal_entry_id);
CREATE INDEX idx_journal_lines_account ON journal_lines(account_id);

INSERT INTO gl_accounts(code,name,account_type,is_system) VALUES
 ('1000','Cash on hand','asset',TRUE),
 ('1010','Bank accounts','asset',TRUE),
 ('1100','Accounts receivable','asset',TRUE),
 ('1200','Inventory','asset',TRUE),
 ('2000','Accounts payable','liability',TRUE),
 ('3000','Owner equity','equity',TRUE),
 ('4000','Sales revenue','income',TRUE),
 ('4100','Other income','income',TRUE),
 ('5000','Cost of goods sold','expense',TRUE),
 ('6000','Operating expenses','expense',TRUE)
ON CONFLICT (code) DO NOTHING;
