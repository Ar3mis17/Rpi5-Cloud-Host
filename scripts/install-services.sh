#!/usr/bin/env bash
# Installs or updates the timers for the nightly backup and the health check:
#   sudo scripts/install-services.sh
set -euo pipefail
. "$(dirname "$0")/common.sh"

((EUID == 0)) || die "run this script with sudo"
require_backup_dir
command -v rsync >/dev/null || die "rsync is missing. Install it with: sudo apt install rsync"

# install_units NAME...: with the directories that are used here
install_units() {
	local unit
	for unit in "$@"; do
		sed -e "s|/opt/ar3mis-cloud|$APP_DIR|g" \
			-e "s|^RequiresMountsFor=.*|RequiresMountsFor=$DATA_DIR $BACKUP_DIR|" \
			-e "s|^ReadWritePaths=/mnt/cloud/backups|ReadWritePaths=$BACKUP_DIR|" \
			"$APP_DIR/scripts/$unit" >"/etc/systemd/system/$unit"
		chmod 644 "/etc/systemd/system/$unit"
	done
}

install_units ar3mis-backup.{service,timer} ar3mis-health.{service,timer}
timers=(ar3mis-backup.timer ar3mis-health.timer)
# Only makes sense together with setup-monitoring.sh, which creates this directory.
if [[ -d /var/lib/node_exporter ]]; then
	install_units ar3mis-metrics.{service,timer}
	timers+=(ar3mis-metrics.timer)
elif systemctl is-enabled --quiet ar3mis-metrics.timer 2>/dev/null; then
	systemctl disable --now --quiet ar3mis-metrics.timer
	echo "Disabled ar3mis-metrics.timer, because nothing reads the metrics. See scripts/setup-monitoring.sh."
fi

systemctl daemon-reload
systemctl enable --now --quiet "${timers[@]}"
systemctl list-timers --no-pager "${timers[@]}"

if systemctl is-enabled --quiet ar3mis-harden.service 2>/dev/null; then
	cat <<-'END'

		Warning: ar3mis-harden.service of an earlier version still runs whenever the computer
		starts. It blocks Pi-hole's DNS in the firewall and turns off the IP forwarding that Docker
		needs, see legacy/README.md. To stop that:
		  sudo systemctl disable ar3mis-harden.service
	END
fi
echo
echo "To run them now: sudo systemctl start ar3mis-backup.service ar3mis-health.service"
echo "What they said:  journalctl -u ar3mis-backup.service -u ar3mis-health.service --since today"
