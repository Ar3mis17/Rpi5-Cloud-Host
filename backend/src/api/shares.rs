//! Read-only access to single files for people without access to the account.
//!
//! A link is either public, or it belongs to one other account and only works while that
//! account is signed in. Which of the two is decided by the owner and checked on every
//! request, including every download.

use axum::{
    extract::{Request, State},
    http::StatusCode,
    response::Response,
    Extension, Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use shared::{
    error_code, validation::normalize_email, CreateShareRequest, ReceivedShareResponse,
    ShareAccess, SharePermission, ShareResponse, SharedFileResponse,
};

use super::files::{send, StoredFile};
use crate::{
    auth_utils::random_token,
    errors::{AppError, AppResult},
    extract::{Path, Query, ValidJson},
    middleware::auth::CurrentUser,
    services::{accounts, file_tree as tree},
    state::AppState,
};

fn access_to_text(access: ShareAccess) -> &'static str {
    match access {
        ShareAccess::Public => "public",
        ShareAccess::Recipient => "recipient",
    }
}

fn access_from_text(text: &str) -> ShareAccess {
    match text {
        "public" => ShareAccess::Public,
        // Anything else is the stricter kind.
        _ => ShareAccess::Recipient,
    }
}

pub async fn create(
    State(state): State<AppState>,
    current: CurrentUser,
    ValidJson(request): ValidJson<CreateShareRequest>,
) -> AppResult<(StatusCode, Json<ShareResponse>)> {
    let invalid = |field: &str, message: &str| {
        AppError::field(
            StatusCode::UNPROCESSABLE_ENTITY,
            error_code::VALIDATION_ERROR,
            field,
            message,
        )
    };
    if request
        .expires_at
        .is_some_and(|expires_at| expires_at <= Utc::now())
    {
        return Err(invalid(
            "expires_at",
            "The expiry date must be in the future.",
        ));
    }
    let recipient = match (request.access, &request.recipient_email) {
        (ShareAccess::Recipient, Some(email)) => {
            // Keeps signed-in users from trying out who else has an account.
            state.limiter.check(format!("recipient:{}", current.id()))?;
            let recipient = accounts::find_by_email(&state.pool, email)
                .await?
                .filter(|user| user.is_active)
                .ok_or_else(|| {
                    invalid("recipient_email", "Nobody on this server uses this email address. Create a public link instead, or ask them to get an account.")
                })?;
            if recipient.id == current.id() {
                return Err(invalid("recipient_email", "This is your own account."));
            }
            Some((recipient.id, normalize_email(email)))
        }
        _ => None,
    };

    let mut transaction = state.pool.begin().await?;
    // Otherwise the file could be deleted at the same moment and stay shared.
    tree::lock(&mut transaction, current.id()).await?;
    let file = tree::entry(&mut transaction, current.id(), request.file_id).await?;
    if file.is_folder {
        return Err(invalid(
            "file_id",
            "Folders cannot be shared. Share the files inside it.",
        ));
    }
    if let Some((recipient_id, email)) = &recipient {
        let exists = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT FROM shares WHERE file_id = $1 AND recipient_user_id = $2 AND revoked_at IS NULL
                     AND (expires_at IS NULL OR expires_at > NOW())
               ) AS "exists!""#,
            file.id,
            recipient_id,
        )
        .fetch_one(&mut *transaction)
        .await?;
        if exists {
            return Err(AppError::field(
                StatusCode::CONFLICT,
                error_code::CONFLICT,
                "recipient_email",
                format!("This file is already shared with {email}."),
            ));
        }
    }
    let (recipient_id, recipient_email) = recipient.unzip();
    let share = sqlx::query!(
        "INSERT INTO shares (file_id, owner_id, access, recipient_user_id, recipient_email, permissions,
                             share_token, expires_at)
         VALUES ($1, $2, $3, $4, $5, 'read', $6, $7)
         RETURNING id, share_token, created_at",
        file.id,
        current.id(),
        access_to_text(request.access),
        recipient_id,
        recipient_email,
        random_token()?,
        request.expires_at,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;
    tracing::info!(owner = current.id(), share = share.id, "shared a file");

    Ok((
        StatusCode::CREATED,
        Json(ShareResponse {
            id: share.id,
            file_id: file.id,
            file_name: file.name,
            access: request.access,
            recipient_email,
            permissions: SharePermission::Read,
            share_token: share.share_token,
            expires_at: request.expires_at,
            is_expired: false,
            created_at: share.created_at,
        }),
    ))
}

#[derive(Deserialize)]
pub struct ListQuery {
    file_id: Option<i64>,
}

