#!/usr/bin/env bash
# Installs or updates the Caddy configuration of Ar3mis Cloud on the Raspberry Pi:
#
#   sudo caddy/config/install-system.sh
#
# The first run only creates /etc/caddy/ar3mis.env. Fill that in and run it again. Nothing is
# replaced before the new configuration has been checked, and the former files are kept.
set -euo pipefail

SOURCE=$(cd "$(dirname "$0")" && pwd)
CONFIG=/etc/caddy
SETTINGS=$CONFIG/ar3mis.env
UNIT=/etc/systemd/system/caddy-pihole.service

die() {
	echo "Error: $*" >&2
	exit 1
}

((EUID == 0)) || die "run this script with sudo"

if [[ ! -x /usr/bin/caddy ]]; then
	# Where it is on this Raspberry Pi if it was downloaded by hand.
	downloaded=/home/${SUDO_USER:-ar3mis}/.local/bin/caddy
	[[ -x $downloaded ]] || die "Caddy is missing. Install version 2.8.4 or newer as /usr/bin/caddy first, see
  https://caddyserver.com/docs/install"
	install -m 755 "$downloaded" /usr/bin/caddy
fi

install -d -m 755 "$CONFIG" "$CONFIG/sites" /var/log/caddy
install -d -m 700 /var/caddy

if [[ ! -e $SETTINGS ]]; then
	install -m 600 "$SOURCE/ar3mis.env.example" "$SETTINGS"
	echo "Created $SETTINGS. Fill it in, then run this script again."
	exit
fi
if grep -Eq '^[^#]*(example\.com|your-project)' "$SETTINGS"; then
	die "$SETTINGS still contains examples: $(grep -E '^[^#]*(example\.com|your-project)' "$SETTINGS" | cut -d= -f1 | xargs)"
fi

echo "Checking the configuration"
mapfile -t environment < <(grep -E '^[A-Z0-9_]+=' "$SETTINGS")
if ! answer=$(env "${environment[@]}" /usr/bin/caddy validate --config "$SOURCE/Caddyfile" 2>&1); then
	grep -v '"level":"info"' <<<"$answer" >&2
	die "the configuration is not valid. Nothing was changed."
fi

# replace SOURCE TARGET: keeps the former file if it is different
now=$(date +%Y%m%d%H%M%S)
backups=()
replace() {
	if [[ -e $2 ]] && ! cmp --quiet "$1" "$2"; then
		cp --archive "$2" "$2.before-$now"
		backups+=("$2.before-$now")
	fi
	install -m 644 "$1" "$2"
}
replace "$SOURCE/app.caddy" "$CONFIG/app.caddy"
replace "$SOURCE/Caddyfile" "$CONFIG/Caddyfile"
replace "$SOURCE/caddy-pihole.service" "$UNIT"

systemctl daemon-reload
systemctl enable --quiet caddy-pihole
if ! systemctl restart caddy-pihole; then
	journalctl --unit caddy-pihole --lines 20 --no-pager | grep -v '"level":"info"' >&2 || true
	# For example because another program uses the port, which nobody can see in the files.
	((${#backups[@]} > 0)) || die "Caddy does not start, see above"
	for backup in "${backups[@]}"; do
		mv "$backup" "${backup%".before-$now"}"
	done
	systemctl daemon-reload
	systemctl reset-failed caddy-pihole || true
	systemctl restart caddy-pihole || die "Caddy does not start, see above, and neither with the former configuration"
	die "Caddy does not start with the new configuration, see above. It is running with the former one again."
fi
((${#backups[@]} == 0)) || printf 'The former version is still there: %s\n' "${backups[@]}"
echo "Caddy is running. Check the whole way to the API with: sudo $(realpath "$SOURCE/../../scripts/health-check.sh")"
