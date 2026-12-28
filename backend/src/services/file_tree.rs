//! Files and folders in the database.
//!
//! Everything that changes a user's tree or usage first calls [`lock`]. That makes the
//! changes of one user happen one after the other, so checks for free names, folder
//! cycles and quota still hold when the change is made. Users never wait for each other.

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use shared::{
    error_code, validation::numbered_name, Breadcrumb, FileEntry, NameConflict, StorageQuota,
};
use sqlx::PgConnection;

use crate::errors::{unique_violation, AppError, AppResult};

pub const FOLDER_MIME_TYPE: &str = "application/vnd.ar3mis.folder";

#[derive(Debug, Clone, Copy)]
pub struct Usage {
    pub quota_bytes: i64,
    /// Everything stored, including the trash.
    pub used_bytes: i64,
}

/// Waits until no other change of this user is running. Ends with the transaction.
pub async fn lock(connection: &mut PgConnection, user_id: i64) -> AppResult<Usage> {
    let usage = sqlx::query_as!(
        Usage,
        "SELECT quota_bytes, used_bytes FROM user_storage WHERE user_id = $1 FOR UPDATE",
        user_id,
    )
    .fetch_one(connection)
    .await?;
    Ok(usage)
}

pub async fn quota(connection: &mut PgConnection, user_id: i64) -> AppResult<StorageQuota> {
    let row = sqlx::query!(
        r#"SELECT quota_bytes, used_bytes,
                  (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM files
                   WHERE owner_id = $1 AND deleted_at IS NOT NULL) AS "trashed_bytes!",
                  (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM upload_sessions
                   WHERE owner_id = $1 AND completed_at IS NULL AND expires_at > NOW()) AS "reserved_bytes!"
           FROM user_storage WHERE user_id = $1"#,
        user_id,
    )
    .fetch_one(connection)
    .await?;
    Ok(StorageQuota {
        used_bytes: row.used_bytes,
        trashed_bytes: row.trashed_bytes,
        reserved_bytes: row.reserved_bytes,
        quota_bytes: row.quota_bytes,
        available_bytes: (row.quota_bytes - row.used_bytes - row.reserved_bytes).max(0),
    })
}

/// An item that is not in the trash.
pub async fn entry(connection: &mut PgConnection, owner_id: i64, id: i64) -> AppResult<FileEntry> {
    let entry = sqlx::query_as!(
        FileEntry,
        r#"SELECT id, parent_id, name, mime_type, size_bytes, checksum, is_folder,
                  (SELECT COUNT(*) FROM shares
                   WHERE shares.file_id = files.id AND revoked_at IS NULL
                     AND (expires_at IS NULL OR expires_at > NOW())) AS "active_share_count!",
                  created_at, updated_at
           FROM files WHERE id = $1 AND owner_id = $2 AND deleted_at IS NULL"#,
        id,
        owner_id,
    )
    .fetch_optional(connection)
    .await?;
    entry.ok_or_else(|| AppError::not_found("This item does not exist or was deleted."))
}

pub struct Page {
    pub number: i64,
    pub size: i64,
}

/// One page of a folder, folders first, and the number of all items in it.
pub async fn children(
    connection: &mut PgConnection,
    owner_id: i64,
    parent_id: Option<i64>,
    folders_only: bool,
    page: &Page,
) -> AppResult<(Vec<FileEntry>, i64)> {
    let entries = sqlx::query_as!(
        FileEntry,
        r#"SELECT id, parent_id, name, mime_type, size_bytes, checksum, is_folder,
                  (SELECT COUNT(*) FROM shares
                   WHERE shares.file_id = files.id AND revoked_at IS NULL
                     AND (expires_at IS NULL OR expires_at > NOW())) AS "active_share_count!",
                  created_at, updated_at
           FROM files
           WHERE owner_id = $1 AND COALESCE(parent_id, 0) = COALESCE($2::bigint, 0) AND deleted_at IS NULL
             AND (is_folder OR NOT $3)
           ORDER BY is_folder DESC, lower(name), name, id
           LIMIT $4 OFFSET $5"#,
        owner_id,
        parent_id,
        folders_only,
        page.size,
        (page.number - 1) * page.size,
    )
    .fetch_all(&mut *connection)
    .await?;
    let total = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM files
           WHERE owner_id = $1 AND COALESCE(parent_id, 0) = COALESCE($2::bigint, 0) AND deleted_at IS NULL
             AND (is_folder OR NOT $3)"#,
        owner_id,
        parent_id,
        folders_only,
    )
    .fetch_one(connection)
    .await?;
    Ok((entries, total))
}

