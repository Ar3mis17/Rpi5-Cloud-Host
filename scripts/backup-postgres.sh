#!/usr/bin/env bash
# Writes a compressed dump of the database to postgres/ in the backup directory. The server
# can stay in use. Dumps are kept for AR3MIS_BACKUP_DB_DAYS days, 30 unless set.
set -euo pipefail
. "$(dirname "$0")/common.sh"

require_backup_dir
umask 077
directory=$BACKUP_DIR/postgres
dump=$directory/ar3mis_cloud_$(date +%Y%m%d_%H%M%S).sql.gz
mkdir -p "$directory"
trap 'rm -f "$dump.partial"' EXIT

# The container knows the names itself, so no password has to be read here.
# shellcheck disable=SC2016
docker exec "$DB_CONTAINER" sh -c 'exec pg_dump --username="$POSTGRES_USER" --dbname="$POSTGRES_DB" \
	--clean --if-exists --no-owner --no-privileges' | gzip >"$dump.partial"
# This line is only there if nothing is missing.
gzip --decompress --stdout "$dump.partial" | tail -n 10 | grep -q 'PostgreSQL database dump complete' ||
	die "the dump is incomplete"

sync "$dump.partial"
mv "$dump.partial" "$dump"
ln -sfn "$(basename "$dump")" "$directory/latest.sql.gz"
echo "Database: $dump ($(du -h "$dump" | cut -f1))"

find "$directory" -maxdepth 1 -name 'ar3mis_cloud_*.sql.gz' -mtime +"$(setting AR3MIS_BACKUP_DB_DAYS 30)" -delete
