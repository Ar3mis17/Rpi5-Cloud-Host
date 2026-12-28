//! Browser sessions in the database. How tokens refer to them is explained in
//! [`crate::auth_utils`].

use chrono::{DateTime, Utc};
use shared::SessionResponse;
use sqlx::{PgConnection, PgPool};

use crate::{auth_utils::Claims, config::Config, errors::AppResult, extract::Client, models::User};

#[derive(Debug, Clone)]
pub struct Session {
    pub id: i64,
    pub user_id: i64,
    pub refresh_generation: i64,
    pub rotated_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub remember_me: bool,
}

/// How long the previous refresh token still works after it was replaced, for tabs that
/// used it at the same moment and for replies that never arrived.
const ROTATION_GRACE_SECONDS: f64 = 30.0;

pub async fn create(
    connection: &mut PgConnection,
    config: &Config,
    user_id: i64,
    client: &Client,
    remember_me: bool,
) -> AppResult<Session> {
    let session = sqlx::query_as!(
        Session,
        "INSERT INTO sessions (user_id, device_name, ip_address, user_agent, remember_me, expires_at)
         VALUES ($1, $2, $3::text::inet, $4, $5, $6)
         RETURNING id, user_id, refresh_generation, rotated_at, expires_at, remember_me",
        user_id,
        client.user_agent.as_deref().map(device_name),
        client.ip.map(|ip| ip.to_string()),
        client.user_agent,
        remember_me,
        Utc::now() + lifetime(config, remember_me),
    )
    .fetch_one(connection)
    .await?;
    Ok(session)
}

fn lifetime(config: &Config, remember_me: bool) -> chrono::Duration {
    if remember_me {
        config.remembered_session_lifetime
    } else {
        config.session_lifetime
    }
}

/// The user of a session, unless the session was revoked or expired or the account was
/// deactivated.
pub async fn active_user(pool: &PgPool, session_id: i64, user_id: i64) -> AppResult<Option<User>> {
    let user = sqlx::query_as!(
        User,
        "SELECT users.id, username, email, password_hash, role, is_active, users.created_at
         FROM sessions JOIN users ON users.id = sessions.user_id
         WHERE sessions.id = $1 AND users.id = $2 AND revoked_at IS NULL AND expires_at > NOW() AND is_active",
        session_id,
        user_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(user)
}

/// Exchanges a refresh token for the next one. `None` means that the session is over.
pub async fn refresh(
    pool: &PgPool,
    config: &Config,
    claims: &Claims,
    client: &Client,
) -> AppResult<Option<(Session, User)>> {
    let Some(user_id) = claims.user_id() else {
        return Ok(None);
    };
    let Some(user) = active_user(pool, claims.sid, user_id).await? else {
        return Ok(None);
    };

    let mut transaction = pool.begin().await?;
    let session = sqlx::query_as!(
        Session,
        "SELECT id, user_id, refresh_generation, rotated_at, expires_at, remember_me
         FROM sessions WHERE id = $1 AND revoked_at IS NULL FOR UPDATE",
        claims.sid,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(session) = session else {
        return Ok(None);
    };

    let since_rotation = (Utc::now() - session.rotated_at).num_milliseconds() as f64 / 1000.0;
    if claims.generation == session.refresh_generation {
        let renewed = sqlx::query_as!(
            Session,
            "UPDATE sessions
             SET refresh_generation = refresh_generation + 1, rotated_at = NOW(), last_used_at = NOW(),
                 expires_at = $2, ip_address = COALESCE($3::text::inet, ip_address)
             WHERE id = $1
             RETURNING id, user_id, refresh_generation, rotated_at, expires_at, remember_me",
            session.id,
            Utc::now() + lifetime(config, session.remember_me),
            client.ip.map(|ip| ip.to_string()),
        )
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Some((renewed, user)))
    } else if claims.generation == session.refresh_generation - 1
        && since_rotation <= ROTATION_GRACE_SECONDS
    {
        // Signing the unchanged session gives the token of the first reply once more.
        Ok(Some((session, user)))
    } else {
        // Somebody kept a token that has long been replaced. Whether that was a thief or
        // the owner cannot be told apart, so neither can continue.
        tracing::warn!(
            session = session.id,
            user = user_id,
            "an old refresh token was used, ending the session"
        );
        revoke_in(&mut transaction, session.id).await?;
        transaction.commit().await?;
        Ok(None)
    }
}

async fn revoke_in(connection: &mut PgConnection, session_id: i64) -> AppResult<()> {
    sqlx::query!(
        "UPDATE sessions SET revoked_at = NOW() WHERE id = $1 AND revoked_at IS NULL",
        session_id
    )
    .execute(connection)
    .await?;
    Ok(())
}

pub async fn list(pool: &PgPool, user_id: i64, current: i64) -> AppResult<Vec<SessionResponse>> {
    let sessions = sqlx::query_as!(
        SessionResponse,
        r#"SELECT id, device_name, host(ip_address) AS ip_address, created_at, last_used_at, expires_at,
                  id = $2 AS "is_current!"
           FROM sessions WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > NOW()
           ORDER BY id = $2 DESC, last_used_at DESC, id DESC"#,
        user_id,
        current,
    )
    .fetch_all(pool)
    .await?;
    Ok(sessions)
}

/// Whether there was such a session to end.
pub async fn revoke(pool: &PgPool, user_id: i64, session_id: i64) -> AppResult<bool> {
    let result = sqlx::query!(
        "UPDATE sessions SET revoked_at = NOW()
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL AND expires_at > NOW()",
        session_id,
        user_id,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Ends all sessions of a user except `keep`.
pub async fn revoke_all(
    connection: &mut PgConnection,
    user_id: i64,
    keep: Option<i64>,
) -> AppResult<()> {
    sqlx::query!(
        "UPDATE sessions SET revoked_at = NOW()
         WHERE user_id = $1 AND revoked_at IS NULL AND id IS DISTINCT FROM $2",
        user_id,
        keep,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Enough for people to recognize their devices, without the details of a user agent.
fn device_name(user_agent: &str) -> String {
    let find = |names: &[(&str, &str)]| {
        names
            .iter()
            .find(|(token, _)| user_agent.contains(token))
            .map(|(_, name)| name.to_string())
    };
    // Order matters: Edge and Opera also claim to be Chrome, and Chrome to be Safari.
    let browser = find(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = find(&[
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    match (browser, system) {
        (Some(browser), Some(system)) => format!("{browser} on {system}"),
        (Some(name), None) | (None, Some(name)) => name,
        (None, None) => user_agent
            .split(['/', ' '])
            .next()
            .unwrap_or_default()
            .chars()
            .take(50)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::device_name;

    #[test]
    fn devices() {
        for (user_agent, expected) in [
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36",
                "Chrome on Windows",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 Edg/140.0",
                "Edge on Windows",
            ),
            ("Mozilla/5.0 (X11; Linux aarch64; rv:140.0) Gecko/20100101 Firefox/140.0", "Firefox on Linux"),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1",
                "Safari on iPhone",
            ),
            ("curl/8.5.0", "curl"),
            ("", ""),
        ] {
            assert_eq!(device_name(user_agent), expected);
        }
    }
}
