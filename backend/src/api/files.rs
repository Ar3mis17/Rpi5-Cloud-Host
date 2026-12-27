//! Browsing, organizing and downloading files.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
    Json,
};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Deserialize;
use shared::{
    error_code, CreateFolderRequest, FileEntry, FolderListing, NameConflict, PaginatedResponse,
    StorageQuota, UpdateFileRequest,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    errors::{AppError, AppResult},
    extract::{Path, Query, ValidJson},
    middleware::auth::CurrentUser,
    services::file_tree::{self as tree, Page},
    state::AppState,
};

#[derive(Deserialize)]
pub struct PageQuery {
    page: Option<i64>,
    page_size: Option<i64>,
}

impl PageQuery {
    pub fn checked(&self) -> AppResult<Page> {
        let page = Page {
            number: self.page.unwrap_or(1),
            size: self.page_size.unwrap_or(50),
        };
        if !(1..=1_000_000).contains(&page.number) {
            return Err(AppError::bad_request("page must be 1 or higher."));
        }
        if !(1..=200).contains(&page.size) {
            return Err(AppError::bad_request(
                "page_size must be between 1 and 200.",
            ));
        }
        Ok(page)
    }
}

#[derive(Deserialize)]
pub struct ListQuery {
    /// Left out for the top level.
    parent_id: Option<i64>,
    #[serde(default)]
    folders_only: bool,
    // Not flattened into `PageQuery`: serde would then only see text where numbers belong.
    page: Option<i64>,
    page_size: Option<i64>,
}

pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<FolderListing>> {
    let page = PageQuery {
        page: query.page,
        page_size: query.page_size,
    }
    .checked()?;
    let mut connection = state.pool.acquire().await?;
    let breadcrumbs = match query.parent_id {
        Some(folder_id) => tree::breadcrumbs(&mut connection, current.id(), folder_id).await?,
        None => Vec::new(),
    };
    let (items, total) = tree::children(
        &mut connection,
        current.id(),
        query.parent_id,
        query.folders_only,
        &page,
    )
    .await?;
    Ok(Json(FolderListing {
        breadcrumbs,
        page: PaginatedResponse::new(items, total, page.number, page.size),
    }))
}

pub async fn quota(
    State(state): State<AppState>,
    current: CurrentUser,
) -> AppResult<Json<StorageQuota>> {
    Ok(Json(
        tree::quota(&mut *state.pool.acquire().await?, current.id()).await?,
    ))
}

pub async fn create_folder(
    State(state): State<AppState>,
    current: CurrentUser,
    ValidJson(request): ValidJson<CreateFolderRequest>,
) -> AppResult<(StatusCode, Json<FileEntry>)> {
    let mut transaction = state.pool.begin().await?;
    tree::lock(&mut transaction, current.id()).await?;
    tree::require_folder(&mut transaction, current.id(), request.parent_id).await?;
    let name = tree::resolve_name(
        &mut transaction,
        current.id(),
        request.parent_id,
        &request.name,
        NameConflict::Fail,
    )
    .await?;
    let id = tree::insert_folder(&mut transaction, current.id(), request.parent_id, &name).await?;
    let entry = tree::entry(&mut transaction, current.id(), id).await?;
    transaction.commit().await?;
    Ok((StatusCode::CREATED, Json(entry)))
}

