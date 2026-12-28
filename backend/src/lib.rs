//! The Ar3mis Cloud API server.
//!
//! `api` holds the HTTP handlers, `services` what they work with (accounts, sessions,
//! the file tree, storage on disk, mail), `middleware` what runs around them, and
//! `commands` the administrative commands of the `ar3mis-cloud` program.

pub mod api;
pub mod auth_utils;
pub mod commands;
pub mod config;
pub mod db;
pub mod errors;
pub mod extract;
pub mod middleware;
pub mod models;
pub mod server;
pub mod services;
pub mod state;
