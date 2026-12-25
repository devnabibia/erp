-- Database-backed throttling for the separate platform administrator sign-in.
CREATE TABLE IF NOT EXISTS platform.login_failures (
  username TEXT PRIMARY KEY,
  attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  window_started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  blocked_until TIMESTAMPTZ
);
REVOKE ALL ON platform.login_failures FROM PUBLIC;
