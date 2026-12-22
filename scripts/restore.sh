#!/usr/bin/env bash
# Restore a backup into a NEW database (the safe default), so you can inspect it before switching the app over.
#   ADMIN_URL=postgres://admin:pass@host/postgres ./scripts/restore.sh backups/erp_20261220T010000Z.dump erp_restored
# To overwrite an existing database (stop the app first!):  add --replace
# Then point the app's DATABASE_URL at the restored database. Newer app versions apply any missing migrations on start.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); . "$here/_common.sh"
replace=0; args=()
for a in "$@"; do [ "$a" = "--replace" ] && replace=1 || args+=("$a"); done
[ "${#args[@]}" -eq 2 ] || { echo "usage: $0 <backup.dump> <target_database_name> [--replace]" >&2; exit 2; }
dump=${args[0]}; target=${args[1]}; check_name "$target"
[ -f "$dump" ] || { echo "no such file: $dump" >&2; exit 2; }
verify_checksum "$dump"
exists=$(psql "$ADMIN_URL" -Atc "select 1 from pg_database where datname='$target'")
if [ "$exists" = "1" ]; then
  [ "$replace" = 1 ] || { echo "database '$target' already exists; pick another name or pass --replace (this DELETES it)" >&2; exit 4; }
  echo "REPLACING database $target"
  psql "$ADMIN_URL" -v ON_ERROR_STOP=1 -qc "DROP DATABASE \"$target\" WITH (FORCE)"
fi
psql "$ADMIN_URL" -v ON_ERROR_STOP=1 -qc "CREATE DATABASE \"$target\""
# --exit-on-error: a partial restore is worse than a failed one
if ! pg_restore --no-owner --no-privileges --exit-on-error --dbname="$(url_for_db "$target")" "$dump"; then
  echo "restore FAILED; dropping the half-restored database" >&2
  psql "$ADMIN_URL" -qc "DROP DATABASE IF EXISTS \"$target\" WITH (FORCE)"; exit 5
fi
echo "restored $dump -> database $target"
