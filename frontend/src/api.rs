//! Requests to the server.
//!
//! The browser attaches the session cookies by itself. This module adds the CSRF token,
//! which also tells the server for which session this page is meant to act. It renews the
//! session when necessary and turns every failure into an [`ApiError`] with a message that
//! can be shown.

use std::{cell::RefCell, collections::BTreeMap};

use futures_util::{
    future::{LocalBoxFuture, Shared},
    FutureExt,
};
use gloo_net::http::{Method, RequestBuilder};
use gloo_timers::callback::Timeout;
use leptos::task::spawn_local;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use shared::{error_code, paths, *};
use uuid::Uuid;
use web_sys::{AbortController, Blob, RequestCache, RequestCredentials};

use crate::{device, session::Session};

/// Where the API is. A different place can be chosen when the app is built. It has to
/// belong to the same site, or browsers will not send the session cookies.
const BASE: &str = match option_env!("AR3MIS_API_BASE") {
    Some(base) => base,
    None => paths::API_BASE,
};

/// The server could not be reached or did not answer in time.
pub const UNREACHABLE: &str = "UNREACHABLE";
/// Something answered, but not in the way our server does.
pub const UNEXPECTED_ANSWER: &str = "UNEXPECTED_ANSWER";
/// The browser or a file on this device is the problem.
pub const LOCAL: &str = "LOCAL";

const SECOND: u32 = 1000;
const MINUTE: u32 = 60 * SECOND;

pub type ApiResult<T = ()> = Result<T, ApiError>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ApiError {
    /// One of [`shared::error_code`] or one of the constants above.
    pub code: String,
    pub message: String,
    /// What is wrong with single input fields, by their name.
    pub fields: BTreeMap<String, String>,
    pub retry_after_seconds: Option<u32>,
}

impl ApiError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }

    /// Whether the same request may well succeed a moment later.
    pub fn is_temporary(&self) -> bool {
        [
            UNREACHABLE,
            error_code::SERVICE_UNAVAILABLE,
            error_code::UPLOAD_BUSY,
            error_code::RATE_LIMITED,
        ]
        .contains(&self.code.as_str())
    }

    fn unreachable() -> Self {
        Self::new(
            UNREACHABLE,
            "The server cannot be reached. Check your connection and try again.",
        )
    }

    fn unexpected() -> Self {
        Self::new(
            UNEXPECTED_ANSWER,
            "The server sent an answer that this app does not understand. Reload the page. If that does not help, \
             the app and the server do not fit together.",
        )
    }

    fn from_answer(status: u16, retry_after_seconds: Option<u32>, body: &str) -> Self {
        let Ok(answer) = serde_json::from_str::<ErrorResponse>(body) else {
            // Not from our server, but from a proxy in front of it.
            return match status {
                502..=504 => Self::new(
                    error_code::SERVICE_UNAVAILABLE,
                    "The server is not available at the moment. Try again in a while.",
                ),
                // For example the address that Vercel gives the app, where only the app is.
                404 | 405 => Self::new(
                    UNEXPECTED_ANSWER,
                    "There is no Ar3mis Cloud server at this address. Open the app at the address of your server.",
                ),
                _ => Self::unexpected(),
            };
        };
        let fields = match answer.details {
            Some(Value::Object(details)) => details
                .into_iter()
                .filter_map(|(field, problem)| Some((field, problem.as_str()?.to_string())))
                .collect(),
            _ => BTreeMap::new(),
        };
        Self {
            code: answer.error,
            message: answer.message,
            fields,
            retry_after_seconds,
        }
    }
}

impl From<ValidationErrors> for ApiError {
    fn from(errors: ValidationErrors) -> Self {
        Self {
            code: error_code::VALIDATION_ERROR.into(),
            message: errors.to_string(),
            fields: errors.fields().clone(),
            retry_after_seconds: None,
        }
    }
}

enum Payload<'a> {
    Empty,
    Json(String),
    Content(&'a Blob),
}

struct Call<'a> {
    method: Method,
    path: &'a str,
    payload: Payload<'a>,
    /// Asks for no more than the first byte of a file.
    is_trial: bool,
    timeout_ms: u32,
}

