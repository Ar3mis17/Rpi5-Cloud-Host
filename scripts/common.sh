# Used by the other scripts. Every setting can be given in the environment, or like
# AR3MIS_DATA_DIR in the .env file next to compose.yaml.
# shellcheck shell=bash disable=SC2034

APP_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

die() {
	echo "Error: $*" >&2
	exit 1
}

# setting NAME DEFAULT
setting() {
	local value=${!1:-}
	if [[ -z $value && -r $APP_DIR/.env ]]; then
		value=$(sed -n "s/^$1=//p" "$APP_DIR/.env" | tail -n 1)
	fi
	printf '%s' "${value:-$2}"
}

DATA_DIR=$(setting AR3MIS_DATA_DIR /mnt/cloud/ar3mis-cloud)
BACKUP_DIR=$(setting AR3MIS_BACKUP_DIR /mnt/cloud/backups)
API_URL=http://127.0.0.1:$(setting AR3MIS_API_PORT 8000)
DB_CONTAINER=$(setting AR3MIS_DB_CONTAINER ar3mis-cloud-db)
API_CONTAINER=$(setting AR3MIS_API_CONTAINER ar3mis-cloud-api)

# Prints the health report of the API, which is there even if something is wrong.
# Arguments are passed on to curl.
health() {
	curl --silent --show-error --max-time 15 --noproxy '*' "$@" 2>&1 || true
}

# json_has REPORT FIELD VALUE
json_has() {
	grep -q "\"$2\":\"$3\"" <<<"$1"
}

# report OK|WARNING|FAILED WHAT DETAILS: prints a line and remembers whether anything failed
failed=0
report() {
	printf '%-8s %-10s %s\n' "$1" "$2" "$3"
	[[ $1 != FAILED ]] || failed=1
}

# Not created on demand: without the disk it would end up on the SD card.
require_backup_dir() {
	[[ -d $BACKUP_DIR ]] || die "$BACKUP_DIR does not exist. If the disk is mounted, create it with:
  sudo install -d -m 700 $BACKUP_DIR"
	[[ -w $BACKUP_DIR ]] || die "$BACKUP_DIR is not writable. Run this script with sudo."
}
