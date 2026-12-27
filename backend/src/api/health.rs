use std::time::Duration;

use axum::{extract::State, http::StatusCode, Json};
use shared::HealthResponse;

use crate::state::AppState;

/// Containers, the proxy and monitoring only look at the status code.
pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    let database = tokio::time::timeout(
        Duration::from_secs(3),
        sqlx::query("SELECT 1").execute(&state.pool),
    );
    let storage = tokio::time::timeout(Duration::from_secs(5), state.storage.is_writable());
    let (database, storage) = tokio::join!(database, storage);
    let database = matches!(database, Ok(Ok(_)));
    let storage = storage.unwrap_or(false);

    let healthy = database && storage;
    let body = HealthResponse {
        status: if healthy { "healthy" } else { "unhealthy" }.into(),
        service: "ar3mis-cloud-api".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        database: if database {
            "connected"
        } else {
            "disconnected"
        }
        .into(),
        storage: if storage { "writable" } else { "unavailable" }.into(),
        timestamp: chrono::Utc::now(),
    };
    (
        if healthy {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(body),
    )
}
