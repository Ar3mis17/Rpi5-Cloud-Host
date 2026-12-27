//! Connecting to PostgreSQL and bringing its schema up to date.

use std::{collections::BTreeSet, time::Duration};

use anyhow::{bail, Context};
use sqlx::{
    migrate::{MigrateError, Migrator},
    postgres::PgPoolOptions,
    ConnectOptions, PgConnection, PgPool,
};

use crate::config::Config;

pub mod legacy;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Creates the pool without connecting. See [`wait_until_ready`].
pub fn pool(config: &Config) -> PgPool {
    let options = config
        .database
        .clone()
        .application_name("ar3mis-cloud")
        // Nothing in the application holds a lock for long except the completion of a
        // large upload. Waiting longer than this is better reported than endured.
        .options([("lock_timeout", "10s")])
        .log_statements(tracing::log::LevelFilter::Trace)
        .log_slow_statements(tracing::log::LevelFilter::Warn, Duration::from_secs(2));
    PgPoolOptions::new()
        .max_connections(config.database_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy_with(options)
}

/// After a reboot the database container may need longer to start than this one.
pub async fn wait_until_ready(pool: &PgPool, patience: Duration) -> anyhow::Result<()> {
    let deadline = tokio::time::Instant::now() + patience;
    loop {
        match sqlx::query("SELECT 1").execute(pool).await {
            Ok(_) => return Ok(()),
            // Wrong credentials or a missing database do not fix themselves.
            Err(error @ sqlx::Error::Database(_)) if !is_starting_up(&error) => {
                return Err(error).context("the database refused the connection");
            }
            Err(error) if tokio::time::Instant::now() >= deadline => {
                return Err(error).context("the database cannot be reached");
            }
            Err(error) => {
                tracing::info!(%error, "waiting for the database");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

fn is_starting_up(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(error) if error.code().as_deref() == Some("57P03"))
}

/// What the `public` schema of the database contains.
#[derive(Debug, PartialEq, Eq)]
pub enum SchemaState {
    Empty,
    /// Created and tracked by the migrations of this application.
    Managed,
    /// Exactly the result of `001_initial.sql`, but run by hand and not tracked.
    UntrackedInitial,
    /// Created by the former FastAPI version.
    LegacyFastApi,
    Unknown(Vec<String>),
}

pub async fn inspect(connection: &mut PgConnection) -> sqlx::Result<SchemaState> {
    let columns = columns_of(connection, "public").await?;
    let tables: BTreeSet<&str> = columns.iter().map(|column| column.0.as_str()).collect();

    if tables.contains("_sqlx_migrations") {
        let applied: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM public._sqlx_migrations WHERE success")
                .fetch_one(&mut *connection)
                .await?;
        if applied > 0 {
            return Ok(SchemaState::Managed);
        }
    }
    let tables: Vec<String> = tables
        .into_iter()
        .filter(|table| *table != "_sqlx_migrations")
        .map(Into::into)
        .collect();
    if tables.is_empty() {
        return Ok(SchemaState::Empty);
    }

    let has = |table: &str, column: &str| {
        columns
            .iter()
            .any(|entry| entry.0 == table && entry.1 == column)
    };
    if has("shares", "share_token_hash")
        && has("sessions", "token_hash")
        && has("user_storage", "id")
        && has("files", "storage_key")
        && !has("files", "is_folder")
    {
        return Ok(SchemaState::LegacyFastApi);
    }

    let expected = columns_created_by_initial_migration(connection).await?;
    let found: BTreeSet<Column> = columns
        .into_iter()
        .filter(|column| column.0 != "_sqlx_migrations")
        .collect();
    if found == expected {
        return Ok(SchemaState::UntrackedInitial);
    }
    Ok(SchemaState::Unknown(tables))
}

/// Table, column, type, maximum length and whether NULL is allowed.
type Column = (String, String, String, Option<i32>, bool);

async fn columns_of(connection: &mut PgConnection, schema: &str) -> sqlx::Result<BTreeSet<Column>> {
    let columns: Vec<Column> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text, character_maximum_length::int4,
                is_nullable = 'YES'
         FROM information_schema.columns WHERE table_schema = $1",
    )
    .bind(schema)
    .fetch_all(connection)
    .await?;
    Ok(columns.into_iter().collect())
}

/// Runs the first migration in a scratch schema that is rolled back again.
async fn columns_created_by_initial_migration(
    connection: &mut PgConnection,
) -> sqlx::Result<BTreeSet<Column>> {
    use sqlx::Connection;
    const SCRATCH: &str = "ar3mis_schema_check";
    let initial = MIGRATOR.iter().next().expect("there is a first migration");
    let mut transaction = connection.begin().await?;
    sqlx::raw_sql(&format!(
        "CREATE SCHEMA {SCRATCH}; SET LOCAL search_path TO {SCRATCH}"
    ))
    .execute(&mut *transaction)
    .await?;
    sqlx::raw_sql(&initial.sql)
        .execute(&mut *transaction)
        .await?;
    let columns = columns_of(&mut transaction, SCRATCH).await?;
    transaction.rollback().await?;
    Ok(columns)
}

/// Creates or upgrades the tables. Stops without changing anything if the database
/// holds something this application did not create.
pub async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    let mut connection = pool.acquire().await.context("cannot reach the database")?;
    let state = inspect(&mut connection)
        .await
        .context("cannot inspect the database")?;
    drop(connection);
    match state {
        SchemaState::Empty | SchemaState::Managed | SchemaState::UntrackedInitial => {}
        SchemaState::LegacyFastApi => bail!(
            "this database was created by the former FastAPI version of Ar3mis Cloud. Nothing was changed.\n\
             Make a backup, then convert it with:\n\
             \x20 ar3mis-cloud upgrade-legacy            shows what would happen\n\
             \x20 ar3mis-cloud upgrade-legacy --apply    converts the database and keeps the old tables\n\
             The section \"Upgrading from the FastAPI version\" in README.md explains every step."
        ),
        SchemaState::Unknown(tables) => bail!(
            "this database contains tables that Ar3mis Cloud does not recognize: {}. Nothing was changed.\n\
             Check that the database settings point to the right database. To start fresh, use an empty\n\
             database. To recover an earlier state, restore a backup as described in README.md.",
            tables.join(", ")
        ),
    }
    MIGRATOR.run(pool).await.map_err(explain)?;
    Ok(())
}

fn explain(error: MigrateError) -> anyhow::Error {
    match error {
        MigrateError::VersionMissing(version) => anyhow::anyhow!(
            "this database was already upgraded by a newer version of Ar3mis Cloud (migration {version}). \
             Nothing was changed. Run that version again, or restore the backup made before the upgrade."
        ),
        MigrateError::VersionMismatch(version) => anyhow::anyhow!(
            "migration {version} is not the one this database was created with. Nothing was changed. \
             Files in backend/migrations must not be edited once they have been released."
        ),
        error => anyhow::Error::new(error).context("the database could not be upgraded and was left as it was"),
    }
}
