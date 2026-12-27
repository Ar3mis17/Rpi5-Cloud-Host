//! What happens to every response: common headers, JSON bodies for the errors axum answers
//! itself, and the access log.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{MatchedPath, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::{stream, StreamExt};
use shared::error_code;
use tracing::Instrument;

use crate::{errors::AppError, state::AppState};

/// How long a client may pause while the rest of its request is thrown away.
const REST_STALLED_AFTER: Duration = Duration::from_secs(10);

/// Logs the route a request matched and never its actual address, which may contain the
/// secret token of a share link.
pub async fn log(route: Option<MatchedPath>, request: Request, next: Next) -> Response {
    let route = route.as_ref().map_or("(none)", MatchedPath::as_str);
    let span = tracing::info_span!("request", method = %request.method(), route);
    let started = Instant::now();
    let response = next.run(request).instrument(span.clone()).await;

    let _entered = span.enter();
    let (status, ms) = (
        response.status().as_u16(),
        started.elapsed().as_millis() as u64,
    );
    if route.ends_with("/health") && status == 200 {
        tracing::debug!(status, ms, "answered");
    } else {
        tracing::info!(status, ms, "answered");
    }
    response
}

/// Reads what is left of a refused request, up to the size of a chunk. A browser that is
/// still sending would otherwise only see a broken connection instead of the answer, which
/// may be that the session has to be renewed.
pub async fn read_the_rest(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if request.method().is_safe() {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let body = Arc::new(Mutex::new(body.into_data_stream()));
    let frames = |body: Arc<Mutex<axum::body::BodyDataStream>>| {
        stream::poll_fn(move |context| {
            let mut body = body.lock().unwrap_or_else(PoisonError::into_inner);
            body.poll_next_unpin(context)
        })
    };
    let request = Request::from_parts(parts, Body::from_stream(frames(body.clone())));
    let response = next.run(request).await;
    if !response.status().is_success() {
        let mut rest = frames(body);
        let mut size = 0;
        while let Ok(Some(Ok(frame))) = tokio::time::timeout(REST_STALLED_AFTER, rest.next()).await
        {
            size += frame.len() as i64;
            if size > state.config.upload_chunk_size_bytes {
                break;
            }
        }
    }
    response
}

pub async fn finish(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.status() == StatusCode::METHOD_NOT_ALLOWED
        && !response.headers().contains_key(header::CONTENT_TYPE)
    {
        let allow = response.headers().get(header::ALLOW).cloned();
        response = AppError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            error_code::METHOD_NOT_ALLOWED,
            "This address does not support this kind of request.",
        )
        .into_response();
        if let Some(allow) = allow {
            response.headers_mut().insert(header::ALLOW, allow);
        }
    }
    let headers = response.headers_mut();
    // Files are served as what they were uploaded as, never as what a browser makes of them.
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // Everything here is private or changes at any time.
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

pub async fn not_found() -> AppError {
    AppError::not_found("This address does not exist.")
}
