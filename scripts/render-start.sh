#!/bin/sh
# Render start command: run schema migrations with the owner role, then
# serve requests only with the restricted application role.
set -eu

: "${MIGRATE_DATABASE_URL:?Set MIGRATE_DATABASE_URL to the schema-owner connection}"
: "${APP_DATABASE_URL:?Set APP_DATABASE_URL to the restricted erp_app connection}"

./target/release/erp migrate
exec ./target/release/erp
