//! Tokens, cookies and password hashes.
//!
//! A browser session is a row in `sessions`. The browser holds two signed tokens that
//! name it, both in cookies that scripts cannot read:
//! - the access token is sent with every request and expires after minutes;
//! - the refresh token is only sent to `/auth` and is replaced each time it is used.

use std::sync::Arc;

use anyhow::Context;
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use jsonwebtoken::{errors::ErrorKind, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use rand::TryRngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::{config::Config, errors::AppResult, services::sessions::Session};

// Tokens ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenType {
    Access,
    Refresh,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// User ID. Unlike the name or email it never changes.
    pub sub: String,
    /// Session ID.
    pub sid: i64,
    pub token_type: TokenType,
    /// Which refresh token of the session this is, counting up. 0 in access tokens.
    #[serde(default)]
    pub generation: i64,
    pub iat: i64,
    pub exp: i64,
}

impl Claims {
    pub fn user_id(&self) -> Option<i64> {
        self.sub.parse().ok()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TokenError {
    Expired,
    Invalid,
}

pub struct TokenKeys {
    encoding: EncodingKey,
    decoding: DecodingKey,
    csrf: Hmac<Sha256>,
}

impl TokenKeys {
    pub fn new(secret: &str) -> Self {
        Self {
            encoding: EncodingKey::from_secret(secret.as_bytes()),
            decoding: DecodingKey::from_secret(secret.as_bytes()),
            csrf: Hmac::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length"),
        }
    }

    pub fn access_token(&self, session: &Session, lifetime: chrono::Duration) -> AppResult<String> {
        let now = Utc::now();
        self.sign(
            session,
            TokenType::Access,
            0,
            now,
            (now + lifetime).min(session.expires_at),
        )
    }

    /// The same session state always gives the same token. Two tabs that refresh at the
    /// same moment therefore both end up with the valid one.
    pub fn refresh_token(&self, session: &Session) -> AppResult<String> {
        self.sign(
            session,
            TokenType::Refresh,
            session.refresh_generation,
            session.rotated_at,
            session.expires_at,
        )
    }

    fn sign(
        &self,
        session: &Session,
        token_type: TokenType,
        generation: i64,
        issued_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> AppResult<String> {
        let claims = Claims {
            sub: session.user_id.to_string(),
            sid: session.id,
            token_type,
            generation,
            iat: issued_at.timestamp(),
            exp: expires_at.timestamp(),
        };
        let token = jsonwebtoken::encode(&Header::new(Algorithm::HS256), &claims, &self.encoding);
        Ok(token.context("cannot sign a token")?)
    }

    /// Checks signature, expiry and purpose. Whether the session still exists is up to
    /// the database.
    pub fn verify(&self, token: &str, expected: TokenType) -> Result<Claims, TokenError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        match jsonwebtoken::decode::<Claims>(token, &self.decoding, &validation) {
            Ok(data) if data.claims.token_type == expected => Ok(data.claims),
            Ok(_) => Err(TokenError::Invalid),
            Err(error) if matches!(error.kind(), ErrorKind::ExpiredSignature) => {
                Err(TokenError::Expired)
            }
            Err(_) => Err(TokenError::Invalid),
        }
    }

    /// Proves that a request was made by a page that can read our responses, which
    /// other websites cannot. Bound to the session, so it needs no storage.
    pub fn csrf_token(&self, session_id: i64) -> String {
        URL_SAFE_NO_PAD.encode(self.csrf_mac(session_id).finalize().into_bytes())
    }

    pub fn is_csrf_token(&self, session_id: i64, presented: &[u8]) -> bool {
        // Comparing with `verify_slice` takes the same time wherever they differ.
        URL_SAFE_NO_PAD
            .decode(presented)
            .is_ok_and(|presented| self.csrf_mac(session_id).verify_slice(&presented).is_ok())
    }

    fn csrf_mac(&self, session_id: i64) -> Hmac<Sha256> {
        let mut mac = self.csrf.clone();
        mac.update(format!("csrf:{session_id}").as_bytes());
        mac
    }
}

/// 256 random bits for share links and password recovery.
pub fn random_token() -> AppResult<String> {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .context("no randomness available")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn sha256_hex(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

// Cookies ---------------------------------------------------------------------------

pub const ACCESS_COOKIE: &str = "ar3mis_access";
pub const REFRESH_COOKIE: &str = "ar3mis_refresh";

/// Limited to the API, so a separate host that serves the static files never sees them.
const ACCESS_PATH: &str = "/api/v1";
const REFRESH_PATH: &str = "/api/v1/auth";

pub fn with_session_cookies(
    jar: CookieJar,
    config: &Config,
    session: &Session,
    access_token: String,
    refresh_token: String,
) -> CookieJar {
    // Without "remember me" the browser forgets both when it is closed. The access cookie
    // outlives its token on purpose: the server can then say that it expired.
    let max_age = session.remember_me.then(|| {
        let seconds = (session.expires_at - Utc::now()).num_seconds().max(0);
        time::Duration::seconds(seconds)
    });
    let cookie = |name, value, path| {
        let mut cookie = Cookie::build((name, value))
            .path(path)
            .http_only(true)
            .secure(config.cookie_secure)
            .same_site(config.cookie_same_site)
            .build();
        cookie.set_max_age(max_age);
        cookie
    };
    jar.add(cookie(ACCESS_COOKIE, access_token, ACCESS_PATH))
        .add(cookie(REFRESH_COOKIE, refresh_token, REFRESH_PATH))
}

pub fn without_session_cookies(jar: CookieJar) -> CookieJar {
    jar.remove(Cookie::build(ACCESS_COOKIE).path(ACCESS_PATH))
        .remove(Cookie::build(REFRESH_COOKIE).path(REFRESH_PATH))
}

// Passwords -------------------------------------------------------------------------

pub struct Passwords {
    /// Every hash takes about 20 MB and a CPU core. Requests queue up here instead of
    /// exhausting a small machine.
    permits: Arc<Semaphore>,
    /// Compared against when an account does not exist, so that this takes as long as a
    /// wrong password.
    decoy: String,
}

impl Passwords {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            permits: Arc::new(Semaphore::new(2)),
            decoy: hash_password("no account has this password")?,
        })
    }

    pub async fn hash(&self, password: String) -> AppResult<String> {
        self.run(move || hash_password(&password)).await
    }

    pub async fn verify(&self, password: String, hash: Option<String>) -> AppResult<bool> {
        let exists = hash.is_some();
        let hash = hash.unwrap_or_else(|| self.decoy.clone());
        let matches = self.run(move || verify_password(&password, &hash)).await?;
        Ok(exists && matches)
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> AppResult<T> {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .context("shutting down")?;
        let result = tokio::task::spawn_blocking(move || {
            let result = work();
            drop(permit);
            result
        });
        Ok(result
            .await
            .context("hashing a password was interrupted")??)
    }
}

fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default().hash_password(password.as_bytes(), &salt);
    Ok(hash.context("cannot hash a password")?.to_string())
}

/// Takes the parameters from the hash, so the ones made by the FastAPI version work.
fn verify_password(password: &str, hash: &str) -> anyhow::Result<bool> {
    let hash = PasswordHash::new(hash).context("a stored password hash is damaged")?;
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(argon2::password_hash::Error::Password) => Ok(false),
        Err(error) => Err(error).context("cannot check a password"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(expires_in: chrono::Duration) -> Session {
        Session {
            id: 7,
            user_id: 42,
            refresh_generation: 3,
            rotated_at: Utc::now(),
            expires_at: Utc::now() + expires_in,
            remember_me: false,
        }
    }

    #[test]
    fn tokens_only_work_for_their_purpose() {
        let keys = TokenKeys::new("0123456789abcdef0123456789abcdef");
        let session = session(chrono::Duration::days(7));
        let access = keys
            .access_token(&session, chrono::Duration::minutes(15))
            .unwrap();
        let refresh = keys.refresh_token(&session).unwrap();

        let claims = keys.verify(&access, TokenType::Access).unwrap();
        assert_eq!((claims.user_id(), claims.sid), (Some(42), 7));
        assert_eq!(
            keys.verify(&refresh, TokenType::Refresh)
                .unwrap()
                .generation,
            3
        );
        assert_eq!(
            keys.verify(&access, TokenType::Refresh).unwrap_err(),
            TokenError::Invalid
        );
        assert_eq!(
            keys.verify(&refresh, TokenType::Access).unwrap_err(),
            TokenError::Invalid
        );

        let other = TokenKeys::new("another secret that is also 32 characters");
        assert_eq!(
            other.verify(&access, TokenType::Access).unwrap_err(),
            TokenError::Invalid
        );
        // The refresh token is reproducible, see `refresh_token`.
        assert_eq!(keys.refresh_token(&session).unwrap(), refresh);
    }

    #[test]
    fn unsigned_and_expired_tokens_are_refused() {
        let keys = TokenKeys::new("0123456789abcdef0123456789abcdef");
        let expired = keys
            .access_token(
                &session(chrono::Duration::days(7)),
                chrono::Duration::seconds(-1),
            )
            .unwrap();
        assert_eq!(
            keys.verify(&expired, TokenType::Access).unwrap_err(),
            TokenError::Expired
        );
        // An access token never outlives its session.
        let ended = keys
            .access_token(
                &session(chrono::Duration::seconds(-1)),
                chrono::Duration::hours(1),
            )
            .unwrap();
        assert_eq!(
            keys.verify(&ended, TokenType::Access).unwrap_err(),
            TokenError::Expired
        );

        let valid = keys
            .access_token(
                &session(chrono::Duration::days(7)),
                chrono::Duration::hours(1),
            )
            .unwrap();
        let payload = valid.split('.').nth(1).unwrap();
        let unsigned = format!(
            "{}.{payload}.",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#)
        );
        assert_eq!(
            keys.verify(&unsigned, TokenType::Access).unwrap_err(),
            TokenError::Invalid
        );
    }

    #[test]
    fn csrf_tokens_belong_to_one_session() {
        let keys = TokenKeys::new("0123456789abcdef0123456789abcdef");
        let token = keys.csrf_token(7);
        assert!(keys.is_csrf_token(7, token.as_bytes()));
        assert!(!keys.is_csrf_token(8, token.as_bytes()));
        assert!(!keys.is_csrf_token(7, b""));
        assert!(!keys.is_csrf_token(7, &token.as_bytes()[..10]));
    }

    #[test]
    fn password_hashes() {
        let hash = hash_password("correct horse battery").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &hash).unwrap());
        assert!(!verify_password("correct horse batterY", &hash).unwrap());
        assert!(verify_password("x", "plain text").is_err());
    }
}