impl<'a> Call<'a> {
    fn new(method: Method, path: &'a str) -> Self {
        Self {
            method,
            path,
            payload: Payload::Empty,
            is_trial: false,
            timeout_ms: 30 * SECOND,
        }
    }
}

/// Stops a request when it takes too long, and an upload also when nobody waits for it any
/// more. Everything else is short and simply ends unheard. To stop it as well would not only
/// be pointless: it can crash the network process of WebKit, and with it go the cookies.
struct Deadline {
    controller: AbortController,
    is_upload: bool,
    _timeout: Timeout,
}

impl Deadline {
    fn new(timeout_ms: u32, is_upload: bool) -> Option<Self> {
        let controller = AbortController::new().ok()?;
        let timeout = Timeout::new(timeout_ms, {
            let controller = controller.clone();
            move || controller.abort()
        });
        Some(Self {
            controller,
            is_upload,
            _timeout: timeout,
        })
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        if self.is_upload {
            self.controller.abort();
        }
    }
}

thread_local! {
    /// The refresh that is running, shared by all requests that need it.
    static RENEWAL: RefCell<Option<Shared<LocalBoxFuture<'static, ApiResult>>>> = const { RefCell::new(None) };
    /// How often the session was renewed since the page was opened.
    static RENEWALS: RefCell<u32> = const { RefCell::new(0) };
}

#[derive(Clone, Copy)]
pub struct Api {
    pub session: Session,
}

impl Api {
    pub fn new() -> Self {
        Self {
            session: Session::new(),
        }
    }

    // How requests are made ----------------------------------------------------------

    /// Sends a request once and returns the body of a successful answer.
    async fn attempt(self, call: &Call<'_>) -> ApiResult<String> {
        let is_upload = matches!(call.payload, Payload::Content(_));
        let deadline = Deadline::new(call.timeout_ms, is_upload);
        let mut request = RequestBuilder::new(&format!("{BASE}{}", call.path))
            .method(call.method.clone())
            .credentials(RequestCredentials::Include)
            .cache(RequestCache::NoStore)
            .abort_signal(
                deadline
                    .as_ref()
                    .map(|deadline| deadline.controller.signal())
                    .as_ref(),
            );
        if let Some(token) = self.session.csrf_token() {
            request = request.header(paths::CSRF_HEADER, &token);
        }
        if call.is_trial {
            request = request.header("Range", "bytes=0-0");
        }
        let request = match &call.payload {
            Payload::Empty => request.build(),
            Payload::Json(text) => request
                .header("Content-Type", "application/json")
                .body(text),
            Payload::Content(blob) => request
                .header("Content-Type", "application/octet-stream")
                .body(*blob),
        };
        let answer = request
            .map_err(|_| ApiError::unreachable())?
            .send()
            .await
            .map_err(|_| ApiError::unreachable())?;
        let body = answer.text().await.map_err(|_| ApiError::unreachable())?;
        if answer.ok() {
            return Ok(body);
        }
        let retry_after = answer
            .headers()
            .get("Retry-After")
            .and_then(|seconds| seconds.parse().ok());
        Err(ApiError::from_answer(answer.status(), retry_after, &body))
    }

    /// Sends a request, and once more if only the session had to be renewed for it.
    async fn send(self, call: Call<'_>) -> ApiResult<String> {
        let user = self.session.user_id_now();
        let renewals = RENEWALS.with_borrow(|count| *count);
        let error = match self.attempt(&call).await {
            Ok(body) => return Ok(body),
            Err(error) => error,
        };
        match error.code.as_str() {
            error_code::TOKEN_EXPIRED | error_code::UNAUTHENTICATED => {
                self.renew_since(renewals).await?
            }
            // The answer to a recipient whose access has just expired.
            error_code::SHARE_LOGIN_REQUIRED if user.is_some() => {
                self.renew_since(renewals).await?
            }
            // Somebody signed in again in another tab.
            error_code::CSRF_INVALID => {
                let info = self.session_info().await?;
                self.session.update(info);
            }
            error_code::SESSION_ENDED => {
                self.session.ended();
                return Err(error);
            }
            _ => return Err(error),
        }
        // Never do something in the name of another user who has signed in meanwhile.
        if user != self.session.user_id_now() {
            return Err(error);
        }
        let result = self.attempt(&call).await;
        if let Err(error) = &result {
            if [
                error_code::TOKEN_EXPIRED,
                error_code::UNAUTHENTICATED,
                error_code::SESSION_ENDED,
            ]
            .contains(&error.code.as_str())
            {
                self.session.ended();
            }
        }
        result
    }

