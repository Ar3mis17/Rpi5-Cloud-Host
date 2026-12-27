#!/usr/bin/env bash
# Writes metrics for the textfile collector of the Prometheus node exporter, which
# setup-monitoring.sh installs. Run by ar3mis-metrics.timer every minute.
set -euo pipefail
. "$(dirname "$0")/common.sh"

directory=$(setting AR3MIS_METRICS_DIR /var/lib/node_exporter)
[[ -d $directory ]] || die "$directory does not exist. Run scripts/setup-monitoring.sh first."

answer=$(health "$API_URL/health")
value() { # value FIELD VALUE
	if json_has "$answer" "$1" "$2"; then echo 1; else echo 0; fi
}
running=$(docker ps --format '{{.Names}}' | grep -cx -e "$DB_CONTAINER" -e "$API_CONTAINER" || true)
last_backup=$(stat --dereference --format=%Y "$BACKUP_DIR/postgres/latest.sql.gz" 2>/dev/null || echo 0)

partial=$(mktemp "$directory/ar3mis-cloud.prom.XXXXXX")
trap 'rm -f "$partial"' EXIT
cat >"$partial" <<END
# HELP ar3mis_api_up Whether the API is healthy.
# TYPE ar3mis_api_up gauge
ar3mis_api_up $(value status healthy)
# HELP ar3mis_database_up Whether the API can use the database.
# TYPE ar3mis_database_up gauge
ar3mis_database_up $(value database connected)
# HELP ar3mis_storage_up Whether the API can write to the storage directory.
# TYPE ar3mis_storage_up gauge
ar3mis_storage_up $(value storage writable)
# HELP ar3mis_containers_running Containers that are running, 2 if everything is well.
# TYPE ar3mis_containers_running gauge
ar3mis_containers_running $running
# HELP ar3mis_backup_timestamp_seconds When the database was last backed up, 0 if never.
# TYPE ar3mis_backup_timestamp_seconds gauge
ar3mis_backup_timestamp_seconds $last_backup
END
chmod 644 "$partial"
# In one step, so that Prometheus never reads half of it.
mv "$partial" "$directory/ar3mis-cloud.prom"
