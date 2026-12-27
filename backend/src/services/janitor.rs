//! Regular housekeeping: uploads nobody continues, trash past its retention, content
//! waiting to be removed from the disk, and rows that are no longer needed.
//!
//! Every step can be interrupted at any point and is simply done next time.

use std::{collections::HashSet, time::Duration};

use uuid::Uuid;

use crate::{errors::AppResult, services::file_tree, state::AppState};

const INTERVAL: Duration = Duration::from_secs(10 * 60);

pub async fn run_forever(state: AppState) {
    let mut interval = tokio::time::interval(INTERVAL);
    loop {
        interval.tick().await;
        run_once(&state).await;
    }
}

pub async fn run_once(state: &AppState) {
    // One failing step must not keep the others from running.
    for (step, result) in [
        ("expired uploads", expire_uploads(state).await),
        (
            "stray upload directories",
            remove_stray_uploads(state).await,
        ),
        ("old trash", purge_old_trash(state).await),
        ("queued objects", remove_queued_objects(state).await),
        ("old rows", delete_old_rows(state).await),
    ] {
        if let Err(error) = result {
            tracing::error!(%error, step, "housekeeping failed");
        }
    }
}

/// Gives up unfinished uploads whose time has run out, which also frees their quota.
async fn expire_uploads(state: &AppState) -> AppResult<()> {
    loop {
        let mut transaction = state.pool.begin().await?;
        // An upload that is being completed at this moment is locked and left alone.
        let expired = sqlx::query_scalar!(
            "SELECT id FROM upload_sessions WHERE completed_at IS NULL AND expires_at <= NOW()
             LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(upload_id) = expired else {
            return Ok(());
        };
        abandon_upload(&mut transaction, upload_id).await?;
        transaction.commit().await?;
        state.storage.remove_upload(upload_id).await?;
        tracing::info!(%upload_id, "removed an expired upload");
    }
}

/// Forgets an unfinished upload that the caller has locked. The caller removes its chunks
/// after committing.
pub async fn abandon_upload(connection: &mut sqlx::PgConnection, upload_id: Uuid) -> AppResult<()> {
    // If completing it was interrupted at the last moment, the object is already in place.
    sqlx::query!(
        "WITH abandoned AS (
             DELETE FROM upload_sessions WHERE id = $1 AND completed_at IS NULL RETURNING storage_key, owner_id
         )
         INSERT INTO object_deletions (storage_key, owner_id) SELECT storage_key, owner_id FROM abandoned",
        upload_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Chunks of uploads that were finished or cancelled, but not removed in time.
async fn remove_stray_uploads(state: &AppState) -> AppResult<()> {
    // In this order: an upload that starts in between is not on the list.
    let on_disk = state.storage.uploads_on_disk().await?;
    let pending: HashSet<Uuid> = sqlx::query_scalar!(
        "SELECT id FROM upload_sessions WHERE completed_at IS NULL AND id = ANY($1)",
        &on_disk
    )
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();
    for upload_id in on_disk.into_iter().filter(|id| !pending.contains(id)) {
        state.storage.remove_upload(upload_id).await?;
    }
    Ok(())
}

async fn purge_old_trash(state: &AppState) -> AppResult<()> {
    let Some(days) = state.config.trash_retention_days else {
        return Ok(());
    };
    let owners = sqlx::query_scalar!(
        "SELECT DISTINCT owner_id FROM files WHERE deleted_at < NOW() - make_interval(days => $1::int)",
        days as i32,
    )
    .fetch_all(&state.pool)
    .await?;
    for owner_id in owners {
        let mut transaction = state.pool.begin().await?;
        file_tree::lock(&mut transaction, owner_id).await?;
        // Only decided under the lock: the user may be restoring something right now.
        let due = sqlx::query_scalar!(
            "SELECT id FROM files
             WHERE owner_id = $1 AND trash_root_id = id AND deleted_at < NOW() - make_interval(days => $2::int)",
            owner_id,
            days as i32,
        )
        .fetch_all(&mut *transaction)
        .await?;
        file_tree::purge(&mut transaction, owner_id, &due).await?;
        transaction.commit().await?;
        tracing::info!(owner_id, items = due.len(), "emptied old trash");
    }
    Ok(())
}

/// Deletes content from the disk that no file refers to any more.
pub async fn remove_queued_objects(state: &AppState) -> AppResult<()> {
    let queued = sqlx::query!(
        "SELECT storage_key, owner_id FROM object_deletions queued
         WHERE NOT EXISTS (SELECT FROM files WHERE files.storage_key = queued.storage_key)",
    )
    .fetch_all(&state.pool)
    .await?;
    for object in queued {
        if let Err(error) = state
            .storage
            .delete_object(object.owner_id, &object.storage_key)
            .await
        {
            // Stays queued.
            tracing::error!(%error, owner = object.owner_id, "cannot remove the content of a deleted file");
            continue;
        }
        sqlx::query!(
            "DELETE FROM object_deletions WHERE storage_key = $1",
            object.storage_key
        )
        .execute(&state.pool)
        .await?;
    }
    Ok(())
}

async fn delete_old_rows(state: &AppState) -> AppResult<()> {
    let mut transaction = state.pool.begin().await?;
    // Finished uploads stay for a while, so that a client that missed the answer can ask again.
    sqlx::query!("DELETE FROM upload_sessions WHERE completed_at < NOW() - INTERVAL '1 day'")
        .execute(&mut *transaction)
        .await?;
    sqlx::query!(
        "DELETE FROM sessions WHERE LEAST(expires_at, revoked_at) < NOW() - INTERVAL '30 days'"
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!("DELETE FROM password_reset_tokens WHERE expires_at < NOW() - INTERVAL '1 day'")
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}