    /// Renews the session, unless another request did so since `renewals` was read.
    async fn renew_since(self, renewals: u32) -> ApiResult {
        if renewals == RENEWALS.with_borrow(|count| *count) {
            self.renew().await?;
        }
        Ok(())
    }

    /// Exchanges the refresh cookie for new ones. If several requests need this at the
    /// same time, it still happens only once.
    async fn renew(self) -> ApiResult {
        let running = RENEWAL.with_borrow_mut(|renewal| {
            renewal
                .get_or_insert_with(|| {
                    let task = async move {
                        let result = self.renew_now().await;
                        RENEWAL.with_borrow_mut(Option::take);
                        result
                    };
                    let task = task.boxed_local().shared();
                    // Also finishes if the page that needed it is closed in the meantime.
                    spawn_local(task.clone().map(|_| ()));
                    task
                })
                .clone()
        });
        running.await
    }

    async fn renew_now(self) -> ApiResult {
        let call = Call::new(Method::POST, paths::AUTH_REFRESH);
        let mut result = self.attempt(&call).await;
        if result
            .as_ref()
            .is_err_and(|error| error.is(error_code::CSRF_INVALID))
        {
            let info = self.session_info().await?;
            if !self.session.update(info) {
                return Ok(());
            }
            result = self.attempt(&call).await;
        }
        match result {
            Ok(body) => {
                self.session.signed_in(parse(&body)?);
                RENEWALS.with_borrow_mut(|count| *count += 1);
                Ok(())
            }
            // Without a connection nobody knows, so the user is not signed out.
            Err(error) if error.is_temporary() || error.is(UNEXPECTED_ANSWER) => Err(error),
            Err(error) => {
                self.session.ended();
                Err(error)
            }
        }
    }

    async fn session_info(self) -> ApiResult<SessionInfo> {
        let call = Call::new(Method::GET, paths::AUTH_SESSION);
        parse(&self.attempt(&call).await?)
    }

    async fn request(self, method: Method, path: &str) -> ApiResult<String> {
        self.send(Call::new(method, path)).await
    }

