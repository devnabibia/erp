-- Failed sign-in counters, shared by all instances and kept across restarts.
CREATE TABLE IF NOT EXISTS login_throttle (
    key           TEXT PRIMARY KEY,
    fails         INTEGER NOT NULL,
    since         TIMESTAMPTZ NOT NULL DEFAULT now(),
    blocked_until TIMESTAMPTZ
);
