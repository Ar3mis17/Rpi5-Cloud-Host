//! URL paths of the API, relative to its base (`/api/v1` by default).
//!
//! The browser app builds its requests with these functions and the backend's
//! integration tests call the running server through the same functions, so the
//! two cannot drift apart unnoticed.

use uuid::Uuid;

/// Where the backend mounts the API and where the browser looks for it unless
/// `AR3MIS_API_BASE` was set when the app was built.
pub const API_BASE: &str = "/api/v1";

/// Header that carries the CSRF token on every state-changing request.
pub const CSRF_HEADER: &str = "x-csrf-token";

pub const HEALTH: &str = "/health";

pub const AUTH_SESSION: &str = "/auth/session";
pub const AUTH_REGISTER: &str = "/auth/register";
pub const AUTH_LOGIN: &str = "/auth/login";
pub const AUTH_REFRESH: &str = "/auth/refresh";
pub const AUTH_LOGOUT: &str = "/auth/logout";
pub const AUTH_ME: &str = "/auth/me";
pub const AUTH_CHANGE_PASSWORD: &str = "/auth/change-password";
pub const AUTH_FORGOT_PASSWORD: &str = "/auth/forgot-password";
pub const AUTH_RESET_PASSWORD: &str = "/auth/reset-password";
pub const AUTH_SESSIONS: &str = "/auth/sessions";

pub fn auth_session(session_id: i64) -> String {
    format!("{AUTH_SESSIONS}/{session_id}")
}

pub const FILES: &str = "/files";
pub const FILES_FOLDER: &str = "/files/folder";
pub const FILES_QUOTA: &str = "/files/quota";
pub const FILES_TRASH: &str = "/files/trash";

pub fn list_files(parent_id: Option<i64>, page: i64, page_size: i64, folders_only: bool) -> String {
    let mut path = format!("{FILES}?page={page}&page_size={page_size}");
    if let Some(parent_id) = parent_id {
        path.push_str(&format!("&parent_id={parent_id}"));
    }
    if folders_only {
        path.push_str("&folders_only=true");
    }
    path
}

pub fn list_trash(page: i64, page_size: i64) -> String {
    format!("{FILES_TRASH}?page={page}&page_size={page_size}")
}

pub fn file(file_id: i64) -> String {
    format!("{FILES}/{file_id}")
}

pub fn file_download(file_id: i64) -> String {
    format!("{FILES}/{file_id}/download")
}

pub fn file_restore(file_id: i64) -> String {
    format!("{FILES}/{file_id}/restore")
}

pub fn file_permanent(file_id: i64) -> String {
    format!("{FILES}/{file_id}/permanent")
}

pub const UPLOADS: &str = "/uploads";
pub const UPLOADS_INITIATE: &str = "/uploads/initiate";

pub fn upload(upload_id: Uuid) -> String {
    format!("{UPLOADS}/{upload_id}")
}

/// `chunk_number` counts from 1 to `total_chunks`.
pub fn upload_chunk(upload_id: Uuid, chunk_number: i64) -> String {
    format!("{UPLOADS}/{upload_id}/chunk?chunk_number={chunk_number}")
}

pub fn upload_status(upload_id: Uuid) -> String {
    format!("{UPLOADS}/{upload_id}/status")
}

pub fn upload_complete(upload_id: Uuid) -> String {
    format!("{UPLOADS}/{upload_id}/complete")
}

pub const SHARES: &str = "/shares";
pub const SHARES_RECEIVED: &str = "/shares/received";

pub fn list_shares(file_id: Option<i64>) -> String {
    match file_id {
        Some(file_id) => format!("{SHARES}?file_id={file_id}"),
        None => SHARES.to_string(),
    }
}

pub fn share(share_id: i64) -> String {
    format!("{SHARES}/{share_id}")
}

pub fn share_access(token: &str) -> String {
    format!("{SHARES}/access/{token}")
}

pub fn share_download(token: &str) -> String {
    format!("{SHARES}/access/{token}/download")
}
