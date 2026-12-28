//! Runtime configuration, read once from the environment.
//!
//! All problems are collected and reported together, so a new installation does not
//! have to be fixed one restart at a time. Messages name variables, never values.
//!
//! No `.env` file is loaded automatically: a checkout on the Raspberry Pi contains
//! the production `backend/.env`, and a test run must not pick it up by accident.

use std::{
    fmt::{self, Display},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
    time::Duration,
};

use axum_extra::extract::cookie::SameSite;
use lettre::message::Mailbox;
use sqlx::postgres::PgConnectOptions;
use url::Url;

const MIB: i64 = 1024 * 1024;
const GIB: i64 = 1024 * MIB;

/// Deliberately not `Debug`: it contains secrets.
#[derive(Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub log_filter: String,
    pub log_json: bool,

    pub database: PgConnectOptions,
    pub database_max_connections: u32,

    pub storage_root: PathBuf,
    /// Kept free on the storage disk for the database and the system.
    pub storage_min_free_bytes: u64,
    pub default_quota_bytes: i64,
    pub upload_max_size_bytes: i64,
    pub upload_chunk_size_bytes: i64,
    /// Chunks written to disk at the same time, all users together.
    pub max_concurrent_uploads: usize,
    /// Unfinished uploads one user can have. Each of them reserves quota.
    pub max_pending_uploads_per_user: i64,
    /// An upload is given up this long after its last chunk.
    pub upload_lifetime: chrono::Duration,
    /// `None` keeps deleted items until the user removes them.
    pub trash_retention_days: Option<i64>,

    pub jwt_secret: String,
    pub access_token_lifetime: chrono::Duration,
    pub session_lifetime: chrono::Duration,
    pub remembered_session_lifetime: chrono::Duration,
    pub cookie_secure: bool,
    pub cookie_same_site: SameSite,
    pub registration_enabled: bool,
    pub auth_rate_limit_attempts: usize,
    pub auth_rate_limit_window: Duration,
    /// Take client addresses from `X-Forwarded-For`. Only correct behind a proxy.
    pub trust_proxy_headers: bool,
    /// Origins besides the server's own that may use the API from a browser.
    pub allowed_origins: Vec<String>,
    /// Where users open the app. Links in emails start with it.
    pub public_base_url: Option<Url>,
    /// `None` disables password recovery by email.
    pub smtp: Option<SmtpConfig>,
}

#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub credentials: Option<(String, String)>,
    pub from: Mailbox,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    /// Start unencrypted and upgrade, usually on port 587. Refuses to continue without.
    StartTls,
    /// Encrypted from the start, usually on port 465.
    Tls,
    /// Not encrypted. For a mail catcher on the same machine.
    None,
}

#[derive(Debug)]
pub struct ConfigError(Vec<String>);

