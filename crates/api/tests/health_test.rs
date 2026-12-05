//! `/api/health` must be a public, release-build-safe probe.

mod common;

use axum::http::StatusCode;
use common::{TestApp, expect};

#[tokio::test]
async fn test_health_is_public_and_reports_version() {
    let app = TestApp::new("health").await;

    // No token: the probe must not require authentication.
    let res = app.get("/api/health").await;
    let body = expect(res, StatusCode::OK).await;

    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn test_health_fails_when_database_is_unreachable() {
    let app = TestApp::new("health_db_down").await;

    // Close the pool so the `SELECT 1` probe cannot borrow a connection.
    app.db.pool.close().await;

    let res = app.get("/api/health").await;
    let body = expect(res, StatusCode::SERVICE_UNAVAILABLE).await;

    assert_eq!(body["status"], "error");
}
