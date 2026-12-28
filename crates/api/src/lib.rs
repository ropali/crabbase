pub mod middleware;
pub mod routes;
pub mod state;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Json, Router, response::Html, routing::get};
use crabbase_realtime::RealtimeState;
use serde_json::{Value, json};
use state::AppState;

/// Upper bound for request bodies (multipart file uploads included) when the
/// host config does not override it.
pub const MAX_REQUEST_BODY_BYTES: usize = 100 * 1024 * 1024;

#[cfg(debug_assertions)]
const OPENAPI_JSON: &str = include_str!("../../../openapi.json");

#[cfg(debug_assertions)]
const SWAGGER_HTML: &str = include_str!("routes/swagger.html");

pub fn get_app_routes(state: AppState) -> Router {
    let max_request_body_bytes = state.max_request_body_bytes;
    let collections_router = routes::collections::get_routes(state.clone());

    let realtime_state = RealtimeState {
        db: state.db.clone(),
        hub: state.hub.clone(),
        config: state.realtime_config.clone(),
    };

    let mut api = Router::new()
        .nest("/collections", collections_router.clone())
        .nest("/collection", collections_router)
        .nest("/auth", routes::auth::get_routes(state.clone()))
        .nest("/settings", routes::setting::get_routes(state.clone()))
        .nest("/files", routes::files::get_routes(state.clone()))
        .nest("/backups", routes::backups::get_routes(state.clone()))
        .nest("/crons", routes::crons::get_routes(state.clone()))
        .nest("/jobs", routes::jobs::get_routes(state.clone()))
        .nest("/logs", routes::logs::get_routes(state.clone()))
        .route("/health", get(health))
        .layer(DefaultBodyLimit::max(max_request_body_bytes))
        .layer(from_fn(middleware::log::log_requests))
        .with_state(state);

    #[cfg(debug_assertions)]
    {
        api = api
            .route("/docs", get(swagger_ui))
            .route("/openapi.json", get(openapi_json))
    }

    Router::new()
        .nest("/api", api)
        .merge(crabbase_realtime::routes(realtime_state))
}

/// Public health probe. It must stay available in release builds (unlike the
/// debug-only OpenAPI routes) and must not require authentication.
///
/// The DB round-trip makes this a readiness check: a reachable API process
/// with a dead database reports 503 instead of 200.
async fn health(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let db_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
        .is_ok();

    let status = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    let body = json!({
        "status": if db_ok { "ok" } else { "error" },
        "version": env!("CARGO_PKG_VERSION"),
    });

    (status, Json(body))
}

#[cfg(debug_assertions)]
async fn openapi_json() -> Json<serde_json::Value> {
    let spec: serde_json::Value = serde_json::from_str(OPENAPI_JSON).unwrap();
    Json(spec)
}

#[cfg(debug_assertions)]
async fn swagger_ui() -> Result<Html<String>, StatusCode> {
    Ok(Html(SWAGGER_HTML.to_string()))
}
