-- Prepare canonical business roles and multi-branch assignments.
-- This migration is intentionally additive: it preserves legacy role values and all existing rows.
-- Do not apply to production until the matching authorization code is deployed.

ALTER TABLE users
  DROP CONSTRAINT IF EXISTS users_role_check;

ALTER TABLE users
  ADD CONSTRAINT users_role_check
  CHECK (role = ANY (ARRAY[
    'admin',
    'manager',
    'cashier',
    'business_owner',
    'administrator',
    'accountant',
    'salesperson',
    'storekeeper',
    'viewer'
  ]::text[]));

-- A user may be assigned to more than one branch. Existing users.branch_id remains
-- untouched for backward compatibility while application code is migrated.
CREATE TABLE user_branch_memberships (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  branch_id BIGINT NOT NULL REFERENCES branches(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, branch_id)
);

CREATE INDEX idx_user_branch_memberships_branch
  ON user_branch_memberships(branch_id, user_id);

-- Backfill existing single-branch assignments without changing users.branch_id.
INSERT INTO user_branch_memberships (user_id, branch_id)
SELECT id, branch_id
FROM users
WHERE branch_id IS NOT NULL
ON CONFLICT (user_id, branch_id) DO NOTHING;
