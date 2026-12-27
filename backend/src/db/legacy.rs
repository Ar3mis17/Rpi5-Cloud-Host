use crate::config::Config;
use sqlx::PgPool;
use std::process::ExitCode;
pub async fn upgrade(_: &Config, _: &PgPool, _: bool, _: bool) -> anyhow::Result<ExitCode> {
    anyhow::bail!("written in the next step")
}