/// The way from the top level to a folder, including it. Fails if the folder is not
/// there or not a folder.
pub async fn breadcrumbs(
    connection: &mut PgConnection,
    owner_id: i64,
    folder_id: i64,
) -> AppResult<Vec<Breadcrumb>> {
    let breadcrumbs = sqlx::query_as!(
        Breadcrumb,
        r#"WITH RECURSIVE ancestors AS (
               SELECT id, parent_id, name, 1 AS distance FROM files
               WHERE id = $1 AND owner_id = $2 AND is_folder AND deleted_at IS NULL
               UNION ALL
               SELECT files.id, files.parent_id, files.name, distance + 1
               FROM files JOIN ancestors ON files.id = ancestors.parent_id
           )
           SELECT id AS "id!", name AS "name!" FROM ancestors ORDER BY distance DESC"#,
        folder_id,
        owner_id,
    )
    .fetch_all(connection)
    .await?;
    if breadcrumbs.is_empty() {
        return Err(AppError::not_found(
            "This folder does not exist or was deleted.",
        ));
    }
    Ok(breadcrumbs)
}

/// Makes sure that something can be put into `parent_id`. The top level always works.
pub async fn require_folder(
    connection: &mut PgConnection,
    owner_id: i64,
    parent_id: Option<i64>,
) -> AppResult<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT FROM files WHERE id = $1 AND owner_id = $2 AND is_folder AND deleted_at IS NULL
           ) AS "exists!""#,
        parent_id,
        owner_id,
    )
    .fetch_one(connection)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(AppError::new(
            StatusCode::NOT_FOUND,
            error_code::PARENT_NOT_FOUND,
            "The destination folder does not exist or was deleted.",
        ))
    }
}

/// The name a new item gets in a folder: the wanted one if it is free. If not, that is
/// an error or the next free number, depending on `on_conflict`.
pub async fn resolve_name(
    connection: &mut PgConnection,
    owner_id: i64,
    parent_id: Option<i64>,
    wanted: &str,
    on_conflict: NameConflict,
) -> AppResult<String> {
    let mut candidates = vec![wanted.to_string()];
    let mut next_number = 1;
    loop {
        let taken = sqlx::query_scalar!(
            "SELECT name FROM files
             WHERE owner_id = $1 AND COALESCE(parent_id, 0) = COALESCE($2::bigint, 0) AND deleted_at IS NULL
               AND name = ANY($3)",
            owner_id,
            parent_id,
            &candidates,
        )
        .fetch_all(&mut *connection)
        .await?;
        if let Some(free) = candidates
            .into_iter()
            .find(|candidate| !taken.contains(candidate))
        {
            return Ok(free);
        }
        if on_conflict == NameConflict::Fail {
            return Err(name_conflict(wanted));
        }
        candidates = (next_number..next_number + 100)
            .map(|number| numbered_name(wanted, number))
            .collect();
        next_number += 100;
    }
}

pub fn name_conflict(name: &str) -> AppError {
    AppError::field(
        StatusCode::CONFLICT,
        error_code::NAME_CONFLICT,
        "name",
        format!("There already is an item named \"{name}\" in this folder."),
    )
}

/// The database enforces unique names as well. This cannot happen under [`lock`], but if
/// it ever does, it is reported as what it is.
fn name_taken(error: sqlx::Error, name: &str) -> AppError {
    match unique_violation(&error) {
        Some("files_active_name_key") => name_conflict(name),
        _ => error.into(),
    }
}

pub async fn insert_folder(
    connection: &mut PgConnection,
    owner_id: i64,
    parent_id: Option<i64>,
    name: &str,
) -> AppResult<i64> {
    sqlx::query_scalar!(
        "INSERT INTO files (owner_id, parent_id, name, mime_type, is_folder) VALUES ($1, $2, $3, $4, true)
         RETURNING id",
        owner_id,
        parent_id,
        name,
        FOLDER_MIME_TYPE,
    )
    .fetch_one(connection)
    .await
    .map_err(|error| name_taken(error, name))
}

