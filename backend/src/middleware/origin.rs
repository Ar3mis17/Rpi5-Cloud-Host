//! Refuses state changes that another website makes a browser send.
//!
//! This also covers signing in and registering, where there is no session yet whose
//! CSRF token could be checked.

use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::Response,
};
use shared::error_code;
use url::Url;

use crate::{
    config::Config,
    errors::{AppError, AppResult},
    state::AppState,
};

pub async fn verify_origin(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> AppResult<Response> {
    if !request.method().is_safe() && !is_allowed(request.headers(), &state.config) {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            error_code::ORIGIN_NOT_ALLOWED,
            "This server does not accept changes from this website.",
        ));
    }
    Ok(next.run(request).await)
}

fn is_allowed(headers: &HeaderMap, config: &Config) -> bool {
    let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
    if !headers.contains_key(header::ORIGIN) {
        // Browsers send Origin with every request that changes something. Programs that
        // are not browsers do not have a victim's cookies.
        return matches!(
            text(header::HeaderName::from_static("sec-fetch-site")),
            None | Some("same-origin" | "none")
        );
    }
    let Some(origin) = text(header::ORIGIN).and_then(|origin| Url::parse(origin).ok()) else {
        return false;
    };
    let same_host = origin.host_str().is_some_and(|host| {
        let authority = match origin.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        text(header::HOST).is_some_and(|host| host.eq_ignore_ascii_case(&authority))
    });
    let origin = origin.origin();
    same_host
        || config
            .public_base_url
            .as_ref()
            .is_some_and(|url| url.origin() == origin)
        || config
            .allowed_origins
            .contains(&origin.ascii_serialization())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(pairs: &[(&str, &str)]) -> bool {
        let config = Config::read(|name| {
            let value = match name {
                "AR3MIS_DATABASE_URL" => "postgresql://u:p@h/d",
                "AR3MIS_JWT_SECRET" => "0123456789abcdef0123456789abcdef",
                "AR3MIS_STORAGE_ROOT" => "/data",
                "AR3MIS_CORS_ALLOW_ORIGINS" => "http://127.0.0.1:8080",
                "AR3MIS_PUBLIC_BASE_URL" => "https://public.example",
                _ => return None,
            };
            Some(value.to_string())
        })
        .unwrap();
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                header::HeaderName::try_from(*name).unwrap(),
                value.parse().unwrap(),
            );
        }
        is_allowed(&headers, &config)
    }

    #[test]
    fn own_and_configured_origins() {
        assert!(allowed(&[
            ("host", "cloud.example"),
            ("origin", "https://cloud.example")
        ]));
        assert!(allowed(&[
            ("host", "Cloud.Example:8443"),
            ("origin", "https://cloud.example:8443")
        ]));
        assert!(allowed(&[
            ("host", "127.0.0.1:8000"),
            ("origin", "http://127.0.0.1:8080")
        ]));
        assert!(allowed(&[
            ("host", "api:8000"),
            ("origin", "https://public.example")
        ]));
        assert!(allowed(&[("host", "cloud.example")]));
        assert!(allowed(&[
            ("host", "cloud.example"),
            ("sec-fetch-site", "same-origin")
        ]));
    }

    #[test]
    fn foreign_origins() {
        assert!(!allowed(&[
            ("host", "cloud.example"),
            ("origin", "https://evil.example")
        ]));
        assert!(!allowed(&[
            ("host", "cloud.example"),
            ("origin", "https://cloud.example.evil.example")
        ]));
        assert!(!allowed(&[
            ("host", "cloud.example"),
            ("origin", "https://cloud.example:8443")
        ]));
        assert!(!allowed(&[("host", "cloud.example"), ("origin", "null")]));
        assert!(!allowed(&[
            ("host", "cloud.example"),
            ("sec-fetch-site", "cross-site")
        ]));
        assert!(!allowed(&[
            ("host", "cloud.example"),
            ("sec-fetch-site", "same-site")
        ]));
    }
}