impl Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the configuration is incomplete:")?;
        for problem in &self.0 {
            write!(f, "\n  - {problem}")?;
        }
        write!(f, "\nEvery setting is explained in backend/.env.example.")
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::read(|name| std::env::var(name).ok())
    }

    pub fn read(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let mut env = Reader {
            lookup: &lookup,
            problems: Vec::new(),
        };

        let public_base_url = env.base_url("AR3MIS_PUBLIC_BASE_URL");
        let cookie_secure = env.flag("AR3MIS_SESSION_COOKIE_SECURE", true);
        let cookie_same_site = env.same_site("AR3MIS_SESSION_COOKIE_SAMESITE");
        if cookie_same_site == SameSite::None && !cookie_secure {
            env.problem("AR3MIS_SESSION_COOKIE_SAMESITE=none only works with AR3MIS_SESSION_COOKIE_SECURE=true");
        }
        if let Some(url) = &public_base_url {
            let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if url.scheme() == "http" && cookie_secure && !local {
                env.problem(
                    "AR3MIS_PUBLIC_BASE_URL uses http://, where browsers discard the session cookies. \
                     Use https://, or set AR3MIS_SESSION_COOKIE_SECURE=false on a trusted network",
                );
            }
        }

        let config = Self {
            listen: SocketAddr::new(
                env.parse("AR3MIS_HOST", IpAddr::from([127, 0, 0, 1])),
                env.parse("AR3MIS_PORT", 8000),
            ),
            log_filter: env.log_filter("AR3MIS_LOG_LEVEL"),
            log_json: env.choice(
                "AR3MIS_LOG_FORMAT",
                &[("text", false), ("json", true)],
                false,
            ),

            database: env.database(),
            database_max_connections: env.within("AR3MIS_DATABASE_MAX_CONNECTIONS", 10, 2..=100)
                as u32,

            storage_root: env.storage_root("AR3MIS_STORAGE_ROOT"),
            storage_min_free_bytes: (env.within("AR3MIS_STORAGE_MIN_FREE_MB", 1024, 0..=1_048_576)
                * MIB) as u64,
            default_quota_bytes: env.within("AR3MIS_DEFAULT_DISK_QUOTA_GB", 100, 1..=1_048_576)
                * GIB,
            upload_max_size_bytes: env.within("AR3MIS_UPLOAD_MAX_SIZE_MB", 10_240, 1..=1_048_576)
                * MIB,
            upload_chunk_size_bytes: env.within("AR3MIS_UPLOAD_CHUNK_SIZE_MB", 8, 1..=256) * MIB,
            max_concurrent_uploads: env.within("AR3MIS_MAX_CONCURRENT_UPLOADS", 8, 1..=256)
                as usize,
            max_pending_uploads_per_user: env.within(
                "AR3MIS_MAX_PENDING_UPLOADS_PER_USER",
                20,
                1..=1000,
            ),
            upload_lifetime: chrono::Duration::hours(env.within(
                "AR3MIS_UPLOAD_EXPIRE_HOURS",
                48,
                1..=8760,
            )),
            trash_retention_days: match env.within("AR3MIS_TRASH_RETENTION_DAYS", 30, 0..=3650) {
                0 => None,
                days => Some(days),
            },

            jwt_secret: env.jwt_secret("AR3MIS_JWT_SECRET"),
            access_token_lifetime: env.minutes("AR3MIS_ACCESS_TOKEN_EXPIRE_MINUTES", 15),
            session_lifetime: env.minutes("AR3MIS_REFRESH_TOKEN_EXPIRE_MINUTES", 7 * 24 * 60),
            remembered_session_lifetime: env
                .minutes("AR3MIS_REMEMBER_ME_EXPIRE_MINUTES", 30 * 24 * 60),
            cookie_secure,
            cookie_same_site,
            registration_enabled: env.flag("AR3MIS_REGISTRATION_ENABLED", false),
            auth_rate_limit_attempts: env.within("AR3MIS_AUTH_RATE_LIMIT_ATTEMPTS", 10, 1..=100_000)
                as usize,
            auth_rate_limit_window: Duration::from_secs(env.within(
                "AR3MIS_AUTH_RATE_LIMIT_WINDOW_SECONDS",
                60,
                1..=86_400,
            ) as u64),
            trust_proxy_headers: env.flag("AR3MIS_TRUST_PROXY_HEADERS", false),
            allowed_origins: env.origins("AR3MIS_CORS_ALLOW_ORIGINS"),
            smtp: env.smtp(public_base_url.is_some()),
            public_base_url,
        };

        if env.problems.is_empty() {
            Ok(config)
        } else {
            Err(ConfigError(env.problems))
        }
    }
}