pub struct NewFile<'a> {
    pub parent_id: Option<i64>,
    pub name: &'a str,
    pub storage_key: &'a str,
    pub mime_type: &'a str,
    pub size_bytes: i64,
    pub checksum: &'a str,
}

/// Adds a file and counts its size towards the usage.
pub async fn insert_file(
    connection: &mut PgConnection,
    owner_id: i64,
    file: NewFile<'_>,
) -> AppResult<i64> {
    let id = sqlx::query_scalar!(
        "INSERT INTO files (owner_id, parent_id, name, storage_key, mime_type, size_bytes, checksum)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        owner_id,
        file.parent_id,
        file.name,
        file.storage_key,
        file.mime_type,
        file.size_bytes,
        file.checksum,
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| name_taken(error, file.name))?;
    sqlx::query!(
        "UPDATE user_storage SET used_bytes = used_bytes + $2, updated_at = NOW() WHERE user_id = $1",
        owner_id,
        file.size_bytes,
    )
    .execute(connection)
    .await?;
    Ok(id)
}

/// Renames and moves in one step. The caller has checked name and destination.
pub async fn relocate(
    connection: &mut PgConnection,
    owner_id: i64,
    id: i64,
    parent_id: Option<i64>,
    name: &str,
) -> AppResult<()> {
    sqlx::query!(
        "UPDATE files SET parent_id = $3, name = $4, updated_at = NOW()
         WHERE id = $1 AND owner_id = $2 AND deleted_at IS NULL",
        id,
        owner_id,
        parent_id,
        name,
    )
    .execute(connection)
    .await
    .map_err(|error| name_taken(error, name))?;
    Ok(())
}

/// Whether `folder_id` is `ancestor_id` or somewhere inside it.
pub async fn is_inside(
    connection: &mut PgConnection,
    owner_id: i64,
    folder_id: i64,
    ancestor_id: i64,
) -> AppResult<bool> {
    let ancestors = breadcrumbs(connection, owner_id, folder_id).await?;
    Ok(ancestors.iter().any(|ancestor| ancestor.id == ancestor_id))
}

// Trash -------------------------------------------------------------------------------

/// Moves an item and everything inside it to the trash and ends all shares of it.
/// The content stays on the disk and keeps counting towards the quota.
pub async fn move_to_trash(connection: &mut PgConnection, owner_id: i64, id: i64) -> AppResult<()> {
    let trashed = sqlx::query_scalar!(
        "WITH RECURSIVE tree AS (
             SELECT id FROM files WHERE id = $1 AND owner_id = $2 AND deleted_at IS NULL
             UNION ALL
             SELECT files.id FROM files JOIN tree ON files.parent_id = tree.id WHERE files.deleted_at IS NULL
         )
         UPDATE files SET deleted_at = NOW(), trash_root_id = $1 FROM tree WHERE files.id = tree.id
         RETURNING files.id",
        id,
        owner_id,
    )
    .fetch_all(&mut *connection)
    .await?;
    if trashed.is_empty() {
        return Err(AppError::not_found(
            "This item does not exist or was already deleted.",
        ));
    }
    sqlx::query!(
        "UPDATE shares SET revoked_at = NOW() WHERE file_id = ANY($1) AND revoked_at IS NULL",
        &trashed,
    )
    .execute(connection)
    .await?;
    Ok(())
}

pub struct TrashedItem {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub checksum: Option<String>,
    pub is_folder: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: DateTime<Utc>,
    pub total_size_bytes: i64,
    pub contained_items: i64,
}

