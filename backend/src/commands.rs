//! The commands of the `ar3mis-cloud` program: the server itself and what its owner needs
//! for administration.

use std::{
    collections::HashSet,
    io::{BufRead, IsTerminal},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    process::ExitCode,
    time::Duration,
};

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use shared::{RegisterRequest, Validate};
use sqlx::{PgConnection, PgPool};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing_subscriber::EnvFilter;

use crate::{
    api::accounts::create_reset_token,
    config::{unknown_variables, Config},
    db::{self, legacy},
    server,
    services::{accounts, mailer::reset_link, storage::Storage},
    state::AppState,
};

const GIB: i64 = 1024 * 1024 * 1024;

#[derive(Parser)]
#[command(
    name = "ar3mis-cloud",
    version,
    about = "Ar3mis Cloud, self-hosted cloud storage"
)]
#[command(after_help = "All settings come from environment variables, see backend/.env.example.")]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Upgrade the database if necessary and run the API server
    Serve,
    /// Create or upgrade the database tables and exit
    Migrate,
    /// Convert a database of the former FastAPI version. Shows what would happen unless --apply is given
    UpgradeLegacy {
        /// Convert the database. The old tables are kept in the schema "legacy_fastapi"
        #[arg(long)]
        apply: bool,
        /// Also read every file and compare it with its stored checksum
        #[arg(long)]
        verify_checksums: bool,
    },
    /// Create an account. Asks for the password, or reads it from standard input
    CreateUser {
        #[arg(long)]
        username: String,
        #[arg(long)]
        email: String,
        /// Storage quota, instead of AR3MIS_DEFAULT_DISK_QUOTA_GB
        #[arg(long, value_parser = clap::value_parser!(i64).range(1..=1_048_576))]
        quota_gb: Option<i64>,
    },
    /// Print a link with which an account can choose a new password, once and for 30 minutes
    ResetLink {
        #[arg(long)]
        email: String,
    },
    /// Change the storage quota of an account
    SetQuota {
        #[arg(long)]
        email: String,
        #[arg(long, value_parser = clap::value_parser!(i64).range(1..=1_048_576))]
        quota_gb: i64,
    },
    /// Compare the database with the files on the disk. Changes nothing
    StorageAudit {
        /// Also read every file and compare it with its stored checksum
        #[arg(long)]
        verify_checksums: bool,
    },
    /// Confirm that the storage directory belongs to this database, after restoring a backup
    AdoptStorage,
    /// Exit successfully if the server on this machine is healthy
    Healthcheck,
}

