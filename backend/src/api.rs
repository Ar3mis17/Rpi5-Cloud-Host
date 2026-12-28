//! HTTP handlers and the routes that lead to them.
//!
//! Which paths need a session is decided here and nowhere else.

use axum::{
    extract::DefaultBodyLimit,
    http::{header, HeaderName, HeaderValue, Method},
    middleware::{from_fn, from_fn_with_state},
    routing::{delete, get, post},
    Router,
};
use shared::paths::{API_BASE, CSRF_HEADER};
use tower_http::cors::CorsLayer;

use crate::{
    config::Config,
    middleware::{auth, origin, rate_limit, response},
    state::AppState,
};

pub mod accounts;
mod files;
mod health;
mod shares;
mod trash;
mod uploads;

/// JSON bodies are small. Chunks of files are not read as a whole and have their own limit.
const MAX_JSON_BYTES: usize = 64 * 1024;

pub fn router(state: AppState) -> Router {
    let with_session = |router: Router<AppState>| {
        router.route_layer(from_fn_with_state(state.clone(), auth::require_session))
    };

    // Can be tried by anyone, so attempts are counted.
    let credentials = Router::new()
        .route("/auth/register", post(accounts::register))
        .route("/auth/login", post(accounts::login))
        .route("/auth/forgot-password", post(accounts::forgot_password))
        .route("/auth/reset-password", post(accounts::reset_password))
        .route_layer(from_fn_with_state(
            state.clone(),
            rate_limit::limit_by_address,
        ));

    // These look at the cookies themselves, because they also have to work when the
    // access token has expired.
    let session = Router::new()
        .route("/auth/session", get(accounts::session))
        .route("/auth/refresh", post(accounts::refresh))
        .route("/auth/logout", post(accounts::logout));

    let shared_files = Router::new()
        .route("/shares/access/:token", get(shares::open))
        .route("/shares/access/:token/download", get(shares::download))
        .route_layer(from_fn_with_state(state.clone(), auth::optional_session));

    let private = with_session(
        Router::new()
            .route(
                "/auth/me",
                get(accounts::me).patch(accounts::update_profile),
            )
            .route("/auth/change-password", post(accounts::change_password))
            .route(
                "/auth/sessions",
                get(accounts::list_sessions).delete(accounts::revoke_other_sessions),
            )
            .route("/auth/sessions/:id", delete(accounts::revoke_session))
            .route("/files", get(files::list))
            .route("/files/folder", post(files::create_folder))
            .route("/files/quota", get(files::quota))
            .route("/files/trash", get(trash::list).delete(trash::empty))
            .route(
                "/files/:id",
                get(files::get).patch(files::update).delete(files::delete),
            )
            .route("/files/:id/download", get(files::download))
            .route("/files/:id/restore", post(trash::restore))
            .route("/files/:id/permanent", delete(trash::delete_permanently))
            .route("/uploads", get(uploads::list))
            .route("/uploads/initiate", post(uploads::initiate))
            .route("/uploads/:id", delete(uploads::cancel))
            .route("/uploads/:id/chunk", post(uploads::receive_chunk))
            .route("/uploads/:id/status", get(uploads::status))
            .route("/uploads/:id/complete", post(uploads::complete))
            .route("/shares", get(shares::list).post(shares::create))
            .route("/shares/received", get(shares::list_received))
            .route("/shares/:id", delete(shares::revoke)),
    );

    let api = Router::new()
        .route("/health", get(health::health))
        .merge(credentials)
        .merge(session)
        .merge(shared_files)
        .merge(private);

    let mut app = Router::new()
        // The same answer in both places: monitoring and containers use the short one.
        .route("/health", get(health::health))
        .nest(API_BASE, api)
        .fallback(response::not_found)
        .layer(DefaultBodyLimit::max(MAX_JSON_BYTES))
        .layer(from_fn_with_state(state.clone(), origin::verify_origin));
    if !state.config.allowed_origins.is_empty() {
        app = app.layer(cors(&state.config));
    }
    app.layer(from_fn(response::finish))
        .layer(from_fn_with_state(state.clone(), response::read_the_rest))
        .layer(from_fn(response::log))
        .with_state(state)
}

/// Lets pages of the configured origins use the API, for serving the app separately during
/// development. Otherwise browsers only allow pages of the same origin.
fn cors(config: &Config) -> CorsLayer {
    let origins: Vec<HeaderValue> = config
        .allowed_origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::POST,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([header::CONTENT_TYPE, HeaderName::from_static(CSRF_HEADER)])
        .allow_credentials(true)
}
