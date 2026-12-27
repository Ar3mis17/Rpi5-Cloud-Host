//! Machine-readable values of [`crate::ErrorResponse::error`]. The browser app
//! branches on these, never on the human-readable message.

/// No usable credentials were sent.
pub const UNAUTHENTICATED: &str = "UNAUTHENTICATED";
/// The access token has expired. Refreshing the session may help.
pub const TOKEN_EXPIRED: &str = "TOKEN_EXPIRED";
/// The session was revoked or has expired. Only signing in again helps.
pub const SESSION_ENDED: &str = "SESSION_ENDED";
/// The email and password did not match an account.
pub const INVALID_CREDENTIALS: &str = "INVALID_CREDENTIALS";
/// The request did not carry the CSRF token of the current session.
pub const CSRF_INVALID: &str = "CSRF_INVALID";
/// The request came from an origin that is not allowed to use this API.
pub const ORIGIN_NOT_ALLOWED: &str = "ORIGIN_NOT_ALLOWED";
pub const ACCOUNT_INACTIVE: &str = "ACCOUNT_INACTIVE";
pub const REGISTRATION_DISABLED: &str = "REGISTRATION_DISABLED";
pub const PASSWORD_RESET_DISABLED: &str = "PASSWORD_RESET_DISABLED";
pub const RESET_TOKEN_INVALID: &str = "RESET_TOKEN_INVALID";
pub const RATE_LIMITED: &str = "RATE_LIMITED";

pub const VALIDATION_ERROR: &str = "VALIDATION_ERROR";
pub const NOT_FOUND: &str = "NOT_FOUND";
pub const METHOD_NOT_ALLOWED: &str = "METHOD_NOT_ALLOWED";
pub const CONFLICT: &str = "CONFLICT";
/// An active item with the same name already exists in the destination folder.
pub const NAME_CONFLICT: &str = "NAME_CONFLICT";
/// The destination folder does not exist, was deleted or is not a folder.
pub const PARENT_NOT_FOUND: &str = "PARENT_NOT_FOUND";
/// A folder cannot be moved into itself or one of its own subfolders.
pub const FOLDER_CYCLE: &str = "FOLDER_CYCLE";

pub const UPLOAD_NOT_FOUND: &str = "UPLOAD_NOT_FOUND";
/// Some chunks have not been received yet.
pub const UPLOAD_INCOMPLETE: &str = "UPLOAD_INCOMPLETE";
pub const UPLOAD_ALREADY_COMPLETED: &str = "UPLOAD_ALREADY_COMPLETED";
/// The upload is being completed or changed by another request.
pub const UPLOAD_BUSY: &str = "UPLOAD_BUSY";
/// The chunk number is outside the range of this upload.
pub const CHUNK_OUT_OF_RANGE: &str = "CHUNK_OUT_OF_RANGE";
/// The chunk body does not have the size this position requires.
pub const CHUNK_SIZE_MISMATCH: &str = "CHUNK_SIZE_MISMATCH";
/// Different bytes were already accepted for this chunk number.
pub const CHUNK_CONFLICT: &str = "CHUNK_CONFLICT";
/// Stored chunks no longer match what was acknowledged. They must be sent again.
pub const CHUNK_DAMAGED: &str = "CHUNK_DAMAGED";
pub const FILE_TOO_LARGE: &str = "FILE_TOO_LARGE";
pub const TOO_MANY_UPLOADS: &str = "TOO_MANY_UPLOADS";
pub const QUOTA_EXCEEDED: &str = "QUOTA_EXCEEDED";
/// The server's disk does not have enough free space.
pub const INSUFFICIENT_STORAGE: &str = "INSUFFICIENT_STORAGE";
/// The database knows the file but its bytes are missing or damaged on disk.
pub const OBJECT_UNAVAILABLE: &str = "OBJECT_UNAVAILABLE";

/// The link does not exist, was revoked or its file was deleted.
pub const SHARE_NOT_FOUND: &str = "SHARE_NOT_FOUND";
pub const SHARE_EXPIRED: &str = "SHARE_EXPIRED";
/// Recipient-only share opened without being signed in.
pub const SHARE_LOGIN_REQUIRED: &str = "SHARE_LOGIN_REQUIRED";
/// Recipient-only share opened by somebody else.
pub const SHARE_WRONG_RECIPIENT: &str = "SHARE_WRONG_RECIPIENT";

pub const SERVICE_UNAVAILABLE: &str = "SERVICE_UNAVAILABLE";
pub const INTERNAL_ERROR: &str = "INTERNAL_ERROR";
