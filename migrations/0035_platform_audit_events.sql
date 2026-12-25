-- Append-only audit trail for the isolated platform control plane.
CREATE TABLE IF NOT EXISTS platform.audit_events (
  id BIGSERIAL PRIMARY KEY,
  admin_id BIGINT NOT NULL REFERENCES platform.admins(id),
  action TEXT NOT NULL CHECK (length(trim(action)) BETWEEN 1 AND 120),
  target_type TEXT NOT NULL CHECK (length(trim(target_type)) BETWEEN 1 AND 80),
  target_id BIGINT,
  details JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS platform_audit_created_idx
  ON platform.audit_events(created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS platform_audit_target_idx
  ON platform.audit_events(target_type, target_id, created_at DESC);
REVOKE ALL ON platform.audit_events FROM PUBLIC;