pub async fn get(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<FileEntry>> {
    Ok(Json(
        tree::entry(&mut *state.pool.acquire().await?, current.id(), id).await?,
    ))
}

/// Renames, moves or both.
pub async fn update(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
    ValidJson(request): ValidJson<UpdateFileRequest>,
) -> AppResult<Json<FileEntry>> {
    let owner_id = current.id();
    let mut transaction = state.pool.begin().await?;
    tree::lock(&mut transaction, owner_id).await?;
    let entry = tree::entry(&mut transaction, owner_id, id).await?;
    let parent_id = request.parent_id.unwrap_or(entry.parent_id);
    let name = request.name.unwrap_or_else(|| entry.name.clone());
    if parent_id == entry.parent_id && name == entry.name {
        return Ok(Json(entry));
    }
    if parent_id != entry.parent_id {
        tree::require_folder(&mut transaction, owner_id, parent_id).await?;
        if let (true, Some(parent_id)) = (entry.is_folder, parent_id) {
            if tree::is_inside(&mut transaction, owner_id, parent_id, id).await? {
                return Err(AppError::conflict(
                    error_code::FOLDER_CYCLE,
                    "A folder cannot be moved into itself or one of its own subfolders.",
                ));
            }
        }
    }
    tree::resolve_name(
        &mut transaction,
        owner_id,
        parent_id,
        &name,
        NameConflict::Fail,
    )
    .await?;
    tree::relocate(&mut transaction, owner_id, id, parent_id, &name).await?;
    let entry = tree::entry(&mut transaction, owner_id, id).await?;
    transaction.commit().await?;
    Ok(Json(entry))
}

/// Moves an item to the trash. What that means for content, shares and quota is
/// explained at [`tree::move_to_trash`].
pub async fn delete(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    let mut transaction = state.pool.begin().await?;
    tree::lock(&mut transaction, current.id()).await?;
    tree::move_to_trash(&mut transaction, current.id(), id).await?;
    transaction.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
    request: Request,
) -> AppResult<Response> {
    let file = sqlx::query_as!(
        StoredFile,
        r#"SELECT owner_id, name, storage_key AS "storage_key!", mime_type, size_bytes FROM files
           WHERE id = $1 AND owner_id = $2 AND deleted_at IS NULL AND NOT is_folder"#,
        id,
        current.id(),
    )
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::not_found("This file does not exist or was deleted."))?;
    send(&state, file, request).await
}

pub struct StoredFile {
    pub owner_id: i64,
    pub name: String,
    pub storage_key: String,
    pub mime_type: String,
    pub size_bytes: i64,
}

/// Streams a file that the caller is allowed to read. Supports HEAD and byte ranges, so
/// browsers can continue interrupted downloads.
pub async fn send(state: &AppState, file: StoredFile, mut request: Request) -> AppResult<Response> {
    let path = state
        .storage
        .object_path(file.owner_id, &file.storage_key)?;
    let size_on_disk = state
        .storage
        .object_size(file.owner_id, &file.storage_key)
        .await?;
    if size_on_disk != Some(file.size_bytes as u64) {
        // An incomplete file must not look like a successful download.
        tracing::error!(
            owner = file.owner_id,
            expected = file.size_bytes,
            found = size_on_disk,
            "the content of a file is missing or incomplete, run `ar3mis-cloud storage-audit`"
        );
        return Err(AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_code::OBJECT_UNAVAILABLE,
            "The content of this file is missing or damaged on the server.",
        ));
    }

    if file.size_bytes == 0 {
        // No part of nothing can be asked for, but the whole of it can.
        request.headers_mut().remove(header::RANGE);
    }
    let mime = file
        .mime_type
        .parse()
        .unwrap_or(mime_guess::mime::APPLICATION_OCTET_STREAM);
    let Ok(response) = ServeFile::new_with_mime(&path, &mime)
        .oneshot(request)
        .await;
    let mut response = response.map(Body::new);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_DISPOSITION, attachment(&file.name));
    // Should a browser ever display the file after all, it must not act as our website.
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    Ok(response)
}

/// Everything except the characters that RFC 5987 allows unescaped.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// Has the browser save the file under its real name. The plain variant is only used by
/// programs that do not understand the escaped one.
fn attachment(name: &str) -> HeaderValue {
    let plain: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '%') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let value = format!(
        "attachment; filename=\"{plain}\"; filename*=UTF-8''{}",
        utf8_percent_encode(name, ESCAPED)
    );
    HeaderValue::try_from(value).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

#[cfg(test)]
mod tests {
    use super::attachment;

    #[test]
    fn download_names() {
        assert_eq!(
            attachment("report.pdf"),
            "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf"
        );
        assert_eq!(
            attachment("हिंदी \"a\"; b%.txt"),
            "attachment; filename=\"_____ _a_; b_.txt\"; \
             filename*=UTF-8''%E0%A4%B9%E0%A4%BF%E0%A4%82%E0%A4%A6%E0%A5%80%20%22a%22%3B%20b%25.txt"
        );
        // Header injection is not possible even if such a name got into the database.
        let value = attachment("a\r\nSet-Cookie: x=1");
        assert!(!value.as_bytes().iter().any(|b| matches!(b, b'\r' | b'\n')));
    }
}