const KNOWN_VARIABLES: &[&str] = &[
    "AR3MIS_ACCESS_TOKEN_EXPIRE_MINUTES",
    "AR3MIS_AUTH_RATE_LIMIT_ATTEMPTS",
    "AR3MIS_AUTH_RATE_LIMIT_WINDOW_SECONDS",
    "AR3MIS_CORS_ALLOW_ORIGINS",
    "AR3MIS_DATABASE_HOST",
    "AR3MIS_DATABASE_MAX_CONNECTIONS",
    "AR3MIS_DATABASE_PORT",
    "AR3MIS_DATABASE_URL",
    "AR3MIS_DEFAULT_DISK_QUOTA_GB",
    "AR3MIS_HOST",
    "AR3MIS_JWT_SECRET",
    "AR3MIS_LOG_FORMAT",
    "AR3MIS_LOG_LEVEL",
    "AR3MIS_MAX_CONCURRENT_UPLOADS",
    "AR3MIS_MAX_PENDING_UPLOADS_PER_USER",
    "AR3MIS_PORT",
    "AR3MIS_PUBLIC_BASE_URL",
    "AR3MIS_REFRESH_TOKEN_EXPIRE_MINUTES",
    "AR3MIS_REGISTRATION_ENABLED",
    "AR3MIS_REMEMBER_ME_EXPIRE_MINUTES",
    "AR3MIS_SESSION_COOKIE_SAMESITE",
    "AR3MIS_SESSION_COOKIE_SECURE",
    "AR3MIS_SMTP_FROM",
    "AR3MIS_SMTP_HOST",
    "AR3MIS_SMTP_PASSWORD",
    "AR3MIS_SMTP_PORT",
    "AR3MIS_SMTP_TLS",
    "AR3MIS_SMTP_USERNAME",
    "AR3MIS_STORAGE_MIN_FREE_MB",
    "AR3MIS_STORAGE_ROOT",
    "AR3MIS_TRASH_RETENTION_DAYS",
    "AR3MIS_TRUST_PROXY_HEADERS",
    "AR3MIS_UPLOAD_CHUNK_SIZE_MB",
    "AR3MIS_UPLOAD_EXPIRE_HOURS",
    "AR3MIS_UPLOAD_MAX_SIZE_MB",
];

/// `AR3MIS_` variables that nothing reads: typing errors and settings of earlier
/// versions, which would otherwise be ignored without a word.
pub fn unknown_variables(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut unknown: Vec<String> = names
        .filter(|name| name.starts_with("AR3MIS_") && !KNOWN_VARIABLES.contains(&name.as_str()))
        .collect();
    unknown.sort();
    unknown
}

struct Reader<'a> {
    lookup: &'a dyn Fn(&str) -> Option<String>,
    problems: Vec<String>,
}

