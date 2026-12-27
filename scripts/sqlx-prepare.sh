#!/usr/bin/env bash
# Writes down in .sqlx what PostgreSQL says about every query, so that a build needs no
# database. Run it after changing a query or a migration, and commit the result. With --check,
# it only finds out whether that was forgotten.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo sqlx --version >/dev/null 2>&1 || {
	echo "sqlx-cli is missing. Install it with:" >&2
	echo "  cargo install --locked --no-default-features --features rustls,postgres sqlx-cli@0.8.6" >&2
	exit 1
}
# shellcheck disable=SC2016
scripts/with-test-database.sh bash -c '
	set -euo pipefail
	cargo sqlx migrate run --source backend/migrations
	cargo sqlx prepare --workspace "$@" -- --package backend --all-targets
' - "$@"
