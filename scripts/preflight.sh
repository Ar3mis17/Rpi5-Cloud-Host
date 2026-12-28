#!/usr/bin/env bash
# Looks for everything that would keep the platform from running on this computer, before
# anything is started. Changes nothing. Run it after filling in backend/.env:
#   scripts/preflight.sh
set -uo pipefail
. "$(dirname "$0")/common.sh"

check_docker() {
	local version compose
	if ! version=$(docker version --format '{{.Server.Version}} for {{.Server.Arch}}' 2>&1); then
		report FAILED docker "$version"
		return
	fi
	report OK docker "$version"
	compose=$(docker compose version --short 2>/dev/null)
	if [[ $(printf '%s\n' 2.24.4 "${compose#v}" | sort --version-sort | head -n 1) == 2.24.4 ]]; then
		report OK compose "$compose"
	else
		report FAILED compose "${compose:-missing}. Version 2.24.4 or newer is needed"
	fi
	if [[ $(docker info --format '{{.MemoryLimit}}') != true ]]; then
		report WARNING memory "the limits in compose.yaml have no effect. On Raspberry Pi OS, add
                    cgroup_enable=memory to the line in /boot/firmware/cmdline.txt and restart"
	fi
}

check_settings() {
	local file=$APP_DIR/backend/.env name value missing=() problem
	if [[ ! -r $file ]]; then
		report FAILED settings "cannot read $file. See backend/.env.example"
		return
	fi
	for name in POSTGRES_USER POSTGRES_PASSWORD POSTGRES_DB AR3MIS_JWT_SECRET AR3MIS_PUBLIC_BASE_URL; do
		value=$(sed -n "s/^$name=//p" "$file" | tail -n 1)
		[[ -n $value && $value != *example.com* && $value != \<* ]] || missing+=("$name")
	done
	value=$(sed -n 's/^AR3MIS_JWT_SECRET=//p' "$file" | tail -n 1)
	if ((${#missing[@]} > 0)); then
		report FAILED settings "fill in ${missing[*]} in $file"
	elif ((${#value} < 32)); then
		report FAILED settings "AR3MIS_JWT_SECRET is too short. Create one with: openssl rand -hex 32"
	else
		report OK settings "$file"
	fi
	if [[ $(stat --format=%a "$file") != *00 ]]; then
		report WARNING settings "other users can read the passwords. Run: chmod 600 $file"
	fi
	if ! problem=$(docker compose --project-directory "$APP_DIR" config --quiet 2>&1); then
		report FAILED compose "$problem"
	fi
}

check_disk() {
	local mount uid gid owner free_mb
	if [[ ! -d $DATA_DIR ]]; then
		report FAILED disk "$DATA_DIR does not exist. Is the disk mounted? See the README"
		return
	fi
	mount=$(findmnt --noheadings --output TARGET --target "$DATA_DIR")
	if [[ $mount == / ]]; then
		report FAILED disk "$DATA_DIR is on the system disk. Is the other one mounted?"
	else
		report OK disk "$(findmnt --noheadings --output SOURCE,FSTYPE,SIZE,USE% --target "$DATA_DIR" | xargs) at $mount"
		if ! findmnt --fstab --noheadings --target "$mount" >/dev/null; then
			report WARNING disk "$mount is not in /etc/fstab, so it will be missing after a restart"
		fi
	fi
	free_mb=$(df --output=avail --block-size=1M "$DATA_DIR" | tail -n 1)
	((free_mb > 5120)) || report WARNING disk "only $((free_mb)) MB are free"

	if [[ -d $DATA_DIR/postgres ]]; then
		report OK database "$DATA_DIR/postgres"
	else
		report FAILED database "$DATA_DIR/postgres does not exist"
	fi
	uid=$(setting AR3MIS_UID 1000)
	gid=$(setting AR3MIS_GID 1000)
	if ! owner=$(stat --format=%u "$DATA_DIR/files" 2>/dev/null); then
		report FAILED files "$DATA_DIR/files does not exist"
	elif [[ $owner == "$uid" ]]; then
		report OK files "$DATA_DIR/files"
	else
		report FAILED files "$DATA_DIR/files belongs to the user $owner, but the API runs as $uid:$gid. If $owner
                    is right, write AR3MIS_UID=$owner and AR3MIS_GID=$(stat --format=%g "$DATA_DIR/files") into $APP_DIR/.env"
	fi
}

check_port() {
	local port=${API_URL##*:}
	if [[ -n $(docker ps --quiet --filter "name=^$API_CONTAINER\$" 2>/dev/null) ]]; then
		report OK port "$port, in use by the version that is running"
	elif (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
		report FAILED port "$port is used by another program. Set AR3MIS_API_PORT in $APP_DIR/.env"
	else
		report OK port "$port"
	fi
}

check_docker
check_settings
check_disk
check_port
exit $failed
