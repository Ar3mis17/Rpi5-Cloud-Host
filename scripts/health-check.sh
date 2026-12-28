#!/usr/bin/env bash
# Looks at everything the platform needs and exits with 1 if something is wrong. Run by
# ar3mis-health.timer every five minutes, or by hand: sudo scripts/health-check.sh
set -uo pipefail
. "$(dirname "$0")/common.sh"

check_containers() {
	local name state
	for name in "$DB_CONTAINER" "$API_CONTAINER"; do
		state=$(docker inspect --format '{{.State.Status}}, {{.State.Health.Status}}' "$name" 2>/dev/null) ||
			state="does not exist"
		if [[ $state == "running, healthy" ]]; then
			report OK container "$name"
		else
			report FAILED container "$name: $state"
		fi
	done
}

check_api() {
	local answer
	answer=$(health "$API_URL/health")
	if json_has "$answer" status healthy; then
		report OK api "$API_URL"
	elif json_has "$answer" database disconnected; then
		report FAILED api "cannot reach the database"
	elif json_has "$answer" storage unavailable; then
		report FAILED api "cannot use $DATA_DIR/files"
	else
		report FAILED api "$answer"
	fi
}

# The way that browsers take, but without leaving this computer.
check_caddy() {
	local url host port address authority answer options=()
	url=$(sed -n 's/^AR3MIS_PUBLIC_BASE_URL=//p' "$APP_DIR/backend/.env" 2>/dev/null | tail -n 1)
	url=${url%/}
	if [[ ! $url =~ ^(https?)://([^/:]+)(:([0-9]+))?$ ]]; then
		report FAILED caddy "AR3MIS_PUBLIC_BASE_URL is not set in $APP_DIR/backend/.env"
		return
	fi
	host=${BASH_REMATCH[2]}
	port=${BASH_REMATCH[4]:-$([[ ${BASH_REMATCH[1]} == https ]] && echo 443 || echo 80)}
	address=$(setting AR3MIS_CADDY_ADDRESS "127.0.0.1:$port")
	if [[ $address == http://* ]]; then
		# Behind a tunnel, Caddy itself has no HTTPS.
		answer=$(health --header "Host: ${url#*://}" "$address/health")
		if json_has "$answer" status healthy; then
			report OK caddy "$address, for $url"
		else
			report FAILED caddy "$address: $answer"
		fi
		return
	fi
	# The certificate authority of Caddy itself, if it is used.
	authority=$(setting AR3MIS_CADDY_CA /var/caddy/pki/authorities/local/root.crt)
	[[ -r $authority ]] && options+=(--cacert "$authority")
	answer=$(health "${options[@]}" --connect-to "$host:$port:$address" "$url/health")
	if json_has "$answer" status healthy; then
		report OK caddy "$url"
	else
		report FAILED caddy "$url: $answer"
	fi
}

check_disk() {
	local used
	if ! used=$(df --output=pcent "$DATA_DIR" 2>/dev/null | tail -n 1 | tr -dc 0-9); then
		report FAILED disk "$DATA_DIR does not exist. Is the disk mounted?"
	elif ((used < 90)); then
		report OK disk "$used% used"
	else
		report FAILED disk "$used% used"
	fi
}

check_memory() {
	local used
	used=$(free | awk '/^Mem:/ { printf "%d", ($2 - $7) / $2 * 100 }')
	if ((used < 90)); then
		report OK memory "$used% used"
	else
		report FAILED memory "$used% used"
	fi
}

check_backup() {
	local hours
	if [[ ! -r $BACKUP_DIR/postgres/latest.sql.gz ]]; then
		report FAILED backup "there is none in $BACKUP_DIR, or it is only readable with sudo"
		return
	fi
	hours=$((($(date +%s) - $(stat --dereference --format=%Y "$BACKUP_DIR/postgres/latest.sql.gz")) / 3600))
	if ((hours < 50)); then
		report OK backup "$hours hours old"
	else
		report FAILED backup "$hours hours old"
	fi
}

check_containers
check_api
check_caddy
check_disk
check_memory
check_backup
exit $failed
