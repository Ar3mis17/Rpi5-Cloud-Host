#!/usr/bin/env bash
# Runs a command with a PostgreSQL server that exists only for it: a container of its own that
# keeps everything in memory. The address is in AR3MIS_TEST_DATABASE_URL and DATABASE_URL.
#
#   scripts/with-test-database.sh cargo test --package backend
set -euo pipefail

(($# > 0)) || { echo "Usage: scripts/with-test-database.sh COMMAND [ARGUMENT…]" >&2 && exit 2; }

container=$(docker run --rm --detach --publish 127.0.0.1::5432 --tmpfs /var/lib/postgresql/data \
	--env POSTGRES_PASSWORD=only-for-tests postgres:17-bookworm -c fsync=off -c max_connections=300)
trap 'docker rm --force "$container" >/dev/null' EXIT
address=$(docker port "$container" 5432/tcp | head -n 1)

# Over TCP, because the server that prepares the database only uses a socket.
for _ in {1..120}; do
	docker exec "$container" pg_isready --quiet --host 127.0.0.1 && break
	sleep 0.5
done
export AR3MIS_TEST_DATABASE_URL=postgresql://postgres:only-for-tests@$address/postgres
export DATABASE_URL=$AR3MIS_TEST_DATABASE_URL
"$@"
