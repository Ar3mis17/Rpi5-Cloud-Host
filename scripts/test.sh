#!/usr/bin/env bash
# Every check that needs no browser: configuration files, formatting, Clippy, unit tests and
# the tests of the API with a real database and real files. Needs Rust and Docker, but none of
# the settings, data or containers of an installation. For the browser tests, see tests/e2e.
set -euo pipefail
cd "$(dirname "$0")/.."

scripts/check-config.sh
cargo fmt --all --check
cargo clippy --workspace --exclude frontend --all-targets --locked -- --deny warnings
cargo clippy --package frontend --target wasm32-unknown-unknown --locked -- --deny warnings
scripts/with-test-database.sh cargo test --workspace --locked
echo "All checks passed."
