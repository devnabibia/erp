BEGIN;
ALTER TABLE mpesa ADD COLUMN branch_id INTEGER NOT NULL DEFAULT 1;
UPDATE mpesa SET branch_id=(SELECT branch_id FROM users WHERE id=mpesa.user_id);
PRAGMA user_version=4;
COMMIT;
