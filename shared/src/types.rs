//! Request and response bodies of the API.
//!
//! Nothing in here may expose storage keys, filesystem paths, password hashes or
//! session tokens: these types are what leaves the server.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use crate::validation::{
    check_email, check_existing_password, check_item_name, check_new_password, check_username,
    Validate, ValidationErrors,
};

/// Tells "field absent" (`None`) apart from "field is null" (`Some(None)`), which
/// a move needs: absent keeps the folder and null moves to the top level.
fn present_or_null<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

// ---------------------------------------------------------------------------
// General
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorResponse {
    /// One of the constants in [`crate::error_code`].
    pub error: String,
    /// A sentence that can be shown to the user.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageResponse {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaginatedResponse<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
}

impl<T> PaginatedResponse<T> {
    pub fn new(items: Vec<T>, total: i64, page: i64, page_size: i64) -> Self {
        Self {
            items,
            total,
            page,
            page_size,
            total_pages: (total + page_size - 1) / page_size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    /// `healthy` or `unhealthy`. Unhealthy is always sent with HTTP 503.
    pub status: String,
    pub service: String,
    pub version: String,
    /// `connected` or `disconnected`.
    pub database: String,
    /// `writable` or `unavailable`.
    pub storage: String,
    pub timestamp: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Accounts and sessions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    #[default]
    User,
    Admin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserResponse {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub role: UserRole,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

/// What this server allows, so the app only offers what will work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerFeatures {
    pub registration_enabled: bool,
    pub password_reset_enabled: bool,
    pub upload_max_size_bytes: i64,
    /// Days until deleted items are removed for good. `None` keeps them until the
    /// user empties the trash.
    pub trash_retention_days: Option<i64>,
}

/// Answer to "who am I?". Always sent with HTTP 200, also when signed out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// The signed-in user, if the access cookie is valid.
    pub user: Option<UserResponse>,
    /// Must be sent back in the `X-CSRF-Token` header of every state-changing
    /// request. Present whenever a session could be identified.
    pub csrf_token: Option<String>,
    /// The access cookie is missing or expired but the refresh cookie is good.
    pub refreshable: bool,
    pub features: ServerFeatures,
}

/// Sent after registering, signing in and refreshing. The tokens themselves only
/// travel in HttpOnly cookies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthResponse {
    pub user: UserResponse,
    pub csrf_token: String,
    /// Seconds until the access cookie needs a refresh.
    pub expires_in: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
}

impl Validate for RegisterRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check("username", check_username(&self.username));
        errors.check("email", check_email(&self.email));
        errors.check("password", check_new_password(&self.password));
        errors.into_result()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    /// Keeps the session after the browser is closed.
    #[serde(default)]
    pub remember_me: bool,
}

impl Validate for LoginRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check("email", check_email(&self.email));
        errors.check("password", check_existing_password(&self.password));
        errors.into_result()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct UpdateProfileRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Required to change the email, because it is what the account signs in and
    /// recovers its password with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_password: Option<String>,
}

impl Validate for UpdateProfileRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        if let Some(username) = &self.username {
            errors.check("username", check_username(username));
        }
        if let Some(email) = &self.email {
            errors.check("email", check_email(email));
        }
        if let Some(password) = &self.current_password {
            errors.check("current_password", check_existing_password(password));
        }
        errors.into_result()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

impl Validate for ChangePasswordRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check(
            "current_password",
            check_existing_password(&self.current_password),
        );
        errors.check("new_password", check_new_password(&self.new_password));
        if self.current_password == self.new_password {
            errors.check(
                "new_password",
                Err("The new password must be different from the current one.".into()),
            );
        }
        errors.into_result()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

impl Validate for ForgotPasswordRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check("email", check_email(&self.email));
        errors.into_result()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

impl Validate for ResetPasswordRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        if self.token.is_empty() || self.token.len() > 200 {
            errors.check("token", Err("The reset link is incomplete.".into()));
        }
        errors.check("new_password", check_new_password(&self.new_password));
        errors.into_result()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionResponse {
    pub id: i64,
    pub device_name: Option<String>,
    pub ip_address: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub is_current: bool,
}

// ---------------------------------------------------------------------------
// Files and folders
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileEntry {
    pub id: i64,
    /// `None` at the top level.
    pub parent_id: Option<i64>,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    /// SHA-256 of the content in lowercase hex. `None` for folders.
    pub checksum: Option<String>,
    pub is_folder: bool,
    /// Shares of this file that currently grant access.
    pub active_share_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breadcrumb {
    pub id: i64,
    pub name: String,
}

/// One page of a folder together with where that folder is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderListing {
    /// From the top level down to and including the listed folder. Empty at the
    /// top level.
    pub breadcrumbs: Vec<Breadcrumb>,
    #[serde(flatten)]
    pub page: PaginatedResponse<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFolderRequest {
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<i64>,
}

impl Validate for CreateFolderRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check("name", check_item_name(&self.name));
        errors.into_result()
    }
}