impl Reader<'_> {
    fn problem(&mut self, problem: impl Into<String>) {
        self.problems.push(problem.into());
    }

    /// Exactly as set, for passwords. Empty counts as not set, because Compose passes
    /// `NAME=` on as an empty value.
    fn raw(&self, name: &str) -> Option<String> {
        (self.lookup)(name).filter(|value| !value.is_empty())
    }

    fn text(&self, name: &str) -> Option<String> {
        self.raw(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn parse<T: FromStr<Err: Display>>(&mut self, name: &str, default: T) -> T {
        match self.text(name).map(|value| value.parse()) {
            None => default,
            Some(Ok(value)) => value,
            Some(Err(error)) => {
                self.problem(format!("{name} is not valid: {error}"));
                default
            }
        }
    }

    fn within(&mut self, name: &str, default: i64, range: std::ops::RangeInclusive<i64>) -> i64 {
        let value = self.parse(name, default);
        if range.contains(&value) {
            value
        } else {
            self.problem(format!(
                "{name} must be between {} and {}",
                range.start(),
                range.end()
            ));
            default
        }
    }

    fn minutes(&mut self, name: &str, default: i64) -> chrono::Duration {
        chrono::Duration::minutes(self.within(name, default, 1..=5_256_000))
    }

    fn choice<T: Copy>(&mut self, name: &str, choices: &[(&str, T)], default: T) -> T {
        let Some(value) = self.text(name) else {
            return default;
        };
        match choices
            .iter()
            .find(|(choice, _)| value.eq_ignore_ascii_case(choice))
        {
            Some((_, value)) => *value,
            None => {
                let choices: Vec<_> = choices.iter().map(|(choice, _)| *choice).collect();
                self.problem(format!("{name} must be one of: {}", choices.join(", ")));
                default
            }
        }
    }

    fn flag(&mut self, name: &str, default: bool) -> bool {
        self.choice(
            name,
            &[("true", true), ("false", false), ("1", true), ("0", false)],
            default,
        )
    }

    fn same_site(&mut self, name: &str) -> SameSite {
        let choices = [
            ("strict", SameSite::Strict),
            ("lax", SameSite::Lax),
            ("none", SameSite::None),
        ];
        self.choice(name, &choices, SameSite::Strict)
    }

    fn log_filter(&mut self, name: &str) -> String {
        let filter = self
            .text(name)
            .unwrap_or_else(|| "info".into())
            .to_lowercase();
        if tracing_subscriber::EnvFilter::try_new(&filter).is_err() {
            self.problem(format!("{name} must be error, warn, info, debug or trace"));
        }
        filter
    }

    fn storage_root(&mut self, name: &str) -> PathBuf {
        let path = PathBuf::from(self.text(name).unwrap_or_default());
        if !path.is_absolute() {
            self.problem(format!(
                "{name} must be set to the absolute path of the directory that holds the files"
            ));
        }
        path
    }

    fn jwt_secret(&mut self, name: &str) -> String {
        let secret = self.text(name).unwrap_or_default();
        if secret.len() < 32 || is_placeholder(&secret) {
            self.problem(format!(
                "{name} must be a random secret of at least 32 characters. Create one with: openssl rand -hex 32"
            ));
        }
        secret
    }

    /// Either a complete URL or the `POSTGRES_` variables that the database container
    /// is initialized with, so that the password is written down only once.
    fn database(&mut self) -> PgConnectOptions {
        if let Some(url) = self.raw("AR3MIS_DATABASE_URL") {
            // The error of the parser may quote parts of the URL, which holds the password.
            return PgConnectOptions::from_str(&url).unwrap_or_else(|_| {
                self.problem("AR3MIS_DATABASE_URL is not a valid postgresql:// URL");
                PgConnectOptions::new_without_pgpass()
            });
        }
        let mut required = |name: &str| {
            let value = self.raw(name).filter(|value| !is_placeholder(value));
            if value.is_none() {
                self.problem(format!(
                    "{name} must be set, or AR3MIS_DATABASE_URL instead"
                ));
            }
            value.unwrap_or_default()
        };
        let (user, password) = (required("POSTGRES_USER"), required("POSTGRES_PASSWORD"));
        let database = required("POSTGRES_DB");
        PgConnectOptions::new_without_pgpass()
            .host(
                &self
                    .text("AR3MIS_DATABASE_HOST")
                    .unwrap_or_else(|| "127.0.0.1".into()),
            )
            .port(self.parse("AR3MIS_DATABASE_PORT", 5432))
            .username(&user)
            .password(&password)
            .database(&database)
    }

    fn base_url(&mut self, name: &str) -> Option<Url> {
        let text = self.text(name)?;
        match Url::parse(&text) {
            Ok(url)
                if matches!(url.scheme(), "http" | "https")
                    && url.path() == "/"
                    && url.query().is_none() =>
            {
                Some(url)
            }
            _ => {
                self.problem(format!(
                    "{name} must look like https://cloud.example.com, without a path"
                ));
                None
            }
        }
    }

    fn origins(&mut self, name: &str) -> Vec<String> {
        let text = self.text(name).unwrap_or_default();
        let mut origins = Vec::new();
        for entry in text
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            match Url::parse(entry) {
                Ok(url) if matches!(url.scheme(), "http" | "https") && url.path() == "/" => {
                    origins.push(url.origin().ascii_serialization());
                }
                _ => self.problem(format!(
                    "{name} must be a comma-separated list of origins like https://cloud.example.com"
                )),
            }
        }
        origins
    }

    fn smtp(&mut self, has_public_url: bool) -> Option<SmtpConfig> {
        let host = self.text("AR3MIS_SMTP_HOST")?;
        let choices = [
            ("starttls", SmtpTls::StartTls),
            ("tls", SmtpTls::Tls),
            ("none", SmtpTls::None),
        ];
        let tls = self.choice("AR3MIS_SMTP_TLS", &choices, SmtpTls::StartTls);
        let port = self.parse(
            "AR3MIS_SMTP_PORT",
            match tls {
                SmtpTls::StartTls => 587,
                SmtpTls::Tls => 465,
                SmtpTls::None => 25,
            },
        );
        let credentials = match (
            self.text("AR3MIS_SMTP_USERNAME"),
            self.raw("AR3MIS_SMTP_PASSWORD"),
        ) {
            (Some(username), Some(password)) => Some((username, password)),
            (None, None) => None,
            _ => {
                self.problem("AR3MIS_SMTP_USERNAME and AR3MIS_SMTP_PASSWORD must be set together");
                None
            }
        };
        if !has_public_url {
            self.problem(
                "AR3MIS_PUBLIC_BASE_URL must be set for the links in password recovery emails",
            );
        }
        let from = self
            .text("AR3MIS_SMTP_FROM")
            .and_then(|from| from.parse().ok());
        if from.is_none() {
            self.problem(
                "AR3MIS_SMTP_FROM must be an address like Ar3mis Cloud <cloud@example.com>",
            );
        }
        Some(SmtpConfig {
            host,
            port,
            tls,
            credentials,
            from: from?,
        })
    }
}

