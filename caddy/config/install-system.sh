#!/usr/bin/env bash
# Installs or updates the Caddy configuration of Ar3mis Cloud on the Raspberry Pi:
#
#   sudo caddy/config/install-system.sh
#
# The first run only creates /etc/caddy/ar3mis.env. Fill that in and run it again. Nothing is
# replaced before the new configuration has been checked, and the former files are kept. Other
# websites that Caddy already has stay available: they move to /etc/caddy/sites.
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

now=$(date +%Y%m%d%H%M%S)

# Is the present Caddyfile from here, or still the example from the package of Caddy?
replaceable() {
	grep -q '^# Ar3mis Cloud' "$CONFIG/Caddyfile" ||
		dpkg-query --show --showformat='${Conffiles}' caddy 2>/dev/null |
		grep -qF "$CONFIG/Caddyfile $(md5sum <"$CONFIG/Caddyfile" | cut -d ' ' -f 1)"
}
websites=
if [[ -s $CONFIG/Caddyfile ]] && ! replaceable; then
	websites=$CONFIG/sites/former-$now.caddy
	trap 'rm -f "$websites"' EXIT
	install -m 644 "$CONFIG/Caddyfile" "$websites"
fi

echo "Checking the configuration"
mapfile -t environment < <(grep -E '^[A-Z0-9_]+=' "$SETTINGS")
if ! answer=$(env "${environment[@]}" /usr/bin/caddy validate --config "$SOURCE/Caddyfile" 2>&1); then
	grep -v '"level":"info"' <<<"$answer" >&2
	[[ -z $websites ]] || echo "Maybe the websites in $CONFIG/Caddyfile do not fit in. Then put them into a file in
$CONFIG/sites yourself, and give the Caddyfile another name." >&2
	die "the configuration is not valid. Nothing was changed."
fi

# replace SOURCE TARGET: keeps the former file if it is different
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

# The package of Caddy has a service of its own. It uses the same ports and the same Caddyfile,
# but not the settings from above, so only one of them can run.
former=caddy-pihole
if systemctl is-active --quiet caddy; then
	former=caddy
fi
if package=$(systemctl is-enabled caddy 2>/dev/null) || [[ $former == caddy ]]; then
	systemctl disable --quiet --now caddy
fi

systemctl daemon-reload
systemctl enable --quiet caddy-pihole
if ! systemctl restart caddy-pihole; then
	journalctl --unit caddy-pihole --lines 20 --no-pager | grep -v '"level":"info"' >&2 || true
	# For example because another program uses the port, which nobody can see in the files.
	((${#backups[@]} > 0)) || die "Caddy does not start, see above"
	for backup in "${backups[@]}"; do
		mv "$backup" "${backup%".before-$now"}"
	done
	[[ $former == caddy-pihole ]] || systemctl disable --quiet --now caddy-pihole
	[[ $package != enabled ]] || systemctl enable --quiet caddy
	systemctl daemon-reload
	systemctl reset-failed caddy-pihole 2>/dev/null || true
	systemctl restart "$former" || die "Caddy does not start, see above, and neither with the former configuration"
	die "Caddy does not start with the new configuration, see above. It is running with the former one again."
fi
trap - EXIT
((${#backups[@]} == 0)) || printf 'The former version is still there: %s\n' "${backups[@]}"
[[ -z $websites ]] || echo "The websites that were in the Caddyfile are now in $websites"
[[ $package != enabled ]] || echo "caddy.service is switched off, because caddy-pihole.service does its work"
echo "Caddy is running. Check the whole way to the API with: sudo $(realpath "$SOURCE/../../scripts/health-check.sh")"
