use axum::{
    Router,
    body::Body,
    http::{HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use crabbase_api::{get_app_routes, state::AppState};
use rust_embed::RustEmbed;
use sqlx::{Pool, Postgres};
use std::{future::IntoFuture, net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};
use tracing::{info, info_span, warn};

use crate::config::Config;

#[derive(RustEmbed, Clone)]
#[folder = "../crates/admin-ui/dist"]
#[compression = "zstd"]
struct AdminAssets;

/// Body for an unknown `/api/*` route.
///
/// The SPA fallback must never answer for the API: returning `index.html` with
/// a 200 makes clients parse HTML as JSON and fail with serde's opaque
/// "expected value at line 1 column 1". In practice this means the server is
/// running a build older than the admin UI it is serving.
#[derive(serde::Serialize)]
struct ApiNotFound {
    code: &'static str,
    message: &'static str,
}

// Handler to serve static assets or fallback to index.html for SPA routes
async fn static_handler(uri: Uri) -> impl IntoResponse {
    if uri.path() == "/api" || uri.path().starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(ApiNotFound {
                code: "NOT_FOUND",
                message: "Unknown API route. The server is probably running an older build \
                          than the admin UI it is serving.",
            }),
        )
            .into_response();
    }

    let path = uri.path().trim_start_matches('/');

    // Attempt to fetch file from embedded assets
    if let Some(content) = AdminAssets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();

        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime.as_ref())
            .body(Body::from(content.data))
            .unwrap();
    }

    // SPA fallback: return embedded index.html for unknown paths
    if let Some(content) = AdminAssets::get("index.html") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html")
            .body(Body::from(content.data))
            .unwrap();
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Body::from("404 Not Found"))
        .unwrap()
}

/// Read pool for the audit log target.
///
/// This is a separate pool from the writer's (see `PgLogWriter::spawn`) so a
/// slow admin page cannot starve the log pipeline, and separate from the
/// application pool because the logs may live in another database entirely.
/// A malformed URL already aborted startup in `run_log_migrations`, so a
/// failure here only means "no reader", not "stop the server".
fn logs_pool(config: &Config) -> Option<Pool<Postgres>> {
    let section = config.logging.database.as_ref().filter(|db| db.enabled)?;
    let setup = section.to_setup();

    crabbase_db::connection::pool(
        &setup.database_url,
        &setup.schema,
        setup.writer.pool_max_connections,
    )
    .map_err(|err| eprintln!("Warning: log reader pool unavailable: {err}"))
    .ok()
}

/// How long to let in-flight requests drain before dropping them.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Methods a browser client may use against the API.
const CORS_METHODS: [Method; 7] = [
    Method::GET,
    Method::HEAD,
    Method::POST,
    Method::PUT,
    Method::PATCH,
    Method::DELETE,
    Method::OPTIONS,
];

fn cors_layer(config: &Config) -> CorsLayer {
    let allow_any = config.cors_origins.is_empty() || config.cors_origins.iter().any(|o| o == "*");

    if allow_any {
        if config.cors_origins.is_empty() {
            warn!(
                "server.cors_origins is empty: allowing every origin. Set it in crabbase.toml \
                 before exposing this server to the internet."
            );
        }

        return CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);
    }

    let origins: Vec<HeaderValue> = config
        .cors_origins
        .iter()
        .filter_map(|origin| match HeaderValue::from_str(origin) {
            Ok(value) => Some(value),
            Err(_) => {
                warn!(origin = %origin, "ignoring invalid server.cors_origins entry");
                None
            }
        })
        .collect();

    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods(CORS_METHODS)
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::CACHE_CONTROL,
            HeaderName::from_static("last-event-id"),
        ])
        .max_age(Duration::from_secs(600))
}

