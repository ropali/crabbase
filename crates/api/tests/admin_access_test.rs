//! Cross-cutting admin authorization checks.
//!
//! Every administrative route must reject anonymous callers with 401 and a
//! valid non-superuser token with 403. Route-specific suites cover happy paths;
//! this suite catches a middleware/route-layer regression that would expose any
//! admin surface to regular authenticated users.

mod common;

use axum::http::{Method, Request, StatusCode};
use common::{TestApp, create_regular_user_token, insert_superuser, login};

#[tokio::test]
async fn admin_endpoints_reject_anonymous_and_regular_users() {
    let app = TestApp::new("admin_access").await;
    insert_superuser(&app.db.pool, "admin@test.com", "admin_pw").await;
    let admin = login(&app, "_superusers", "admin@test.com", "admin_pw").await;
    let member = create_regular_user_token(&app, &admin).await;

    let paths = [
        "/api/collections",
        "/api/settings/mail",
        "/api/settings/app",
        "/api/settings/email-templates",
        "/api/settings/storage",
        "/api/settings/backups",
        "/api/settings/jobs",
        "/api/backups",
        "/api/crons",
        "/api/jobs",
        "/api/logs",
        "/api/logs/stats",
    ];

    for path in paths {
        let res = app.get(path).await;
        assert_eq!(
            res.status(),
            StatusCode::UNAUTHORIZED,
            "anonymous GET {path} must be 401"
        );

        let res = app.get_auth(path, &member).await;
        assert_eq!(
            res.status(),
            StatusCode::FORBIDDEN,
            "regular-user GET {path} must be 403"
        );
    }

    // Destructive file deletion is admin-only as well.
    let res = app
        .request(
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/files/not-a-real-key")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .request(
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/files/not-a-real-key")
                .header("Authorization", format!("Bearer {member}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}
