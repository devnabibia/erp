# Shared helpers for restore.sh / verify-restore.sh (sourced, not run).
# Needs ADMIN_URL: a connection URL (to the maintenance database, e.g. .../postgres) of a role that may CREATE/DROP DATABASE.
: "${ADMIN_URL:?set ADMIN_URL, e.g. postgres://admin:pass@host/postgres}"
url_for_db() {  # same server/credentials/query, different database name
  local base=${ADMIN_URL%%\?*} query=""
  [[ "$ADMIN_URL" == *\?* ]] && query="?${ADMIN_URL#*\?}"
  echo "${base%/*}/$1$query"
}
check_name() { [[ "$1" =~ ^[A-Za-z_][A-Za-z0-9_]{0,62}$ ]] || { echo "bad database name: $1" >&2; exit 2; }; }
verify_checksum() {  # $1 = dump file; checks the .sha256 next to it if there is one
  if [ -f "$1.sha256" ]; then
    (cd "$(dirname "$1")" && sha256sum -c "$(basename "$1").sha256" >/dev/null) \
      && echo "checksum ok" || { echo "CHECKSUM MISMATCH: $1 is damaged or was modified" >&2; exit 3; }
  else
    echo "warning: no .sha256 file for $1, skipping checksum" >&2
  fi
}