/// Text that was copied from a template without being replaced.
fn is_placeholder(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    value.starts_with('<') || value.contains("change-me") || value.contains("changeme")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    fn read(extra: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let mut values: HashMap<&str, &str> = HashMap::from([
            (
                "AR3MIS_DATABASE_URL",
                "postgresql://user:secret-password@db/name",
            ),
            ("AR3MIS_JWT_SECRET", SECRET),
            ("AR3MIS_STORAGE_ROOT", "/data"),
        ]);
        values.extend(extra.iter().copied());
        Config::read(|name| values.get(name).map(|value| value.to_string()))
    }

    fn problems(extra: &[(&str, &str)]) -> String {
        read(extra)
            .err()
            .expect("configuration should be refused")
            .to_string()
    }

    #[test]
    fn safe_defaults() {
        let config = read(&[]).unwrap();
        assert_eq!(config.listen.to_string(), "127.0.0.1:8000");
        assert!(!config.registration_enabled);
        assert!(config.cookie_secure);
        assert_eq!(config.cookie_same_site, SameSite::Strict);
        assert!(!config.trust_proxy_headers);
        assert!(config.smtp.is_none());
        assert!(config.allowed_origins.is_empty());
        assert_eq!(config.default_quota_bytes, 100 * GIB);
        assert_eq!(config.trash_retention_days, Some(30));
    }

    #[test]
    fn everything_missing_is_reported_at_once_without_values() {
        let error = Config::read(|_| None).err().unwrap().to_string();
        for name in [
            "POSTGRES_USER",
            "POSTGRES_PASSWORD",
            "POSTGRES_DB",
            "AR3MIS_JWT_SECRET",
            "AR3MIS_STORAGE_ROOT",
        ] {
            assert!(error.contains(name), "{name} missing in:\n{error}");
        }
        let error = problems(&[
            ("AR3MIS_DATABASE_URL", "nonsense secret-password"),
            ("AR3MIS_PORT", "secret-port"),
        ]);
        assert!(error.contains("AR3MIS_DATABASE_URL") && error.contains("AR3MIS_PORT"));
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn placeholders_and_weak_secrets_are_refused() {
        for secret in [
            "",
            "short",
            "<paste the output of openssl rand -hex 32>",
            "change-me-change-me-change-me-change-me",
        ] {
            assert!(
                problems(&[("AR3MIS_JWT_SECRET", secret)]).contains("AR3MIS_JWT_SECRET"),
                "{secret}"
            );
        }
    }

    #[test]
    fn database_from_the_variables_of_the_container() {
        let config = read(&[
            ("AR3MIS_DATABASE_URL", ""),
            ("POSTGRES_USER", "ar3mis_app"),
            ("POSTGRES_PASSWORD", "p@ss/word?#%"),
            ("POSTGRES_DB", "ar3mis_cloud"),
            ("AR3MIS_DATABASE_HOST", "db"),
        ])
        .unwrap();
        assert_eq!(config.database.get_host(), "db");
        assert_eq!(config.database.get_username(), "ar3mis_app");
        assert_eq!(config.database.get_database(), Some("ar3mis_cloud"));
    }

    #[test]
    fn ranges_and_choices() {
        assert!(problems(&[("AR3MIS_UPLOAD_CHUNK_SIZE_MB", "0")]).contains("between 1 and 256"));
        assert!(
            problems(&[("AR3MIS_REGISTRATION_ENABLED", "maybe")]).contains("one of: true, false")
        );
        assert!(problems(&[("AR3MIS_STORAGE_ROOT", "relative/path")]).contains("absolute path"));
        assert!(read(&[("AR3MIS_TRASH_RETENTION_DAYS", "0")])
            .unwrap()
            .trash_retention_days
            .is_none());
        let config = read(&[(
            "AR3MIS_CORS_ALLOW_ORIGINS",
            "http://127.0.0.1:8080, https://a.example/",
        )])
        .unwrap();
        assert_eq!(
            config.allowed_origins,
            ["http://127.0.0.1:8080", "https://a.example"]
        );
        assert!(
            problems(&[("AR3MIS_CORS_ALLOW_ORIGINS", "*")]).contains("AR3MIS_CORS_ALLOW_ORIGINS")
        );
    }

    #[test]
    fn cookies_that_browsers_would_discard() {
        let http = ("AR3MIS_PUBLIC_BASE_URL", "http://cloud.example");
        assert!(problems(&[http]).contains("AR3MIS_SESSION_COOKIE_SECURE"));
        assert!(read(&[http, ("AR3MIS_SESSION_COOKIE_SECURE", "false")]).is_ok());
        assert!(read(&[("AR3MIS_PUBLIC_BASE_URL", "http://localhost:8080")]).is_ok());
        assert!(problems(&[
            ("AR3MIS_SESSION_COOKIE_SAMESITE", "none"),
            ("AR3MIS_SESSION_COOKIE_SECURE", "false"),
        ])
        .contains("SAMESITE"));
    }

    #[test]
    fn mail_needs_a_sender_and_a_public_address() {
        let error = problems(&[
            ("AR3MIS_SMTP_HOST", "mail.example"),
            ("AR3MIS_SMTP_USERNAME", "me"),
        ]);
        for name in [
            "AR3MIS_SMTP_FROM",
            "AR3MIS_PUBLIC_BASE_URL",
            "AR3MIS_SMTP_PASSWORD",
        ] {
            assert!(error.contains(name), "{name} missing in:\n{error}");
        }
        let config = read(&[
            ("AR3MIS_SMTP_HOST", "mail.example"),
            ("AR3MIS_SMTP_FROM", "Ar3mis Cloud <cloud@example.com>"),
            ("AR3MIS_PUBLIC_BASE_URL", "https://cloud.example.com"),
        ])
        .unwrap();
        assert_eq!(config.smtp.unwrap().port, 587);
    }

    #[test]
    fn stale_and_misspelled_variables_are_found() {
        let names = ["AR3MIS_JWT_ALGORITHM", "AR3MIS_PORT", "PATH", "AR3MIS_PROT"];
        assert_eq!(
            unknown_variables(names.iter().map(|n| n.to_string())),
            ["AR3MIS_JWT_ALGORITHM", "AR3MIS_PROT"]
        );
    }

    #[test]
    fn the_template_has_every_setting_with_its_real_default() {
        let template = include_str!("../.env.example");
        let settings: Vec<(&str, &str)> = template
            .lines()
            .filter_map(|line| line.trim_start_matches("# ").split_once('='))
            .filter(|(name, _)| name.starts_with("AR3MIS_") && !name.contains(' '))
            .collect();
        let mut names: Vec<_> = settings.iter().map(|(name, _)| *name).collect();
        names.sort();
        assert_eq!(names, KNOWN_VARIABLES);

        let without = [
            "AR3MIS_PUBLIC_BASE_URL",
            "AR3MIS_DATABASE_URL",
            "AR3MIS_STORAGE_ROOT",
        ];
        let shown: Vec<_> = settings
            .into_iter()
            .filter(|(name, value)| !value.is_empty() && !without.contains(name))
            .collect();
        let (real, shown) = (read(&[]).unwrap(), read(&shown).unwrap());
        macro_rules! same {
            ($($field:ident),+ $(,)?) => {
                $(assert_eq!(real.$field, shown.$field, stringify!($field));)+
            };
        }
        same!(
            listen,
            log_filter,
            log_json,
            database_max_connections,
            storage_min_free_bytes,
            default_quota_bytes,
            upload_max_size_bytes,
            upload_chunk_size_bytes,
            max_concurrent_uploads,
            max_pending_uploads_per_user,
            upload_lifetime,
            trash_retention_days,
            access_token_lifetime,
            session_lifetime,
            remembered_session_lifetime,
            cookie_secure,
            cookie_same_site,
            registration_enabled,
            auth_rate_limit_attempts,
            auth_rate_limit_window,
            trust_proxy_headers,
            allowed_origins,
        );
        assert!(shown.smtp.is_none());
    }
}
