//! What every handler can use. One type for the whole application.

use std::{ops::Deref, sync::Arc};

use sqlx::PgPool;

use crate::{
    auth_utils::{Passwords, TokenKeys},
    config::Config,
    middleware::rate_limit::RateLimiter,
    services::{mailer::Mailer, storage::Storage},
};

/// Cheap to clone: all clones share the same services.
#[derive(Clone)]
pub struct AppState(Arc<Services>);

pub struct Services {
    pub config: Config,
    pub pool: PgPool,
    pub storage: Storage,
    pub tokens: TokenKeys,
    pub passwords: Passwords,
    pub limiter: RateLimiter,
    /// `None` when no mail server is configured.
    pub mailer: Option<Mailer>,
}

impl AppState {
    pub fn new(config: Config, pool: PgPool, storage: Storage) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Services {
            tokens: TokenKeys::new(&config.jwt_secret),
            passwords: Passwords::new()?,
            limiter: RateLimiter::new(
                config.auth_rate_limit_attempts,
                config.auth_rate_limit_window,
            ),
            mailer: Mailer::from_config(&config)?,
            config,
            pool,
            storage,
        })))
    }
}

impl Deref for AppState {
    type Target = Services;

    fn deref(&self) -> &Services {
        &self.0
    }
}
