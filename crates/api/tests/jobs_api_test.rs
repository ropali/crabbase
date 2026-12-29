//! HTTP API integration tests for the admin jobs endpoints.
//!
//! Covers admin authorization, status/kind filters, pagination, job detail,
//! and the 404 path. These routes back the dashboard's job queue view.

mod common;

use axum::http::StatusCode;
use common::{TestApp, create_regular_user_token, expect, insert_superuser, login};
use serde_json::json;
use uuid::Uuid;

async fn setup() -> (TestApp, String) {
    let app = TestApp::new("jobs_api").await;
    insert_superuser(&app.db.pool, "admin@test.com", "admin_pw").await;
    let token = login(&app, "_superusers", "admin@test.com", "admin_pw").await;
    (app, token)
}

/// Insert a job directly with an explicit age (in minutes) so ordering and
/// filters are deterministic.
async fn seed_job(
    app: &TestApp,
    kind: &str,
    status: &str,
    last_error: Option<&str>,
    minutes_ago: i32,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO _jobs (kind, status, payload, last_error, created, run_at)
         VALUES ($1, $2, '{}'::jsonb, $3, now() - $4 * interval '1 minute',
                 now() - $4 * interval '1 minute')
         RETURNING id",
    )
    .bind(kind)
    .bind(status)
    .bind(last_error)
    .bind(minutes_ago)
    .fetch_one(&app.db.pool)
    .await
    .expect("seed job")
}

#[tokio::test]
async fn jobs_endpoints_require_admin() {
    let app = TestApp::new("jobs_api_auth").await;
    let missing_id = Uuid::new_v4();

    // Anonymous callers are rejected with 401.
    let res = app.get("/api/jobs").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app.get(&format!("/api/jobs/{missing_id}")).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // A valid token from a regular auth collection is not admin.
    insert_superuser(&app.db.pool, "admin@test.com", "admin_pw").await;
    let admin = login(&app, "_superusers", "admin@test.com", "admin_pw").await;
    let member = create_regular_user_token(&app, &admin).await;

    let res = app.get_auth("/api/jobs", &member).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = app
        .get_auth(&format!("/api/jobs/{missing_id}"), &member)
        .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn jobs_api_lists_filters_paginates_and_returns_details() {
    let (app, token) = setup().await;

    let newest_succeeded = seed_job(&app, "backup.create", "succeeded", None, 0).await;
    let failed_cleanup = seed_job(&app, "logs.cleanup", "failed", Some("bad row"), 1).await;
    let failed_backup_new =
        seed_job(&app, "backup.create", "failed", Some("newer failure"), 2).await;
    let failed_backup_old = seed_job(&app, "backup.create", "failed", Some("disk full"), 3).await;

    // Unfiltered list is newest-first and uses the camelCase JSON contract.
    let res = app.get_auth("/api/jobs", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["total"], json!(4));
    assert_eq!(body["page"], json!(1));
    assert!(body.get("per_page").is_none(), "snake_case per_page leaked");
    assert_eq!(body["perPage"], json!(20));
    let items = body["items"].as_array().expect("items array");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["id"], json!(newest_succeeded.to_string()));
    assert_eq!(items[0]["status"], json!("succeeded"));
    assert!(items[0].get("runAt").is_some(), "camelCase runAt");
    assert!(
        items[0].get("maxAttempts").is_some(),
        "camelCase maxAttempts"
    );

    // Filter by status + kind.
    let res = app
        .get_auth("/api/jobs?status=failed&kind=backup.create", &token)
        .await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["total"], json!(2));
    let items = body["items"].as_array().expect("items array");
    assert_eq!(
        items
            .iter()
            .map(|j| j["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![failed_backup_new.to_string(), failed_backup_old.to_string()]
    );
    assert_eq!(items[0]["lastError"], json!("newer failure"));

    // Pagination applies to both items and total.
    let res = app
        .get_auth(
            "/api/jobs?status=failed&kind=backup.create&page=2&per_page=1",
            &token,
        )
        .await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["total"], json!(2));
    assert_eq!(body["page"], json!(2));
    assert_eq!(body["perPage"], json!(1));
    let items = body["items"].as_array().expect("items array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], json!(failed_backup_old.to_string()));

    // Job detail returns the row including lastError.
    let res = app
        .get_auth(&format!("/api/jobs/{failed_cleanup}"), &token)
        .await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["id"], json!(failed_cleanup.to_string()));
    assert_eq!(body["kind"], json!("logs.cleanup"));
    assert_eq!(body["status"], json!("failed"));
    assert_eq!(body["lastError"], json!("bad row"));

    // Unknown job id is a 404.
    let res = app
        .get_auth(&format!("/api/jobs/{}", Uuid::new_v4()), &token)
        .await;
    let body = expect(res, StatusCode::NOT_FOUND).await;
    assert_eq!(body["code"], json!("NOT_FOUND"));
}
