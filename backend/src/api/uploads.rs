//! Resumable uploads.
//!
//! 1. `POST /uploads/initiate` reserves quota and answers with the chunk size and the
//!    number of chunks. An empty file has none.
//! 2. `POST /uploads/{id}/chunk?chunk_number=N` takes the raw bytes of one chunk, counted
//!    from 1, in any order. The answer comes once they are safely on the disk. Sending the
//!    same chunk again is fine, sending a different one is refused.
//! 3. `GET /uploads/{id}/status` tells what has arrived, also after a restart.
//! 4. `POST /uploads/{id}/complete` puts the file together. Success means that it can be
//!    downloaded. It can be repeated and always answers with the same file.
//!
//! `DELETE /uploads/{id}` gives an unfinished upload up.

use std::time::Duration;

use anyhow::Context;
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use shared::{
    chunk_count, chunk_range, error_code, ChunkReceipt, FileEntry, NameConflict, ReceivedChunk,
    UploadCompleteRequest, UploadInitiateRequest, UploadInitiateResponse, UploadState,
    UploadStatusResponse,
};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    errors::{is_lock_timeout, AppError, AppResult},
    extract::{Path, Query, ValidJson},
    middleware::auth::CurrentUser,
    services::{
        file_tree::{self as tree, NewFile},
        janitor,
        storage::{AssembleError, ReceiveError, StoredChunk},
    },
    state::AppState,
};

/// Longer than this, a client is told to ask again instead of being kept waiting.
const PATIENCE: Duration = Duration::from_secs(10);

pub async fn initiate(
    State(state): State<AppState>,
    current: CurrentUser,
    ValidJson(request): ValidJson<UploadInitiateRequest>,
) -> AppResult<(StatusCode, Json<UploadInitiateResponse>)> {
    let owner_id = current.id();
    let size = request.size_bytes;
    if size > state.config.upload_max_size_bytes {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            error_code::FILE_TOO_LARGE,
            format!(
                "Files can have at most {} on this server.",
                human_size(state.config.upload_max_size_bytes)
            ),
        ));
    }

    let mut transaction = state.pool.begin().await?;
    let usage = tree::lock(&mut transaction, owner_id).await?;
    // Better now than after hours of uploading.
    tree::require_folder(&mut transaction, owner_id, request.parent_id).await?;
    if request.on_conflict == NameConflict::Fail {
        tree::resolve_name(
            &mut transaction,
            owner_id,
            request.parent_id,
            &request.filename,
            NameConflict::Fail,
        )
        .await?;
    }

    let own = sqlx::query!(
        r#"SELECT COUNT(*) AS "count!", COALESCE(SUM(size_bytes), 0)::bigint AS "reserved!"
           FROM upload_sessions WHERE owner_id = $1 AND completed_at IS NULL AND expires_at > NOW()"#,
        owner_id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    if own.count >= state.config.max_pending_uploads_per_user {
        return Err(AppError::new(
            StatusCode::TOO_MANY_REQUESTS,
            error_code::TOO_MANY_UPLOADS,
            "You have too many unfinished uploads. Finish or discard some of them first.",
        ));
    }
    if usage.used_bytes + own.reserved + size > usage.quota_bytes {
        return Err(quota_exceeded(
            size,
            usage.quota_bytes - usage.used_bytes - own.reserved,
        ));
    }

    // While a file is put together, its chunks and the result exist side by side. The
    // same goes for everything other uploads have announced.
    let announced = sqlx::query_scalar!(
        r#"SELECT COALESCE(SUM(size_bytes), 0)::bigint AS "announced!"
           FROM upload_sessions WHERE completed_at IS NULL AND expires_at > NOW()"#,
    )
    .fetch_one(&mut *transaction)
    .await?;
    if ((announced + size) as u64).saturating_mul(2) > state.storage.available_bytes().await? {
        tracing::warn!(
            size,
            announced,
            "refused an upload because the disk has too little free space"
        );
        return Err(AppError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            error_code::INSUFFICIENT_STORAGE,
            "The server does not have enough free disk space for this file.",
        ));
    }

    let id = Uuid::new_v4();
    let chunk_size = state.config.upload_chunk_size_bytes;
    let expires_at = sqlx::query_scalar!(
        "INSERT INTO upload_sessions
             (id, owner_id, parent_id, filename, mime_type, size_bytes, chunk_size_bytes, on_conflict,
              storage_key, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING expires_at",
        id,
        owner_id,
        request.parent_id,
        request.filename,
        mime_type(&request),
        size,
        chunk_size,
        conflict_to_text(request.on_conflict),
        Uuid::new_v4().to_string(),
        Utc::now() + state.config.upload_lifetime,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(UploadInitiateResponse {
            upload_id: id,
            chunk_size_bytes: chunk_size,
            total_chunks: chunk_count(size, chunk_size),
            expires_at,
        }),
    ))
}