/// Renames, moves or both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateFileRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Absent keeps the folder, `null` moves to the top level.
    #[serde(
        default,
        deserialize_with = "present_or_null",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<Option<i64>>,
}

impl Validate for UpdateFileRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        if let Some(name) = &self.name {
            errors.check("name", check_item_name(name));
        }
        if self.name.is_none() && self.parent_id.is_none() {
            errors.check("name", Err("Nothing to change.".into()));
        }
        errors.into_result()
    }
}

/// An item the user deleted. Its content is listed once, under the item that was
/// deleted, and counts towards the quota until it is removed for good.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrashEntry {
    #[serde(flatten)]
    pub entry: FileEntry,
    pub deleted_at: DateTime<Utc>,
    /// When it is removed automatically, if the server does that.
    pub purge_at: Option<DateTime<Utc>>,
    /// Including everything inside a folder.
    pub total_size_bytes: i64,
    /// Files and folders inside a deleted folder, at any depth.
    pub contained_items: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageQuota {
    /// Everything stored, including the trash.
    pub used_bytes: i64,
    /// The part of `used_bytes` that emptying the trash would free.
    pub trashed_bytes: i64,
    /// Held for uploads that are still running.
    pub reserved_bytes: i64,
    pub quota_bytes: i64,
    pub available_bytes: i64,
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

/// What to do when the destination already has an item with the same name.
/// Overwriting is deliberately not an option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NameConflict {
    /// Refuse with `NAME_CONFLICT`.
    #[default]
    Fail,
    /// Keep both by numbering the new one.
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadInitiateRequest {
    pub filename: String,
    /// Zero is allowed: an empty file has no chunks and is completed right away.
    pub size_bytes: i64,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub on_conflict: NameConflict,
}

impl Validate for UploadInitiateRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        errors.check("filename", check_item_name(&self.filename));
        if self.size_bytes < 0 {
            errors.check("size_bytes", Err("File size cannot be negative.".into()));
        }
        errors.into_result()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadInitiateResponse {
    pub upload_id: Uuid,
    /// Every chunk has exactly this size except the last one.
    pub chunk_size_bytes: i64,
    /// Chunks are numbered from 1 to this number. Zero for an empty file.
    pub total_chunks: i64,
    pub expires_at: DateTime<Utc>,
}

/// Acknowledges a chunk that is safely on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkReceipt {
    pub chunk_number: i64,
    /// Totals of the whole upload, for the progress display.
    pub received_chunks: i64,
    pub received_bytes: i64,
    pub total_chunks: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedChunk {
    pub chunk_number: i64,
    pub size_bytes: i64,
    /// Lets a client that lost its state check that it is resuming the same file.
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadState {
    Pending,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStatusResponse {
    pub upload_id: Uuid,
    pub filename: String,
    pub size_bytes: i64,
    pub parent_id: Option<i64>,
    pub chunk_size_bytes: i64,
    pub total_chunks: i64,
    pub received_chunks: Vec<ReceivedChunk>,
    pub received_bytes: i64,
    pub status: UploadState,
    /// The stored file, once completed.
    pub file_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Optional body of the completion request. Answers problems that only showed up
/// after the bytes were sent, without having to send them again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadCompleteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_conflict: Option<NameConflict>,
    /// Stores the file somewhere else than planned; `null` is the top level.
    #[serde(
        default,
        deserialize_with = "present_or_null",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<Option<i64>>,
}

/// Number of chunks of a file, following the contract of
/// [`UploadInitiateResponse`].
pub fn chunk_count(size_bytes: i64, chunk_size_bytes: i64) -> i64 {
    (size_bytes + chunk_size_bytes - 1) / chunk_size_bytes
}

/// Byte range `start..end` of a chunk, or `None` if the number is out of range.
pub fn chunk_range(
    size_bytes: i64,
    chunk_size_bytes: i64,
    chunk_number: i64,
) -> Option<(i64, i64)> {
    if chunk_number < 1 || chunk_number > chunk_count(size_bytes, chunk_size_bytes) {
        return None;
    }
    let start = (chunk_number - 1) * chunk_size_bytes;
    Some((start, (start + chunk_size_bytes).min(size_bytes)))
}

// ---------------------------------------------------------------------------
// Sharing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareAccess {
    /// Anyone who has the link can download, without an account.
    Public,
    /// Only the named account can download, after signing in.
    Recipient,
}

/// Sharing is read-only. Any other value is refused when the request is parsed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SharePermission {
    #[default]
    Read,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateShareRequest {
    pub file_id: i64,
    pub access: ShareAccess,
    /// Required for `recipient`, refused for `public`.
    #[serde(default)]
    pub recipient_email: Option<String>,
    #[serde(default)]
    pub permissions: SharePermission,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl Validate for CreateShareRequest {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        match (self.access, &self.recipient_email) {
            (ShareAccess::Recipient, Some(email)) => {
                errors.check("recipient_email", check_email(email))
            }
            (ShareAccess::Recipient, None) => errors.check(
                "recipient_email",
                Err("Enter the email address of the person to share with.".into()),
            ),
            (ShareAccess::Public, Some(_)) => errors.check(
                "recipient_email",
                Err("A public link cannot be limited to a person.".into()),
            ),
            (ShareAccess::Public, None) => {}
        }
        errors.into_result()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShareResponse {
    pub id: i64,
    pub file_id: i64,
    pub file_name: String,
    pub access: ShareAccess,
    pub recipient_email: Option<String>,
    pub permissions: SharePermission,
    /// Only ever sent to the owner, who needs it to copy the link again.
    pub share_token: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub is_expired: bool,
    pub created_at: DateTime<Utc>,
}

/// A file somebody else shared with the signed-in user.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReceivedShareResponse {
    pub share_token: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub owner_username: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// What the holder of a link learns about the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFileResponse {
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    /// SHA-256, so that the recipient can check what arrived.
    pub checksum: Option<String>,
    pub owner_username: String,
    pub access: ShareAccess,
    pub expires_at: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn move_request_tells_absent_from_null() {
        let absent: UpdateFileRequest = serde_json::from_value(json!({"name": "x"})).unwrap();
        assert_eq!(absent.parent_id, None);
        let root: UpdateFileRequest = serde_json::from_value(json!({"parent_id": null})).unwrap();
        assert_eq!(root.parent_id, Some(None));
        let folder: UpdateFileRequest = serde_json::from_value(json!({"parent_id": 7})).unwrap();
        assert_eq!(folder.parent_id, Some(Some(7)));

        // And the browser sends exactly that.
        assert_eq!(serde_json::to_value(&absent).unwrap(), json!({"name": "x"}));
        assert_eq!(
            serde_json::to_value(&root).unwrap(),
            json!({"parent_id": null})
        );
        assert_eq!(
            serde_json::to_value(&folder).unwrap(),
            json!({"parent_id": 7})
        );
        assert!(UpdateFileRequest::default().validate().is_err());
    }

    #[test]
    fn chunk_math_covers_the_file_exactly_once() {
        let mib = 1024 * 1024;
        for (size, chunk, expected) in [
            (0, mib, 0),
            (1, mib, 1),
            (mib, mib, 1),
            (mib + 1, mib, 2),
            (2 * mib + 137, mib, 3),
        ] {
            assert_eq!(chunk_count(size, chunk), expected);
            let mut next = 0;
            for number in 1..=expected {
                let (start, end) = chunk_range(size, chunk, number).unwrap();
                assert_eq!(start, next);
                assert!(end > start);
                next = end;
            }
            assert_eq!(next, size);
            assert_eq!(chunk_range(size, chunk, 0), None);
            assert_eq!(chunk_range(size, chunk, expected + 1), None);
        }
        assert_eq!(
            chunk_range(2 * mib + 137, mib, 3),
            Some((2 * mib, 2 * mib + 137))
        );
    }

    #[test]
    fn unsupported_permissions_are_refused_when_parsing() {
        let request = |permissions: &str| {
            serde_json::from_value::<CreateShareRequest>(
                json!({"file_id": 1, "access": "public", "permissions": permissions}),
            )
        };
        assert!(request("read").is_ok());
        for bad in ["write", "edit", "admin", "", "READ"] {
            assert!(request(bad).is_err(), "{bad}");
        }
        // The kind of access must be chosen explicitly.
        assert!(serde_json::from_value::<CreateShareRequest>(json!({"file_id": 1})).is_err());
    }

    #[test]
    fn share_recipient_rules() {
        let request = |access, email: Option<&str>| CreateShareRequest {
            file_id: 1,
            access,
            recipient_email: email.map(Into::into),
            permissions: SharePermission::Read,
            expires_at: None,
        };
        assert!(request(ShareAccess::Public, None).validate().is_ok());
        assert!(request(ShareAccess::Public, Some("a@b.co"))
            .validate()
            .is_err());
        assert!(request(ShareAccess::Recipient, Some("a@b.co"))
            .validate()
            .is_ok());
        assert!(request(ShareAccess::Recipient, Some("nope"))
            .validate()
            .is_err());
        assert!(request(ShareAccess::Recipient, None).validate().is_err());
    }

    #[test]
    fn listing_is_flat_json() {
        let listing = FolderListing {
            breadcrumbs: vec![Breadcrumb {
                id: 3,
                name: "Docs".into(),
            }],
            page: PaginatedResponse::new(Vec::<FileEntry>::new(), 101, 2, 50),
        };
        let value = serde_json::to_value(&listing).unwrap();
        assert_eq!(value["total_pages"], 3);
        assert_eq!(value["breadcrumbs"][0]["name"], "Docs");
        let back: FolderListing = serde_json::from_value(value).unwrap();
        assert_eq!(back, listing);
    }

    #[test]
    fn page_count() {
        let pages = |total| PaginatedResponse::<()>::new(vec![], total, 1, 50).total_pages;
        assert_eq!((pages(0), pages(1), pages(50), pages(51)), (0, 1, 1, 2));
    }
}
