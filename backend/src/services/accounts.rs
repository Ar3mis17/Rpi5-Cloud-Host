//! User accounts.

use axum::http::StatusCode;
use shared::{error_code, validation::normalize_email};
use sqlx::{PgConnection, PgPool};

use crate::{
    errors::{unique_violation, AppError, AppResult},
    models::User,
};

/// Adds the account and its storage quota. The caller commits both together.
pub async fn create(
    connection: &mut PgConnection,
    username: &str,
    email: &str,
    password_hash: &str,
    quota_bytes: i64,
) -> AppResult<User> {
    let user = sqlx::query_as!(
        User,
        "INSERT INTO users (username, email, password_hash) VALUES ($1, $2, $3)
         RETURNING id, username, email, password_hash, role, is_active, created_at",
        username,
        normalize_email(email),
        password_hash,
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(taken)?;
    sqlx::query!(
        "INSERT INTO user_storage (user_id, quota_bytes) VALUES ($1, $2)",
        user.id,
        quota_bytes
    )
    .execute(connection)
    .await?;
    Ok(user)
}

/// Explains which unique value is already in use.
pub fn taken(error: sqlx::Error) -> AppError {
    let (field, message) = match unique_violation(&error) {
        Some("users_username_key") => ("username", "This username is already taken."),
        Some("users_email_key" | "users_email_lower_key") => (
            "email",
            "An account with this email address already exists.",
        ),
        _ => return error.into(),
    };
    AppError::field(StatusCode::CONFLICT, error_code::CONFLICT, field, message)
}

pub async fn find_by_email(pool: &PgPool, email: &str) -> AppResult<Option<User>> {
    let user = sqlx::query_as!(
        User,
        "SELECT id, username, email, password_hash, role, is_active, created_at
         FROM users WHERE lower(email) = $1",
        normalize_email(email),
    )
    .fetch_optional(pool)
    .await?;
    Ok(user)
}

/// Replaces the password and makes recovery links that are still on their way useless.
pub async fn set_password(
    connection: &mut PgConnection,
    user_id: i64,
    password_hash: &str,
) -> AppResult<()> {
    sqlx::query!(
        "UPDATE users SET password_hash = $2, updated_at = NOW() WHERE id = $1",
        user_id,
        password_hash
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE password_reset_tokens SET used_at = NOW() WHERE user_id = $1 AND used_at IS NULL",
        user_id
    )
    .execute(connection)
    .await?;
    Ok(())
}
