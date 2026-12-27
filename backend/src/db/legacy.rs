use std::process::ExitCode;
use sqlx::PgPool;
use crate::config::Config;
pub async fn upgrade(_: &Config, _: &PgPool, _: bool, _: bool) -> anyhow::Result<ExitCode> { anyhow::bail!("written in the next step") }