fn quota_exceeded(size: i64, available: i64) -> AppError {
    AppError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        error_code::QUOTA_EXCEEDED,
        format!(
            "This file needs {}, but only {} of your storage are free.",
            human_size(size),
            human_size(available.max(0))
        ),
    )
}

fn human_size(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value.fract() == 0.0 {
        format!("{value} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// What the browser says, or a guess from the name if it does not know.
fn mime_type(request: &UploadInitiateRequest) -> String {
    let announced = request
        .mime_type
        .as_deref()
        .map(str::trim)
        .filter(|text| text.len() <= 255);
    match announced.and_then(|text| text.parse::<mime_guess::Mime>().ok()) {
        Some(mime) => mime.to_string(),
        None => mime_guess::from_path(&request.filename)
            .first_or_octet_stream()
            .to_string(),
    }
}

fn conflict_to_text(on_conflict: NameConflict) -> &'static str {
    match on_conflict {
        NameConflict::Fail => "fail",
        NameConflict::Rename => "rename",
    }
}

fn conflict_from_text(text: &str) -> NameConflict {
    match text {
        "rename" => NameConflict::Rename,
        _ => NameConflict::Fail,
    }
}

struct Upload {
    id: Uuid,
    parent_id: Option<i64>,
    filename: String,
    mime_type: String,
    size_bytes: i64,
    chunk_size_bytes: i64,
    on_conflict: String,
    storage_key: String,
    file_id: Option<i64>,
    completed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

impl Upload {
    async fn find(connection: &mut PgConnection, owner_id: i64, id: Uuid) -> AppResult<Self> {
        sqlx::query_as!(
            Self,
            "SELECT id, parent_id, filename, mime_type, size_bytes, chunk_size_bytes, on_conflict, storage_key,
                    file_id, completed_at, created_at, expires_at
             FROM upload_sessions
             WHERE id = $1 AND owner_id = $2 AND (completed_at IS NOT NULL OR expires_at > NOW())",
            id,
            owner_id,
        )
        .fetch_optional(connection)
        .await?
        .ok_or_else(upload_not_found)
    }

    /// Keeps others from changing this upload until the transaction ends.
    async fn lock(connection: &mut PgConnection, owner_id: i64, id: Uuid) -> AppResult<Self> {
        sqlx::query_as!(
            Self,
            "SELECT id, parent_id, filename, mime_type, size_bytes, chunk_size_bytes, on_conflict, storage_key,
                    file_id, completed_at, created_at, expires_at
             FROM upload_sessions
             WHERE id = $1 AND owner_id = $2 AND (completed_at IS NOT NULL OR expires_at > NOW())
             FOR UPDATE",
            id,
            owner_id,
        )
        .fetch_optional(connection)
        .await
        .map_err(|error| if is_lock_timeout(&error) { upload_busy() } else { error.into() })?
        .ok_or_else(upload_not_found)
    }

    fn total_chunks(&self) -> i64 {
        chunk_count(self.size_bytes, self.chunk_size_bytes)
    }

    fn require_unfinished(&self) -> AppResult<()> {
        match self.completed_at {
            None => Ok(()),
            Some(_) => Err(AppError::conflict(
                error_code::UPLOAD_ALREADY_COMPLETED,
                "This upload has already been completed.",
            )),
        }
    }
}

fn upload_not_found() -> AppError {
    // The same for uploads of other users, which must not be revealed.
    AppError::new(
        StatusCode::NOT_FOUND,
        error_code::UPLOAD_NOT_FOUND,
        "This upload does not exist or has expired. Start it again.",
    )
}

fn upload_busy() -> AppError {
    AppError::conflict(
        error_code::UPLOAD_BUSY,
        "This upload is still being processed. Ask again in a moment.",
    )
    .with_retry_after(5)
}

#[derive(Deserialize)]
pub struct ChunkQuery {
    chunk_number: i64,
}

pub async fn receive_chunk(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<ChunkQuery>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<Json<ChunkReceipt>> {
    let mut body = body.into_data_stream();
    let result = store_chunk(
        &state,
        current.id(),
        id,
        query.chunk_number,
        &headers,
        &mut body,
    )
    .await;
    if result.is_err() {
        // A browser that is still sending would only see a broken connection instead of
        // the reason. So the rest is read, up to the size of a regular chunk.
        discard(&mut body, state.config.upload_chunk_size_bytes as u64).await;
    }
    result.map(Json)
}

async fn store_chunk<S, E>(
    state: &AppState,
    owner_id: i64,
    id: Uuid,
    number: i64,
    headers: &HeaderMap,
    body: &mut S,
) -> AppResult<ChunkReceipt>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let upload = Upload::find(&mut *state.pool.acquire().await?, owner_id, id).await?;
    upload.require_unfinished()?;
    let (start, end) =
        chunk_range(upload.size_bytes, upload.chunk_size_bytes, number).ok_or_else(|| {
            AppError::new(
                StatusCode::BAD_REQUEST,
                error_code::CHUNK_OUT_OF_RANGE,
                format!(
                    "Chunk {number} does not exist. This upload has chunks 1 to {}.",
                    upload.total_chunks()
                ),
            )
        })?;
    let expected = end - start;
    let wrong_size = |received: String| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            error_code::CHUNK_SIZE_MISMATCH,
            format!("Chunk {number} must have exactly {expected} bytes, but {received}."),
        )
    };
    let announced = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<i64>().ok());
    if let Some(announced) = announced.filter(|announced| *announced != expected) {
        return Err(wrong_size(format!("{announced} were announced")));
    }

    // Neither a database connection nor a lock is held while the client is sending.
    let received = {
        let _permit = state.storage.chunk_permit().await?;
        state
            .storage
            .receive_chunk(id, number, expected as u64, body)
            .await
    };
    let received = received.map_err(|error| match error {
        ReceiveError::TooLong => wrong_size("more were sent".into()),
        ReceiveError::TooShort(size) => wrong_size(format!("only {size} arrived")),
        ReceiveError::Interrupted => wrong_size("the connection was interrupted".into()),
        ReceiveError::Io(error) => error.into(),
    })?;

    let mut transaction = state.pool.begin().await?;
    let upload = Upload::lock(&mut transaction, owner_id, id).await?;
    upload.require_unfinished()?;
    let existing = sqlx::query_scalar!(
        "SELECT sha256 FROM upload_chunks WHERE upload_id = $1 AND chunk_number = $2",
        id,
        number,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    match existing {
        Some(sha256) if sha256 == received.sha256 => {}
        Some(_) => {
            return Err(AppError::conflict(
                error_code::CHUNK_CONFLICT,
                format!("Different content was already received for chunk {number}. The file may have changed."),
            ))
        }
        None => {
            sqlx::query!(
                "INSERT INTO upload_chunks (upload_id, chunk_number, size_bytes, sha256) VALUES ($1, $2, $3, $4)",
                id,
                number,
                expected,
                received.sha256,
            )
            .execute(&mut *transaction)
            .await?;
            // Before the commit: the row must never exist without the bytes.
            received.publish().await?;
        }
    }
    sqlx::query!(
        "UPDATE upload_sessions SET expires_at = $2 WHERE id = $1",
        id,
        Utc::now() + state.config.upload_lifetime,
    )
    .execute(&mut *transaction)
    .await?;
    let progress = sqlx::query!(
        r#"SELECT COUNT(*) AS "chunks!", COALESCE(SUM(size_bytes), 0)::bigint AS "bytes!"
           FROM upload_chunks WHERE upload_id = $1"#,
        id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;

    Ok(ChunkReceipt {
        chunk_number: number,
        received_chunks: progress.chunks,
        received_bytes: progress.bytes,
        total_chunks: upload.total_chunks(),
    })
}

async fn discard<S, E>(body: &mut S, limit: u64)
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let mut size = 0;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout(PATIENCE, body.next()).await {
        size += frame.len() as u64;
        if size > limit {
            break;
        }
    }
}

pub async fn status(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<UploadStatusResponse>> {
    let mut connection = state.pool.acquire().await?;
    let upload = Upload::find(&mut connection, current.id(), id).await?;
    Ok(Json(describe(&mut connection, upload).await?))
}

/// Unfinished uploads, for continuing them after the app was closed.
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
) -> AppResult<Json<Vec<UploadStatusResponse>>> {
    let mut connection = state.pool.acquire().await?;
    let uploads = sqlx::query_as!(
        Upload,
        "SELECT id, parent_id, filename, mime_type, size_bytes, chunk_size_bytes, on_conflict, storage_key,
                file_id, completed_at, created_at, expires_at
         FROM upload_sessions WHERE owner_id = $1 AND completed_at IS NULL AND expires_at > NOW()
         ORDER BY created_at, id",
        current.id(),
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut described = Vec::with_capacity(uploads.len());
    for upload in uploads {
        described.push(describe(&mut connection, upload).await?);
    }
    Ok(Json(described))
}

async fn describe(
    connection: &mut PgConnection,
    upload: Upload,
) -> AppResult<UploadStatusResponse> {
    let received_chunks = sqlx::query_as!(
        ReceivedChunk,
        "SELECT chunk_number, size_bytes, sha256 FROM upload_chunks WHERE upload_id = $1 ORDER BY chunk_number",
        upload.id,
    )
    .fetch_all(connection)
    .await?;
    let completed = upload.completed_at.is_some();
    Ok(UploadStatusResponse {
        upload_id: upload.id,
        total_chunks: upload.total_chunks(),
        received_bytes: if completed {
            upload.size_bytes
        } else {
            received_chunks.iter().map(|chunk| chunk.size_bytes).sum()
        },
        received_chunks,
        filename: upload.filename,
        size_bytes: upload.size_bytes,
        parent_id: upload.parent_id,
        chunk_size_bytes: upload.chunk_size_bytes,
        status: if completed {
            UploadState::Completed
        } else {
            UploadState::Pending
        },
        file_id: upload.file_id,
        created_at: upload.created_at,
        expires_at: upload.expires_at,
    })
}

pub async fn complete(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> AppResult<Json<FileEntry>> {
    let request = if body.is_empty() {
        UploadCompleteRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|error| AppError::bad_request(error.to_string()))?
    };
    // Independent of the connection: if the client gives up waiting, the work is not lost
    // and asking again gives the result.
    let task = tokio::spawn(async move { finish(&state, current.id(), id, request).await });
    Ok(Json(
        task.await
            .context("completing an upload was interrupted")??,
    ))
}

async fn finish(
    state: &AppState,
    owner_id: i64,
    id: Uuid,
    request: UploadCompleteRequest,
) -> AppResult<FileEntry> {
    let _permit = state
        .storage
        .assembly_permit(PATIENCE)
        .await
        .ok_or_else(upload_busy)?;
    let mut transaction = state.pool.begin().await?;
    let upload = Upload::lock(&mut transaction, owner_id, id).await?;
    if upload.completed_at.is_some() {
        // Repeated because the first answer was lost.
        return match upload.file_id {
            Some(file_id) => tree::entry(&mut transaction, owner_id, file_id).await,
            None => Err(AppError::not_found(
                "The uploaded file has been deleted since.",
            )),
        };
    }
    let parent_id = request.parent_id.unwrap_or(upload.parent_id);
    let on_conflict = request
        .on_conflict
        .unwrap_or_else(|| conflict_from_text(&upload.on_conflict));

    let chunks = received_chunks(&mut transaction, &upload).await?;
    // Checked again below. This spares the work if the answer is already known.
    tree::require_folder(&mut transaction, owner_id, parent_id).await?;
    tree::resolve_name(
        &mut transaction,
        owner_id,
        parent_id,
        &upload.filename,
        on_conflict,
    )
    .await?;
    if upload.size_bytes as u64 > state.storage.available_bytes().await? {
        return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
    }

    let assembled = match state
        .storage
        .assemble(id, chunks, owner_id, &upload.storage_key)
        .await
    {
        Ok(assembled) => assembled,
        Err(AssembleError::Io(error)) => return Err(error.into()),
        Err(AssembleError::Damaged(numbers)) => {
            tracing::error!(%id, ?numbers, "chunks on the disk are not what was received");
            sqlx::query!(
                "DELETE FROM upload_chunks WHERE upload_id = $1 AND chunk_number = ANY($2)",
                id,
                &numbers,
            )
            .execute(&mut *transaction)
            .await?;
            transaction.commit().await?;
            return Err(AppError::conflict(
                error_code::CHUNK_DAMAGED,
                "Some parts were damaged on the server and have to be sent again.",
            )
            .with_details(serde_json::json!({ "chunks": numbers })));
        }
    };

    // From here on other changes of this user wait, so this part is short.
    let usage = tree::lock(&mut transaction, owner_id).await?;
    if usage.used_bytes + upload.size_bytes > usage.quota_bytes {
        // Reserved at the start, so only a lowered quota leads here.
        return Err(quota_exceeded(
            upload.size_bytes,
            usage.quota_bytes - usage.used_bytes,
        ));
    }
    tree::require_folder(&mut transaction, owner_id, parent_id).await?;
    let name = tree::resolve_name(
        &mut transaction,
        owner_id,
        parent_id,
        &upload.filename,
        on_conflict,
    )
    .await?;
    let file_id = tree::insert_file(
        &mut transaction,
        owner_id,
        NewFile {
            parent_id,
            name: &name,
            storage_key: &upload.storage_key,
            mime_type: &upload.mime_type,
            size_bytes: upload.size_bytes,
            checksum: &assembled.sha256,
        },
    )
    .await?;
    sqlx::query!(
        "UPDATE upload_sessions SET completed_at = NOW(), file_id = $2 WHERE id = $1",
        id,
        file_id
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!("DELETE FROM upload_chunks WHERE upload_id = $1", id)
        .execute(&mut *transaction)
        .await?;
    let entry = tree::entry(&mut transaction, owner_id, file_id).await?;

    // First the content, then the row that refers to it. If the commit fails, the upload
    // is still unfinished, and completing it again replaces the content.
    assembled.publish().await?;
    transaction.commit().await?;

    if let Err(error) = state.storage.remove_upload(id).await {
        // The janitor will find them.
        tracing::warn!(%error, %id, "cannot remove the chunks of a finished upload yet");
    }
    tracing::info!(
        owner = owner_id,
        file = file_id,
        size = upload.size_bytes,
        "stored an upload"
    );
    Ok(entry)
}

async fn received_chunks(
    connection: &mut PgConnection,
    upload: &Upload,
) -> AppResult<Vec<StoredChunk>> {
    let received = sqlx::query!(
        "SELECT chunk_number, size_bytes, sha256 FROM upload_chunks WHERE upload_id = $1 ORDER BY chunk_number",
        upload.id,
    )
    .fetch_all(connection)
    .await?;
    let missing: Vec<i64> = (1..=upload.total_chunks())
        .filter(|number| {
            received
                .binary_search_by_key(number, |chunk| chunk.chunk_number)
                .is_err()
        })
        .collect();
    if !missing.is_empty() {
        let shown = &missing[..missing.len().min(100)];
        return Err(AppError::conflict(
            error_code::UPLOAD_INCOMPLETE,
            format!(
                "{} of {} parts have not been received yet.",
                missing.len(),
                upload.total_chunks()
            ),
        )
        .with_details(serde_json::json!({ "missing_chunks": shown })));
    }
    Ok(received
        .into_iter()
        .map(|chunk| StoredChunk {
            number: chunk.chunk_number,
            size: chunk.size_bytes as u64,
            sha256: chunk.sha256,
        })
        .collect())
}

pub async fn cancel(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let mut transaction = state.pool.begin().await?;
    Upload::lock(&mut transaction, current.id(), id)
        .await?
        .require_unfinished()?;
    janitor::abandon_upload(&mut transaction, id).await?;
    transaction.commit().await?;
    // Cancelled either way. What cannot be removed now is removed later.
    if let Err(error) = state.storage.remove_upload(id).await {
        tracing::warn!(%error, %id, "cannot remove the chunks of a cancelled upload yet");
    }
    if let Err(error) = janitor::remove_queued_objects(&state).await {
        tracing::warn!(%error, "cannot remove queued content yet");
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(1023), "1023 bytes");
        assert_eq!(human_size(1024 * 1024 * 10), "10 MB");
        assert_eq!(human_size(1536), "1.5 KB");
    }

    #[test]
    fn types() {
        let guess = |filename: &str, mime: Option<&str>| {
            mime_type(&UploadInitiateRequest {
                filename: filename.into(),
                size_bytes: 1,
                mime_type: mime.map(Into::into),
                parent_id: None,
                on_conflict: NameConflict::Fail,
            })
        };
        assert_eq!(
            guess("a.pdf", Some("application/x-custom")),
            "application/x-custom"
        );
        assert_eq!(guess("a.pdf", Some("")), "application/pdf");
        assert_eq!(guess("a.pdf", None), "application/pdf");
        assert_eq!(
            guess("a.unknown-type", Some("not a type\r\nX: y")),
            "application/octet-stream"
        );
    }
}
