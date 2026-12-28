//! Deleted items: looking at them, bringing them back, removing them for good.

use axum::{extract::State, http::StatusCode, Json};
use shared::{FileEntry, PaginatedResponse, TrashEntry};

use super::files::PageQuery;
use crate::{
    errors::AppResult,
    extract::{Path, Query},
    middleware::auth::CurrentUser,
    services::{file_tree as tree, janitor},
    state::AppState,
};

pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Query(query): Query<PageQuery>,
) -> AppResult<Json<PaginatedResponse<TrashEntry>>> {
    let page = query.checked()?;
    let (items, total) =
        tree::trash(&mut *state.pool.acquire().await?, current.id(), &page).await?;
    let retention = state
        .config
        .trash_retention_days
        .map(chrono::Duration::days);
    let items = items
        .into_iter()
        .map(|item| TrashEntry {
            deleted_at: item.deleted_at,
            purge_at: retention.map(|retention| item.deleted_at + retention),
            total_size_bytes: item.total_size_bytes,
            contained_items: item.contained_items,
            entry: FileEntry {
                id: item.id,
                parent_id: item.parent_id,
                name: item.name,
                mime_type: item.mime_type,
                size_bytes: item.size_bytes,
                checksum: item.checksum,
                is_folder: item.is_folder,
                active_share_count: 0,
                created_at: item.created_at,
                updated_at: item.updated_at,
            },
        })
        .collect();
    Ok(Json(PaginatedResponse::new(
        items,
        total,
        page.number,
        page.size,
    )))
}

/// Answers with the item as it is now, because its name and folder may have changed.
pub async fn restore(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<FileEntry>> {
    let mut transaction = state.pool.begin().await?;
    tree::lock(&mut transaction, current.id()).await?;
    tree::restore(&mut transaction, current.id(), id).await?;
    let entry = tree::entry(&mut transaction, current.id(), id).await?;
    transaction.commit().await?;
    Ok(Json(entry))
}

pub async fn delete_permanently(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    purge(&state, current.id(), Some(id)).await
}

pub async fn empty(State(state): State<AppState>, current: CurrentUser) -> AppResult<StatusCode> {
    purge(&state, current.id(), None).await
}

async fn purge(state: &AppState, owner_id: i64, only: Option<i64>) -> AppResult<StatusCode> {
    let mut transaction = state.pool.begin().await?;
    tree::lock(&mut transaction, owner_id).await?;
    let roots = tree::trash_roots(&mut transaction, owner_id, only).await?;
    tree::purge(&mut transaction, owner_id, &roots).await?;
    transaction.commit().await?;
    // The items are gone whether or not this works. What is left over is removed later.
    if let Err(error) = janitor::remove_queued_objects(state).await {
        tracing::error!(%error, "cannot remove the content of deleted files yet");
    }
    Ok(StatusCode::NO_CONTENT)
}