    async fn request_with(
        self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> ApiResult<String> {
        let json = serde_json::to_string(body)
            .map_err(|error| ApiError::new(LOCAL, &error.to_string()))?;
        self.send(Call {
            payload: Payload::Json(json),
            ..Call::new(method, path)
        })
        .await
    }

    async fn get<T: DeserializeOwned>(self, path: &str) -> ApiResult<T> {
        parse(&self.request(Method::GET, path).await?)
    }

    // Accounts and sessions ------------------------------------------------------------

    /// Finds out who is signed in, renewing the session if that is necessary.
    pub async fn load_session(self) {
        match self.session_info().await {
            Ok(info) => {
                if self.session.update(info) {
                    if let Err(error) = self.renew().await {
                        if error.is_temporary() || error.is(UNEXPECTED_ANSWER) {
                            self.session.unknown(error);
                        } else {
                            self.session.signed_out();
                        }
                    }
                }
            }
            Err(error) => self.session.unknown(error),
        }
    }

    pub async fn register(self, request: &RegisterRequest) -> ApiResult {
        let answer = parse(
            &self
                .request_with(Method::POST, paths::AUTH_REGISTER, request)
                .await?,
        )?;
        self.finish_sign_in(answer).await
    }

    pub async fn login(self, request: &LoginRequest) -> ApiResult {
        let answer = parse(
            &self
                .request_with(Method::POST, paths::AUTH_LOGIN, request)
                .await?,
        )?;
        self.finish_sign_in(answer).await
    }

    /// Browsers may silently refuse the cookies, for example those meant for HTTPS on a
    /// page without it. Everything would look fine until the next request.
    async fn finish_sign_in(self, answer: AuthResponse) -> ApiResult {
        let info = self.session_info().await?;
        if info.user.is_none() {
            return Err(ApiError::new(
                LOCAL,
                "Your browser did not keep the sign-in cookie. Open this page with https:// and allow cookies for it.",
            ));
        }
        self.session.update(info);
        self.session.signed_in(answer);
        device::announce_session_change();
        Ok(())
    }

    pub async fn logout(self) -> ApiResult {
        self.request(Method::POST, paths::AUTH_LOGOUT).await?;
        self.session.left();
        device::announce_session_change();
        Ok(())
    }

    pub async fn update_profile(self, request: &UpdateProfileRequest) -> ApiResult {
        self.session.set_user(parse(
            &self
                .request_with(Method::PATCH, paths::AUTH_ME, request)
                .await?,
        )?);
        Ok(())
    }

    pub async fn change_password(self, request: &ChangePasswordRequest) -> ApiResult {
        self.request_with(Method::POST, paths::AUTH_CHANGE_PASSWORD, request)
            .await
            .map(drop)
    }

    pub async fn forgot_password(
        self,
        request: &ForgotPasswordRequest,
    ) -> ApiResult<MessageResponse> {
        parse(
            &self
                .request_with(Method::POST, paths::AUTH_FORGOT_PASSWORD, request)
                .await?,
        )
    }

    pub async fn reset_password(self, request: &ResetPasswordRequest) -> ApiResult {
        self.request_with(Method::POST, paths::AUTH_RESET_PASSWORD, request)
            .await
            .map(drop)
    }

    pub async fn sessions(self) -> ApiResult<Vec<SessionResponse>> {
        self.get(paths::AUTH_SESSIONS).await
    }

    pub async fn revoke_session(self, id: i64) -> ApiResult {
        self.request(Method::DELETE, &paths::auth_session(id))
            .await
            .map(drop)
    }

    pub async fn revoke_other_sessions(self) -> ApiResult {
        self.request(Method::DELETE, paths::AUTH_SESSIONS)
            .await
            .map(drop)
    }

    // Files ----------------------------------------------------------------------------

    pub async fn list_files(
        self,
        folder: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> ApiResult<FolderListing> {
        self.get(&paths::list_files(folder, page, page_size, false))
            .await
    }

    pub async fn list_folders(
        self,
        folder: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> ApiResult<FolderListing> {
        self.get(&paths::list_files(folder, page, page_size, true))
            .await
    }

    pub async fn quota(self) -> ApiResult<StorageQuota> {
        self.get(paths::FILES_QUOTA).await
    }

    pub async fn create_folder(self, request: &CreateFolderRequest) -> ApiResult<FileEntry> {
        parse(
            &self
                .request_with(Method::POST, paths::FILES_FOLDER, request)
                .await?,
        )
    }

    pub async fn update_file(self, id: i64, request: &UpdateFileRequest) -> ApiResult<FileEntry> {
        parse(
            &self
                .request_with(Method::PATCH, &paths::file(id), request)
                .await?,
        )
    }

    pub async fn delete_file(self, id: i64) -> ApiResult {
        self.request(Method::DELETE, &paths::file(id))
            .await
            .map(drop)
    }

    pub async fn download_file(self, id: i64) -> ApiResult {
        self.download(&paths::file_download(id)).await
    }

    /// A download is not a request of this app but of the browser, which would show an
    /// error as a page of its own. So it is tried out first, which also renews the session.
    /// HEAD would not do for this, because its answers never say what is wrong.
    async fn download(self, path: &str) -> ApiResult {
        self.send(Call {
            is_trial: true,
            ..Call::new(Method::GET, path)
        })
        .await?;
        device::download(&format!("{BASE}{path}"));
        Ok(())
    }

    pub async fn trash(
        self,
        page: i64,
        page_size: i64,
    ) -> ApiResult<PaginatedResponse<TrashEntry>> {
        self.get(&paths::list_trash(page, page_size)).await
    }

    pub async fn restore_file(self, id: i64) -> ApiResult<FileEntry> {
        parse(&self.request(Method::POST, &paths::file_restore(id)).await?)
    }

    pub async fn delete_permanently(self, id: i64) -> ApiResult {
        self.request(Method::DELETE, &paths::file_permanent(id))
            .await
            .map(drop)
    }

    pub async fn empty_trash(self) -> ApiResult {
        self.request(Method::DELETE, paths::FILES_TRASH)
            .await
            .map(drop)
    }

    // Uploads --------------------------------------------------------------------------

    pub async fn uploads(self) -> ApiResult<Vec<UploadStatusResponse>> {
        self.get(paths::UPLOADS).await
    }

    pub async fn initiate_upload(
        self,
        request: &UploadInitiateRequest,
    ) -> ApiResult<UploadInitiateResponse> {
        parse(
            &self
                .request_with(Method::POST, paths::UPLOADS_INITIATE, request)
                .await?,
        )
    }

    pub async fn upload_status(self, id: Uuid) -> ApiResult<UploadStatusResponse> {
        self.get(&paths::upload_status(id)).await
    }

    pub async fn upload_chunk(
        self,
        id: Uuid,
        number: i64,
        content: &Blob,
    ) -> ApiResult<ChunkReceipt> {
        let path = paths::upload_chunk(id, number);
        let payload = Payload::Content(content);
        parse(
            &self
                .send(Call {
                    payload,
                    timeout_ms: 10 * MINUTE,
                    ..Call::new(Method::POST, &path)
                })
                .await?,
        )
    }

    pub async fn complete_upload(
        self,
        id: Uuid,
        request: &UploadCompleteRequest,
    ) -> ApiResult<FileEntry> {
        let path = paths::upload_complete(id);
        let json = serde_json::to_string(request)
            .map_err(|error| ApiError::new(LOCAL, &error.to_string()))?;
        let payload = Payload::Json(json);
        // Putting a large file together takes a while. Asking again gives the same answer.
        parse(
            &self
                .send(Call {
                    payload,
                    timeout_ms: 10 * MINUTE,
                    ..Call::new(Method::POST, &path)
                })
                .await?,
        )
    }

    pub async fn cancel_upload(self, id: Uuid) -> ApiResult {
        self.request(Method::DELETE, &paths::upload(id))
            .await
            .map(drop)
    }

    // Sharing --------------------------------------------------------------------------

    pub async fn shares(self, file_id: Option<i64>) -> ApiResult<Vec<ShareResponse>> {
        self.get(&paths::list_shares(file_id)).await
    }

    pub async fn received_shares(self) -> ApiResult<Vec<ReceivedShareResponse>> {
        self.get(paths::SHARES_RECEIVED).await
    }

    pub async fn create_share(self, request: &CreateShareRequest) -> ApiResult<ShareResponse> {
        parse(
            &self
                .request_with(Method::POST, paths::SHARES, request)
                .await?,
        )
    }

    pub async fn revoke_share(self, id: i64) -> ApiResult {
        self.request(Method::DELETE, &paths::share(id))
            .await
            .map(drop)
    }

    pub async fn open_share(self, token: &str) -> ApiResult<SharedFileResponse> {
        self.get(&paths::share_access(token)).await
    }

    pub async fn download_share(self, token: &str) -> ApiResult {
        self.download(&paths::share_download(token)).await
    }
}

fn parse<T: DeserializeOwned>(body: &str) -> ApiResult<T> {
    serde_json::from_str(body).map_err(|_| ApiError::unexpected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_the_server() {
        let error = ApiError::from_answer(
            422,
            None,
            r#"{"error":"VALIDATION_ERROR","message":"Enter a name.","details":{"name":"Enter a name."}}"#,
        );
        assert!(error.is(error_code::VALIDATION_ERROR));
        assert_eq!(error.fields["name"], "Enter a name.");

        // Other details are not messages for input fields.
        let error = ApiError::from_answer(
            409,
            Some(5),
            r#"{"error":"UPLOAD_INCOMPLETE","message":"1 part is missing.","details":{"missing_chunks":[2]}}"#,
        );
        assert!(error.fields.is_empty());
        assert_eq!(error.retry_after_seconds, Some(5));
    }

    #[test]
    fn answers_of_somebody_else() {
        let proxy = ApiError::from_answer(502, None, "<html>Bad Gateway</html>");
        assert!(proxy.is_temporary());
        let website = ApiError::from_answer(404, None, "<!DOCTYPE html>");
        assert!(website.is(UNEXPECTED_ANSWER) && !website.is_temporary());
        assert!(website.message.contains("no Ar3mis Cloud server"));
        assert!(parse::<StorageQuota>("<!DOCTYPE html>")
            .unwrap_err()
            .is(UNEXPECTED_ANSWER));
    }
}
