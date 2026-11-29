//! End-to-end coverage for the date-only (`Date`) field type.

mod common;

use axum::http::StatusCode;
use common::{TestApp, create_collection, create_record_api, expect, insert_superuser, login};
use serde_json::json;

async fn setup() -> (TestApp, String) {
    let app = TestApp::new("date_field").await;
    insert_superuser(&app.db.pool, "admin@test.com", "admin_pw").await;
    let token = login(&app, "_superusers", "admin@test.com", "admin_pw").await;
    (app, token)
}

#[tokio::test]
async fn test_date_only_field_end_to_end() {
    let (app, token) = setup().await;

    create_collection(
        &app,
        "date_only_table",
        vec![
            json!({ "name": "label", "type": "text" }),
            json!({ "name": "due_date", "type": "Date", "index": true }),
            json!({ "name": "completed_on", "type": "Date" }),
        ],
        &token,
    )
    .await;

    // The column must be a real Postgres DATE, not TIMESTAMPTZ/TEXT.
    let pg_type: String = sqlx::query_scalar(
        "SELECT data_type
         FROM information_schema.columns
         WHERE table_schema = current_schema()
           AND table_name = $1
           AND column_name = $2",
    )
    .bind("date_only_table")
    .bind("due_date")
    .fetch_one(&app.db.pool)
    .await
    .expect("column metadata");
    assert_eq!(pg_type, "date");

    let created = create_record_api(
        &app,
        "date_only_table",
        json!({ "label": "A", "due_date": "2026-09-01" }),
    )
    .await;
    let record_id = created["id"].as_str().expect("record id").to_string();
    assert_eq!(created["data"]["due_date"], "2026-09-01");
    assert!(created["data"]["completed_on"].is_null());

    let fetched = expect(
        app.get(&format!(
            "/api/collections/date_only_table/records/{record_id}"
        ))
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(fetched["data"]["due_date"], "2026-09-01");

    let listed = expect(
        app.get_auth("/api/collections/date_only_table/records", &token)
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        listed["items"][0]["data"]["due_date"], "2026-09-01",
        "date must round-trip through the list endpoint"
    );

    let patched = expect(
        app.patch_json(
            &format!("/api/collections/date_only_table/records/{record_id}"),
            json!({ "data": { "due_date": "2026-12-31", "completed_on": "2026-10-15" } }),
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(patched["data"]["due_date"], "2026-12-31");
    assert_eq!(patched["data"]["completed_on"], "2026-10-15");

    let filtered = expect(
        app.get_auth(
            "/api/collections/date_only_table/records?filter=due_date = '2026-12-31'",
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        filtered["items"].as_array().unwrap().len(),
        1,
        "date filters should compare correctly"
    );

    // A datetime string must not silently lose its time.
    let bad = app
        .post_json(
            "/api/collections/date_only_table/records",
            json!({ "data": { "label": "B", "due_date": "2026-09-01T12:00:00Z" } }),
            None,
        )
        .await;
    expect(bad, StatusCode::BAD_REQUEST).await;

    // Nullable date can be cleared.
    let cleared = expect(
        app.patch_json(
            &format!("/api/collections/date_only_table/records/{record_id}"),
            json!({ "data": { "due_date": null } }),
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(cleared["data"]["due_date"].is_null());
}