/// Shares the signed-in user has created and not revoked. Expired ones are included, so
/// that it is clear why a link stopped working.
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<Vec<ShareResponse>>> {
    let shares = sqlx::query!(
        r#"SELECT shares.id, file_id, files.name AS file_name, access AS "access!", recipient_email, share_token,
                  expires_at, COALESCE(expires_at <= NOW(), false) AS "is_expired!", shares.created_at
           FROM shares JOIN files ON files.id = file_id
           WHERE shares.owner_id = $1 AND revoked_at IS NULL AND ($2::bigint IS NULL OR file_id = $2)
           ORDER BY shares.created_at DESC, shares.id DESC"#,
        current.id(),
        query.file_id,
    )
    .fetch_all(&state.pool)
    .await?;
    let shares = shares
        .into_iter()
        .map(|share| ShareResponse {
            id: share.id,
            file_id: share.file_id,
            file_name: share.file_name,
            access: access_from_text(&share.access),
            recipient_email: share.recipient_email,
            permissions: SharePermission::Read,
            share_token: share.share_token,
            expires_at: share.expires_at,
            is_expired: share.is_expired,
            created_at: share.created_at,
        })
        .collect();
    Ok(Json(shares))
}

/// Files that others currently share with the signed-in user.
pub async fn list_received(
    State(state): State<AppState>,
    current: CurrentUser,
) -> AppResult<Json<Vec<ReceivedShareResponse>>> {
    let shares = sqlx::query_as!(
        ReceivedShareResponse,
        "SELECT share_token, files.name AS file_name, mime_type, size_bytes, users.username AS owner_username,
                expires_at, shares.created_at
         FROM shares JOIN files ON files.id = file_id JOIN users ON users.id = shares.owner_id
         WHERE recipient_user_id = $1 AND access = 'recipient' AND revoked_at IS NULL
           AND (expires_at IS NULL OR expires_at > NOW()) AND files.deleted_at IS NULL AND users.is_active
         ORDER BY shares.created_at DESC, shares.id DESC",
        current.id(),
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(shares))
}

pub async fn revoke(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    let result = sqlx::query!(
        "UPDATE shares SET revoked_at = NOW() WHERE id = $1 AND owner_id = $2 AND revoked_at IS NULL",
        id,
        current.id(),
    )
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(share_not_found());
    }
    tracing::info!(owner = current.id(), share = id, "revoked a share");
    Ok(StatusCode::NO_CONTENT)
}

fn share_not_found() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        error_code::SHARE_NOT_FOUND,
        "This link does not exist or is no longer shared.",
    )
}

struct OpenShare {
    access: ShareAccess,
    expires_at: Option<DateTime<Utc>>,
    owner_username: String,
    checksum: Option<String>,
    file: StoredFile,
}

/// Finds a share and decides whether the caller may use it.
async fn authorize(
    state: &AppState,
    token: &str,
    viewer: Option<&CurrentUser>,
) -> AppResult<OpenShare> {
    // Nothing else can be one of ours, and PostgreSQL does not even accept every text.
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(share_not_found());
    }
    let share = sqlx::query!(
        r#"SELECT access AS "access!", recipient_user_id, expires_at,
                  COALESCE(expires_at <= NOW(), false) AS "is_expired!",
                  users.username AS owner_username, files.owner_id, files.name, storage_key AS "storage_key!",
                  mime_type, size_bytes, checksum
           FROM shares JOIN files ON files.id = file_id JOIN users ON users.id = shares.owner_id
           WHERE share_token = $1 AND revoked_at IS NULL AND files.deleted_at IS NULL AND NOT is_folder
             AND users.is_active"#,
        token,
    )
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(share_not_found)?;

    let access = access_from_text(&share.access);
    if access == ShareAccess::Recipient {
        // Before anything else, so that outsiders do not even learn whether it expired.
        let viewer = viewer.ok_or_else(|| {
            AppError::new(
                StatusCode::UNAUTHORIZED,
                error_code::SHARE_LOGIN_REQUIRED,
                "This file is shared with one person only. Sign in to open it.",
            )
        })?;
        if Some(viewer.id()) != share.recipient_user_id && viewer.id() != share.owner_id {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                error_code::SHARE_WRONG_RECIPIENT,
                "This file is shared with somebody else. Sign in with the account it was shared with.",
            ));
        }
    }
    if share.is_expired {
        return Err(AppError::new(
            StatusCode::GONE,
            error_code::SHARE_EXPIRED,
            "This link has expired.",
        ));
    }
    Ok(OpenShare {
        access,
        expires_at: share.expires_at,
        owner_username: share.owner_username,
        checksum: share.checksum,
        file: StoredFile {
            owner_id: share.owner_id,
            name: share.name,
            storage_key: share.storage_key,
            mime_type: share.mime_type,
            size_bytes: share.size_bytes,
        },
    })
}

pub async fn open(
    State(state): State<AppState>,
    viewer: Option<Extension<CurrentUser>>,
    Path(token): Path<String>,
) -> AppResult<Json<SharedFileResponse>> {
    let share = authorize(&state, &token, viewer.as_deref()).await?;
    Ok(Json(SharedFileResponse {
        file_name: share.file.name,
        mime_type: share.file.mime_type,
        size_bytes: share.file.size_bytes,
        checksum: share.checksum,
        owner_username: share.owner_username,
        access: share.access,
        expires_at: share.expires_at,
    }))
}

pub async fn download(
    State(state): State<AppState>,
    viewer: Option<Extension<CurrentUser>>,
    Path(token): Path<String>,
    request: Request,
) -> AppResult<Response> {
    let share = authorize(&state, &token, viewer.as_deref()).await?;
    send(&state, share.file, request).await
}
