#!/usr/bin/env bash
# Consistent online backup of the ERP database (no downtime; pg_dump takes a snapshot).
#   DATABASE_URL=postgres://user:pass@host/erp BACKUP_DIR=/var/backups/erp RETENTION_DAYS=14 ./scripts/backup.sh
# Writes erp_<UTC timestamp>.dump (+ .sha256), checks the dump is readable, prunes old ones.
# Copy BACKUP_DIR off the machine too (see README, "Backups"), and test restores with scripts/verify-restore.sh.
set -euo pipefail
: "${DATABASE_URL:?set DATABASE_URL}"
BACKUP_DIR=${BACKUP_DIR:-./backups}
RETENTION_DAYS=${RETENTION_DAYS:-14}
umask 077                                   # dumps contain sales, staff and password hashes: owner-only
mkdir -p "$BACKUP_DIR"
ts=$(date -u +%Y%m%dT%H%M%SZ)
file="$BACKUP_DIR/erp_$ts.dump"
trap 'rm -f "$file.partial"' EXIT           # never leave a half-written file that looks like a backup
pg_dump --format=custom --no-owner --no-privileges --dbname="$DATABASE_URL" --file="$file.partial"
pg_restore --list "$file.partial" >/dev/null   # fails if the archive is unreadable
mv "$file.partial" "$file"
(cd "$BACKUP_DIR" && sha256sum "$(basename "$file")" > "$(basename "$file").sha256")
find "$BACKUP_DIR" -maxdepth 1 -name 'erp_*.dump' -mtime +"$RETENTION_DAYS" -print -delete \
  | while read -r old; do rm -f "$old.sha256"; echo "pruned $old"; done
echo "backup ok: $file ($(du -h "$file" | cut -f1))"