/// Serve until a shutdown signal, then wait up to [`DRAIN_TIMEOUT`] for
/// in-flight requests. On timeout the listener and connections are dropped so
/// the caller can still flush logs and release job leases.
async fn serve_with_shutdown(listener: TcpListener, app: Router) -> std::io::Result<()> {
    // The signal handler flips this channel so axum stops accepting connections
    // while the same task still owns the drain deadline. `timeout` must wrap
    // only the drain phase: wrapping the server future itself would put a
    // 30-second lifetime on the whole process, which is exactly what used to
    // kill a healthy admin server a `DRAIN_TIMEOUT` after startup.
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let mut shutdown_rx = shutdown_rx;
        // Err means the sender was dropped, which cannot happen while we are
        // inside this future; treat it as a shutdown request either way.
        let _ = shutdown_rx.wait_for(|shutting_down| *shutting_down).await;
    })
    .into_future();

    tokio::pin!(server);

    // Phase 1: serve normally until a signal arrives.
    tokio::select! {
        result = &mut server => return result,
        _ = crate::shutdown_signal() => {
            let _ = shutdown_tx.send(true);
        }
    }

    // Phase 2: wait for in-flight requests, but not forever.
    match tokio::time::timeout(DRAIN_TIMEOUT, server).await {
        Ok(result) => result,
        Err(_) => {
            warn!(
                seconds = DRAIN_TIMEOUT.as_secs(),
                "graceful shutdown timed out; dropping remaining connections"
            );
            Ok(())
        }
    }
}

/// Realtime background tasks and the handles the API state needs.
struct RealtimeRuntime {
    hub: Arc<crabbase_realtime::hub::Hub>,
    sink: crabbase_realtime::outbox::RealtimeSink,
    config: crabbase_realtime::RealtimeConfig,
    shutdown: CancellationToken,
}

fn start_realtime(config: &Config, db_pool: &Pool<Postgres>) -> RealtimeRuntime {
    let realtime_config = config.realtime.to_realtime_config();
    let hub = crabbase_realtime::hub::Hub::new(realtime_config.hub_config());
    let sink = crabbase_realtime::outbox::RealtimeSink::new(config.realtime.enabled);
    let shutdown = CancellationToken::new();

    let reader = crabbase_realtime::reader::CdcReader::new(
        db_pool.clone(),
        hub.event_sender(),
        Default::default(),
    );
    tokio::spawn(reader.run(shutdown.clone()));

    RealtimeRuntime {
        hub,
        sink,
        config: realtime_config,
        shutdown,
    }
}

pub async fn run_server(
    config: &Config,
    db_pool: Pool<Postgres>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = TcpListener::bind(&config.server_bind_addr).await?;
    let bound_addr = listener
        .local_addr()
        .map(|addr| addr.to_string())
        .unwrap_or_else(|_| config.server_bind_addr.clone());
    let display_addr = bound_addr.replace("0.0.0.0", "localhost");
    info!("Starting API server on http://{}/api", display_addr);
    info!("To access Admin Dashboard, run: cargo run -- admin (or make admin)");

    let realtime = start_realtime(config, &db_pool);
    let app_state = AppState {
        db: db_pool,
        logs: logs_pool(config),
        max_request_body_bytes: config.max_request_body_bytes,
        hub: realtime.hub,
        realtime: realtime.sink,
        realtime_config: realtime.config,
    };

    let cors = cors_layer(config);

    let api = get_app_routes(app_state).layer(cors).layer(TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
        info_span!("http_request", method = %req.method(), path = %req.uri().path())
    }));

    let result = serve_with_shutdown(listener, api).await;
    realtime.shutdown.cancel();
    result?;

    Ok(())
}

pub async fn run_admin(
    config: &Config,
    db_pool: Pool<Postgres>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let display_addr = config.admin_bind_addr.replace("0.0.0.0", "localhost");
    info!("Starting Admin dashboard on http://{}/", display_addr);
    info!("API endpoints available at http://{}/api", display_addr);

    let listener = TcpListener::bind(&config.admin_bind_addr).await?;

    let realtime = start_realtime(config, &db_pool);
    let app_state = AppState {
        db: db_pool,
        logs: logs_pool(config),
        max_request_body_bytes: config.max_request_body_bytes,
        hub: realtime.hub,
        realtime: realtime.sink,
        realtime_config: realtime.config,
    };
    let api = get_app_routes(app_state)
        .layer(cors_layer(config))
        .layer(TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
            info_span!("http_request", method = %req.method(), path = %req.uri().path())
        }));

    let app = Router::new()
        .route(
            "/admin",
            axum::routing::get(|| async { Redirect::temporary("/") }),
        )
        .route(
            "/admin/",
            axum::routing::get(|| async { Redirect::temporary("/") }),
        )
        .merge(api)
        .fallback(static_handler);

    let result = serve_with_shutdown(listener, app).await;
    realtime.shutdown.cancel();
    result?;

    Ok(())
}