pub async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let config = Config::from_env()?;
    if let Command::Serve = cli.command {
        log_to_stdout(&config);
        for name in unknown_variables(std::env::vars().map(|(name, _)| name)) {
            tracing::warn!(
                "{name} is set, but there is no such setting. See backend/.env.example."
            );
        }
        server::serve(config).await?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Healthcheck = cli.command {
        return healthcheck(&config).await;
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new("warn"))
        .with_writer(std::io::stderr)
        .init();
    let pool = db::pool(&config);
    db::wait_until_ready(&pool, Duration::from_secs(10)).await?;
    match cli.command {
        Command::Serve | Command::Healthcheck => unreachable!("handled above"),
        Command::Migrate => {
            db::migrate(&pool).await?;
            println!("The database is up to date.");
        }
        Command::UpgradeLegacy {
            apply,
            verify_checksums,
        } => {
            return legacy::upgrade(&config, &pool, apply, verify_checksums).await;
        }
        Command::CreateUser {
            username,
            email,
            quota_gb,
        } => {
            db::migrate(&pool).await?;
            create_user(config, pool, username, email, quota_gb).await?;
        }
        Command::ResetLink { email } => {
            db::migrate(&pool).await?;
            print_reset_link(config, pool, &email).await?;
        }
        Command::SetQuota { email, quota_gb } => {
            db::migrate(&pool).await?;
            set_quota(&pool, &email, quota_gb).await?;
        }
        Command::StorageAudit { verify_checksums } => {
            db::migrate(&pool).await?;
            let storage = server::open_storage(&config, &pool).await?;
            let mut connection = pool.acquire().await?;
            let audit = audit(&storage, &mut connection, verify_checksums).await?;
            print!("{audit}");
            if audit.has_damage() {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::AdoptStorage => {
            db::migrate(&pool).await?;
            adopt_storage(&config, &pool).await?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn log_to_stdout(config: &Config) {
    // SQLx reports the notices of PostgreSQL, such as "relation already exists, skipping".
    let filter = EnvFilter::new(format!("{},sqlx::postgres::notice=warn", config.log_filter));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if config.log_json {
        builder
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .init();
    } else {
        builder.with_ansi(std::io::stdout().is_terminal()).init();
    }
}

async fn create_user(
    config: Config,
    pool: PgPool,
    username: String,
    email: String,
    quota_gb: Option<i64>,
) -> anyhow::Result<()> {
    let password = if std::io::stdin().is_terminal() {
        let password = rpassword::prompt_password("Password (at least 12 characters): ")?;
        if rpassword::prompt_password("The same again: ")? != password {
            bail!("the two passwords are different");
        }
        password
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    };
    let request = RegisterRequest {
        username,
        email,
        password,
    };
    request.validate()?;

    let quota_bytes = quota_gb.map_or(config.default_quota_bytes, |quota| quota * GIB);
    let hash = crate::auth_utils::Passwords::new()?
        .hash(request.password)
        .await?;
    let mut transaction = pool.begin().await?;
    let user = accounts::create(
        &mut transaction,
        &request.username,
        &request.email,
        &hash,
        quota_bytes,
    )
    .await?;
    transaction.commit().await?;
    println!("Created the account of {} ({}).", user.username, user.email);
    Ok(())
}

async fn print_reset_link(config: Config, pool: PgPool, email: &str) -> anyhow::Result<()> {
    let base_url = config
        .public_base_url
        .clone()
        .context("set AR3MIS_PUBLIC_BASE_URL to the address of the app")?;
    let user = accounts::find_by_email(&pool, email)
        .await?
        .with_context(|| format!("there is no account with the address {email}"))?;
    let storage = Storage::open(&config.storage_root, 0, 1)?;
    let state = AppState::new(config, pool, storage)?;
    let token = create_reset_token(&state, user.id).await?;
    println!("{}", reset_link(&base_url, &token));
    eprintln!(
        "Valid once, for 30 minutes. Give it only to {}.",
        user.username
    );
    Ok(())
}

async fn set_quota(pool: &PgPool, email: &str, quota_gb: i64) -> anyhow::Result<()> {
    let user = accounts::find_by_email(pool, email)
        .await?
        .with_context(|| format!("there is no account with the address {email}"))?;
    let used = sqlx::query_scalar!(
        "UPDATE user_storage SET quota_bytes = $2, updated_at = NOW() WHERE user_id = $1 RETURNING used_bytes",
        user.id,
        quota_gb * GIB,
    )
    .fetch_one(pool)
    .await?;
    println!("{} can now store {quota_gb} GB.", user.username);
    if used > quota_gb * GIB {
        println!("More than that is already in use. Nothing is deleted, but nothing can be added either.");
    }
    Ok(())
}

async fn adopt_storage(config: &Config, pool: &PgPool) -> anyhow::Result<()> {
    let storage = Storage::open(&config.storage_root, 0, 1)?;
    let files = sqlx::query!(
        r#"SELECT owner_id, storage_key AS "storage_key!" FROM files WHERE storage_key IS NOT NULL"#
    )
    .fetch_all(pool)
    .await?;
    let mut found = 0;
    for file in &files {
        found += usize::from(
            storage
                .object_size(file.owner_id, &file.storage_key)
                .await?
                .is_some(),
        );
    }
    if found == 0 && !files.is_empty() {
        bail!(
            "none of the {} files in the database is in {}. This is not the right directory.",
            files.len(),
            storage.root().display()
        );
    }
    storage.prepare()?;
    storage.write_marker(&server::storage_id(pool).await?)?;
    println!(
        "{} now belongs to this database. {found} of {} files are there.",
        storage.root().display(),
        files.len()
    );
    if found < files.len() {
        println!("Run `ar3mis-cloud storage-audit` for a list of the missing ones.");
    }
    Ok(())
}

/// The result of comparing the database with the disk.
#[derive(Debug, Default)]
pub struct Audit {
    pub checked: usize,
    pub checksums_verified: bool,
    /// The database knows the file, but the disk does not.
    pub missing: Vec<String>,
    /// Size or checksum differ, or the file cannot be read.
    pub damaged: Vec<String>,
    /// On the disk, but unknown to the database. Harmless except for the space.
    pub unknown: Vec<String>,
    pub wrong_usage: Vec<String>,
}

impl Audit {
    pub fn has_damage(&self) -> bool {
        !(self.missing.is_empty() && self.damaged.is_empty() && self.wrong_usage.is_empty())
    }
}

impl std::fmt::Display for Audit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let how = if self.checksums_verified {
            "size and checksum"
        } else {
            "size"
        };
        writeln!(f, "Checked {how} of {} files.", self.checked)?;
        for (title, entries) in [
            ("Missing on the disk", &self.missing),
            ("Damaged", &self.damaged),
            ("On the disk, but not in the database", &self.unknown),
            ("Wrong usage counter", &self.wrong_usage),
        ] {
            if !entries.is_empty() {
                writeln!(f, "{title}: {}", entries.len())?;
                for entry in entries {
                    writeln!(f, "  {entry}")?;
                }
            }
        }
        if !self.has_damage() {
            writeln!(f, "No damage found.")?;
        }
        Ok(())
    }
}

pub async fn audit(
    storage: &Storage,
    connection: &mut PgConnection,
    verify_checksums: bool,
) -> anyhow::Result<Audit> {
    let mut audit = Audit {
        checksums_verified: verify_checksums,
        ..Audit::default()
    };
    // First the disk: a file that is uploaded in between is then not mistaken for unknown.
    let on_disk = storage
        .objects_on_disk()
        .await
        .context("cannot read the storage directory")?;
    let files = sqlx::query!(
        r#"SELECT id, owner_id, storage_key AS "storage_key!", size_bytes, checksum FROM files
           WHERE storage_key IS NOT NULL ORDER BY id"#
    )
    .fetch_all(&mut *connection)
    .await?;
    let waiting = sqlx::query_scalar!(
        r#"SELECT storage_key AS "storage_key!" FROM object_deletions
           UNION SELECT storage_key FROM upload_sessions WHERE completed_at IS NULL"#
    )
    .fetch_all(&mut *connection)
    .await?;

    for file in &files {
        audit.checked += 1;
        let label = format!(
            "file {}: users/{}/files/{}",
            file.id, file.owner_id, file.storage_key
        );
        match storage.object_size(file.owner_id, &file.storage_key).await {
            Err(error) => audit
                .damaged
                .push(format!("{label} cannot be read: {error}")),
            Ok(None) => audit.missing.push(label),
            Ok(Some(size)) if size != file.size_bytes as u64 => {
                audit.damaged.push(format!(
                    "{label} has {size} instead of {} bytes",
                    file.size_bytes
                ));
            }
            Ok(Some(_)) => {
                if let (true, Some(expected)) = (verify_checksums, &file.checksum) {
                    if storage
                        .object_sha256(file.owner_id, &file.storage_key)
                        .await?
                        != *expected
                    {
                        audit
                            .damaged
                            .push(format!("{label} does not match its checksum"));
                    }
                }
            }
        }
    }

    let known: HashSet<&str> = files
        .iter()
        .map(|file| file.storage_key.as_str())
        .chain(waiting.iter().map(String::as_str))
        .collect();
    for (owner_id, key) in on_disk
        .iter()
        .filter(|(_, key)| !known.contains(key.as_str()))
    {
        // Gone in the meantime if it was just being deleted.
        if storage
            .object_size(*owner_id, key)
            .await
            .ok()
            .flatten()
            .is_some()
        {
            audit.unknown.push(format!("users/{owner_id}/files/{key}"));
        }
    }

    let wrong = sqlx::query!(
        r#"SELECT user_id, used_bytes, COALESCE(actual.size, 0)::bigint AS "actual!"
           FROM user_storage
           LEFT JOIN (SELECT owner_id, SUM(size_bytes) AS size FROM files GROUP BY owner_id) actual
             ON actual.owner_id = user_id
           WHERE used_bytes <> COALESCE(actual.size, 0)"#
    )
    .fetch_all(&mut *connection)
    .await?;
    for user in wrong {
        audit.wrong_usage.push(format!(
            "user {}: {} instead of {} bytes",
            user.user_id, user.used_bytes, user.actual
        ));
    }
    Ok(audit)
}

/// Asks the running server, for containers that have neither curl nor wget.
async fn healthcheck(config: &Config) -> anyhow::Result<ExitCode> {
    let ip = if config.listen.ip().is_unspecified() {
        IpAddr::from(Ipv4Addr::LOCALHOST)
    } else {
        config.listen.ip()
    };
    let address = SocketAddr::new(ip, config.listen.port());
    let response = tokio::time::timeout(Duration::from_secs(8), async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        std::io::Result::Ok(response)
    })
    .await
    .context("the server does not answer")?
    .context("the server cannot be reached")?;
    let healthy = response.starts_with("HTTP/1.1 200 ");
    println!("{}", response.split("\r\n\r\n").nth(1).unwrap_or_default());
    Ok(if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
