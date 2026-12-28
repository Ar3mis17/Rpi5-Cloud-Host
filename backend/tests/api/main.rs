//! Tests of the real program over HTTP, with a real PostgreSQL and real files.
//!
//! Every test has its own database, directory and server process, so tests can crash and
//! restart their server. `scripts/test.sh` starts a disposable PostgreSQL and runs them.

mod support;

mod accounts;
mod files;
mod legacy;
mod operations;
mod shares;
mod uploads;