/// What the user deleted, latest first. Content of deleted folders is only summed up.
pub async fn trash(
    connection: &mut PgConnection,
    owner_id: i64,
    page: &Page,
) -> AppResult<(Vec<TrashedItem>, i64)> {
    let items = sqlx::query_as!(
        TrashedItem,
        r#"SELECT id, parent_id, name, mime_type, size_bytes, checksum, is_folder, created_at, updated_at,
                  deleted_at AS "deleted_at!", content.total_size_bytes AS "total_size_bytes!",
                  content.items - 1 AS "contained_items!"
           FROM files
           CROSS JOIN LATERAL (
               SELECT SUM(inner_files.size_bytes)::bigint AS total_size_bytes, COUNT(*) AS items
               FROM files inner_files
               WHERE inner_files.owner_id = $1 AND inner_files.deleted_at IS NOT NULL
                 AND inner_files.trash_root_id = files.id
           ) content
           WHERE owner_id = $1 AND deleted_at IS NOT NULL AND trash_root_id = id
           ORDER BY deleted_at DESC, id DESC
           LIMIT $2 OFFSET $3"#,
        owner_id,
        page.size,
        (page.number - 1) * page.size,
    )
    .fetch_all(&mut *connection)
    .await?;
    let total = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM files
           WHERE owner_id = $1 AND deleted_at IS NOT NULL AND trash_root_id = id"#,
        owner_id,
    )
    .fetch_one(connection)
    .await?;
    Ok((items, total))
}

/// Brings a deleted item back with everything that was deleted along with it. It returns
/// to its folder, or to the top level if that is gone, and gets a number if its name has
/// been taken in the meantime. Ended shares stay ended.
pub async fn restore(connection: &mut PgConnection, owner_id: i64, id: i64) -> AppResult<()> {
    let item = sqlx::query!(
        r#"SELECT name, (
               SELECT parent.id FROM files parent
               WHERE parent.id = files.parent_id AND parent.deleted_at IS NULL
           ) AS "parent_id?"
           FROM files
           WHERE id = $1 AND owner_id = $2 AND deleted_at IS NOT NULL AND trash_root_id = id"#,
        id,
        owner_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or_else(not_in_trash)?;
    let name = resolve_name(
        connection,
        owner_id,
        item.parent_id,
        &item.name,
        NameConflict::Rename,
    )
    .await?;
    // Renaming and moving first keeps the name unique at every moment.
    sqlx::query!(
        "UPDATE files SET name = $2, parent_id = $3 WHERE id = $1",
        id,
        name,
        item.parent_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE files SET deleted_at = NULL, trash_root_id = NULL, updated_at = NOW()
         WHERE owner_id = $1 AND deleted_at IS NOT NULL AND trash_root_id = $2",
        owner_id,
        id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Removes deleted items for good. Their content is queued for removal from the disk,
/// see [`crate::services::janitor::remove_queued_objects`].
pub async fn purge(connection: &mut PgConnection, owner_id: i64, roots: &[i64]) -> AppResult<()> {
    let removed = sqlx::query!(
        "SELECT id, storage_key, size_bytes FROM files
         WHERE owner_id = $1 AND deleted_at IS NOT NULL AND trash_root_id = ANY($2)",
        owner_id,
        roots,
    )
    .fetch_all(&mut *connection)
    .await?;
    let ids: Vec<i64> = removed.iter().map(|file| file.id).collect();
    let keys: Vec<String> = removed
        .iter()
        .filter_map(|file| file.storage_key.clone())
        .collect();
    let size: i64 = removed.iter().map(|file| file.size_bytes).sum();

    // Something deleted on its own before its folder was is still in the trash. It would
    // be restored to the top level.
    sqlx::query!(
        "UPDATE files SET parent_id = NULL WHERE parent_id = ANY($1) AND id <> ALL($1)",
        &ids
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO object_deletions (storage_key, owner_id) SELECT key, $2 FROM UNNEST($1::text[]) AS key",
        &keys,
        owner_id,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!("DELETE FROM files WHERE id = ANY($1)", &ids)
        .execute(&mut *connection)
        .await?;
    sqlx::query!(
        "UPDATE user_storage SET used_bytes = used_bytes - $2, updated_at = NOW() WHERE user_id = $1",
        owner_id,
        size,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Items the user deleted: one of them, or all.
pub async fn trash_roots(
    connection: &mut PgConnection,
    owner_id: i64,
    only: Option<i64>,
) -> AppResult<Vec<i64>> {
    let roots = sqlx::query_scalar!(
        "SELECT id FROM files
         WHERE owner_id = $1 AND deleted_at IS NOT NULL AND trash_root_id = id AND ($2::bigint IS NULL OR id = $2)",
        owner_id,
        only,
    )
    .fetch_all(connection)
    .await?;
    if roots.is_empty() && only.is_some() {
        return Err(not_in_trash());
    }
    Ok(roots)
}

fn not_in_trash() -> AppError {
    AppError::not_found("This item is not in the trash.")
}
