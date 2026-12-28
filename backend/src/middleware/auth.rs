//! Finds out who is calling. Protected routes sit behind [`require_session`].

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::Response,
};
use axum_extra::extract::cookie::CookieJar;
use shared::{error_code, paths::CSRF_HEADER};

use crate::{
    auth_utils::{TokenError, TokenType, ACCESS_COOKIE},
    errors::{AppError, AppResult},
    models::User,
    services::sessions,
    state::AppState,
};

#[derive(Clone)]
pub struct CurrentUser {
    pub session_id: i64,
    pub user: Arc<User>,
}

impl CurrentUser {
    pub fn id(&self) -> i64 {
        self.user.id
    }
}

/// Lets a request through only with a valid access token of a live session, and state
/// changes only with the CSRF token of that session. If other requests have such a token,
/// it has to fit as well: the cookies are shared by all tabs of a browser, and a tab that
/// still shows one user must not get the files of another one who has signed in since.
pub async fn require_session(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> AppResult<Response> {
    let current = authenticate(&state, request.headers()).await?;
    if !request.method().is_safe() || request.headers().contains_key(CSRF_HEADER) {
        verify_csrf(&state, current.session_id, request.headers())?;
    }
    request.extensions_mut().insert(current);
    Ok(next.run(request).await)
}

/// For routes that also work signed out. Whoever is signed in is recognized, and
/// anything else counts as signed out.
pub async fn optional_session(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> AppResult<Response> {
    match authenticate(&state, request.headers()).await {
        Ok(current) => {
            request.extensions_mut().insert(current);
        }
        Err(AppError::Request {
            status: StatusCode::UNAUTHORIZED,
            ..
        }) => {}
        Err(error) => return Err(error),
    }
    Ok(next.run(request).await)
}

pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> AppResult<CurrentUser> {
    let jar = CookieJar::from_headers(headers);
    let token = jar
        .get(ACCESS_COOKIE)
        .ok_or_else(AppError::unauthenticated)?;
    let claims = state
        .tokens
        .verify(token.value(), TokenType::Access)
        .map_err(|error| match error {
            TokenError::Expired => AppError::new(
                StatusCode::UNAUTHORIZED,
                error_code::TOKEN_EXPIRED,
                "Your session has to be renewed.",
            ),
            TokenError::Invalid => AppError::unauthenticated(),
        })?;
    let user_id = claims.user_id().ok_or_else(AppError::unauthenticated)?;
    // Asking the database every time is what makes a revoked session end immediately.
    let user = sessions::active_user(&state.pool, claims.sid, user_id)
        .await?
        .ok_or_else(AppError::session_ended)?;
    Ok(CurrentUser {
        session_id: claims.sid,
        user: Arc::new(user),
    })
}

pub fn verify_csrf(state: &AppState, session_id: i64, headers: &HeaderMap) -> AppResult<()> {
    let presented = headers
        .get(CSRF_HEADER)
        .map(|value| value.as_bytes())
        .unwrap_or_default();
    if state.tokens.is_csrf_token(session_id, presented) {
        Ok(())
    } else {
        Err(AppError::new(
            StatusCode::FORBIDDEN,
            error_code::CSRF_INVALID,
            "This page is out of date. Reload it and try again.",
        ))
    }
}
