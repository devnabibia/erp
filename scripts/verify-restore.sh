#!/usr/bin/env bash
# Proves a backup is usable: restores it into a throwaway database, runs the integrity checks, then drops it.
# Run it on a schedule (monthly at least). A backup you have never restored is a hope, not a backup.
#   ADMIN_URL=postgres://admin:pass@host/postgres ./scripts/verify-restore.sh [backups/erp_X.dump]   (default: newest in $BACKUP_DIR)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); . "$here/_common.sh"
BACKUP_DIR=${BACKUP_DIR:-./backups}
dump=${1:-$(ls -1t "$BACKUP_DIR"/erp_*.dump 2>/dev/null | head -1 || true)}
[ -n "$dump" ] && [ -f "$dump" ] || { echo "no backup found (looked in $BACKUP_DIR)" >&2; exit 2; }
age_h=$(( ( $(date +%s) - $(stat -c %Y "$dump") ) / 3600 ))
tmp="erp_verify_$(date -u +%Y%m%d%H%M%S)_$$"
cleanup() { psql "$ADMIN_URL" -qc "DROP DATABASE IF EXISTS \"$tmp\" WITH (FORCE)" >/dev/null 2>&1 || true; }
trap cleanup EXIT
echo "verifying $dump (age ${age_h}h)"
"$here/restore.sh" "$dump" "$tmp" >/dev/null
bad=0
while IFS='|' read -r name n; do
  if [ "$n" != "0" ]; then echo "FAIL  $name: $n"; bad=1; else echo "ok    $name"; fi
done < <(psql "$(url_for_db "$tmp")" -At -F'|' -f "$here/integrity.sql")
echo "rows restored: $(psql "$(url_for_db "$tmp")" -Atc "select (select count(*) from erp.sales)||' sales, '||(select count(*) from erp.products)||' products, '||(select count(*) from erp.audit_log)||' audit entries, '||(select count(*) from erp.users)||' users'")"
[ "$bad" = 0 ] && echo "RESTORE VERIFIED" || { echo "RESTORE VERIFICATION FAILED" >&2; exit 1; }
