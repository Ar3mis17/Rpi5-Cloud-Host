//! The error type of every handler and how it is reported to clients.

use axum::{
    extract::rejection::{JsonRejection, PathRejection, QueryRejection},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::Value;
use shared::{error_code, ErrorResponse, ValidationErrors};

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The request cannot be fulfilled. The message is shown to the user.
    #[error("{message}")]
    Request {
        status: StatusCode,
        /// One of [`shared::error_code`].
        code: &'static str,
        message: String,
        details: Option<Value>,
        retry_after_seconds: Option<u64>,
    },
    // The causes below are logged. Clients only learn that something failed.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("storage error: {0}")]
    Storage(#[from] std::io::Error),
    #[error("internal error: {0:#}")]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self::Request {
            status,
            code,
            message: message.into(),
            details: None,
            retry_after_seconds: None,
        }
    }

    pub fn with_details(mut self, value: Value) -> Self {
        if let Self::Request { details, .. } = &mut self {
            *details = Some(value);
        }
        self
    }

    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        if let Self::Request {
            retry_after_seconds,
            ..
        } = &mut self
        {
            *retry_after_seconds = Some(seconds);
        }
        self
    }

    /// A problem with one field, in the same form as failed validation.
    pub fn field(
        status: StatusCode,
        code: &'static str,
        field: &str,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        Self::new(status, code, message.clone()).with_details(serde_json::json!({ field: message }))
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            error_code::VALIDATION_ERROR,
            message,
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, error_code::NOT_FOUND, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            error_code::UNAUTHENTICATED,
            "Sign in to continue.",
        )
    }

    pub fn session_ended() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            error_code::SESSION_ENDED,
            "Your session has ended. Sign in again.",
        )
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Request { code, .. } => code,
            Self::Database(error) if is_unavailable(error) => error_code::SERVICE_UNAVAILABLE,
            Self::Storage(error) if is_disk_full(error) => error_code::INSUFFICIENT_STORAGE,
            Self::Database(_) | Self::Storage(_) | Self::Internal(_) => error_code::INTERNAL_ERROR,
        }
    }
}

/// The database cannot be reached or refuses work, as opposed to a failed query.
fn is_unavailable(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::PoolTimedOut
        | sqlx::Error::PoolClosed => true,
        sqlx::Error::Database(error) => error.code().is_some_and(|code| {
            // Connection exceptions, insufficient resources, operator intervention.
            code.starts_with("08") || code.starts_with("53") || code.starts_with("57P")
        }),
        _ => false,
    }
}

/// A lock was not granted within the `lock_timeout` set in [`crate::db`].
pub fn is_lock_timeout(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(error) if error.code().as_deref() == Some("55P03"))
}

/// Name of the constraint that a write violated by being a duplicate.
pub fn unique_violation(error: &sqlx::Error) -> Option<&str> {
    match error {
        sqlx::Error::Database(error) if error.is_unique_violation() => error.constraint(),
        _ => None,
    }
}

fn is_disk_full(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
    )
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let code = self.code();
        let (status, message, details, retry_after) = match self {
            Self::Request {
                status,
                message,
                details,
                retry_after_seconds,
                ..
            } => (status, message, details, retry_after_seconds),
            Self::Database(error) if is_unavailable(&error) => {
                tracing::error!(%error, "the database is unavailable");
                let message =
                    "The server cannot reach its database right now. Try again in a moment.";
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    message.into(),
                    None,
                    Some(5),
                )
            }
            Self::Database(error) if is_lock_timeout(&error) => {
                tracing::warn!(%error, "gave up waiting for a lock");
                let message =
                    "The server is still busy with another change. Try again in a moment.";
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    message.into(),
                    None,
                    Some(5),
                )
            }
            Self::Storage(error) if is_disk_full(&error) => {
                tracing::error!(%error, "the storage disk is full");
                let message = "The server's disk is full. Nothing was stored.";
                (StatusCode::INSUFFICIENT_STORAGE, message.into(), None, None)
            }
            Self::Storage(error) => {
                tracing::error!(%error, "a storage operation failed");
                let message = "The server could not access its storage. Try again, and check the server if it keeps failing.";
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    message.into(),
                    None,
                    None,
                )
            }
            error @ (Self::Database(_) | Self::Internal(_)) => {
                tracing::error!(%error, "a request failed");
                let message = "Something went wrong on the server.";
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    message.into(),
                    None,
                    None,
                )
            }
        };
        let body = ErrorResponse {
            error: code.to_string(),
            message,
            details,
        };
        let mut response = (status, Json(body)).into_response();
        if let Some(seconds) = retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

impl From<ValidationErrors> for AppError {
    fn from(errors: ValidationErrors) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            error_code::VALIDATION_ERROR,
            errors.to_string(),
        )
        .with_details(serde_json::json!(errors.fields()))
    }
}

// Requests that do not even have the right shape. The text of these rejections names
// the offending field or position and never echoes values.

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(
            rejection.status(),
            error_code::VALIDATION_ERROR,
            rejection.body_text(),
        )
    }
}

impl From<PathRejection> for AppError {
    fn from(_: PathRejection) -> Self {
        // IDs that are not even numbers cannot belong to anything.
        Self::not_found("This address does not exist.")
    }
}

impl From<QueryRejection> for AppError {
    fn from(rejection: QueryRejection) -> Self {
        Self::bad_request(rejection.body_text())
    }
}
