#!/usr/bin/env bash
# Checks the scripts, the Compose files and the configuration of Caddy without starting any of
# it. Needs only Docker, and neither reads nor changes the settings of an installation.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "Scripts"
docker run --rm --volume "$PWD:/mnt:ro" koalaman/shellcheck:v0.10.0 --external-sources \
	--source-path=scripts scripts/*.sh caddy/config/*.sh frontend/*.sh

echo "Compose files"
# compose.yaml needs backend/.env, which only an installation has. An empty one in another
# directory takes its place, so that this works without one and never reads the real one.
project=$(mktemp -d)
trap 'rm -rf "$project"' EXIT
mkdir "$project/backend" && touch "$project/backend/.env"
check_compose() {
	docker compose --project-directory "$project" --env-file /dev/null "${@/#/--file=}" config --quiet
}
check_compose compose.yaml
check_compose compose.local.yaml
check_compose compose.yaml scripts/restore.compose.yaml

echo "Caddy"
# The version on the Raspberry Pi, with the app from Vercel and with the one from its own disk.
caddy() {
	docker run --rm --volume "$PWD/caddy/config:/etc/caddy:ro" --tmpfs /var/caddy --tmpfs /var/log/caddy \
		--env AR3MIS_SITE_ADDRESS=https://cloud.example.com --env AR3MIS_TLS=internal \
		--env AR3MIS_VERCEL_URL=https://app.example.com --env AR3MIS_FRONTEND="$1" \
		caddy:2.8.4-alpine caddy "${@:2}" 2>&1
}
for frontend in vercel local; do
	output=$(caddy $frontend validate --config /etc/caddy/Caddyfile) || { echo "$output" && exit 1; }
done
# The same with a tunnel in front of it.
output=$(docker run --rm --volume "$PWD/caddy/config:/etc/caddy:ro" --tmpfs /var/caddy --tmpfs /var/log/caddy \
	--env AR3MIS_HTTPS=tunnel --env AR3MIS_SITE_ADDRESS=http://:8090 --env AR3MIS_VERCEL_URL=https://app.example.com \
	caddy:2.8.4-alpine caddy validate --config /etc/caddy/Caddyfile 2>&1) || { echo "$output" && exit 1; }
for file in Caddyfile app.caddy; do
	caddy vercel fmt --diff /etc/caddy/$file >/dev/null || {
		echo "caddy/config/$file is not formatted. Run: caddy fmt --overwrite caddy/config/$file" && exit 1
	}
done
echo "The configuration is valid."
