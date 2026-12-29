mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, expect, insert_superuser, login};
use http_body_util::BodyExt;
use serde_json::json;

async fn admin_token(app: &TestApp) -> String {
    insert_superuser(&app.db.pool, "admin@example.com", "secret123").await;
    login(app, "_superusers", "admin@example.com", "secret123").await
}

#[tokio::test]
async fn backups_require_admin() {
    let app = TestApp::new("backups_auth").await;

    let res = app.post_json("/api/backups", json!({}), None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app.get("/api/backups").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let missing = uuid::Uuid::new_v4();
    let res = app.get(&format!("/api/backups/{missing}/download")).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .request(
            axum::http::Request::builder()
                .method(axum::http::Method::DELETE)
                .uri(format!("/api/backups/{missing}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn completed_backup_downloads_and_delete_removes_the_file() {
    let app = TestApp::new("backups_files").await;
    let token = admin_token(&app).await;

    let dir = std::env::temp_dir().join(format!(
        "crabbase-backup-api-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let res = app
        .post_json(
            "/api/settings/backups",
            json!({
                "enabled": true,
                "storageType": "local",
                "dir": dir.to_str().expect("temp dir path"),
            }),
            Some(&token),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app.post_json("/api/backups", json!({}), Some(&token)).await;
    let body = expect(res, StatusCode::ACCEPTED).await;
    let backup_id = body["backup"]["id"]
        .as_str()
        .expect("backup id")
        .to_string();
    let filename = body["backup"]["filename"]
        .as_str()
        .expect("backup filename")
        .to_string();

    // Simulate the worker completing the backup and writing the dump file.
    let content = b"fake backup dump bytes".to_vec();
    sqlx::query(
        "UPDATE _backups
         SET status = 'completed', size_bytes = $2, checksum = 'test', finished = now()
         WHERE id = $1",
    )
    .bind(uuid::Uuid::parse_str(&backup_id).unwrap())
    .bind(content.len() as i64)
    .execute(&app.db.pool)
    .await
    .unwrap();
    std::fs::write(dir.join(&filename), &content).unwrap();

    let res = app
        .get_auth(&format!("/api/backups/{backup_id}/download"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    let disposition = res.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .expect("content-disposition");
    assert!(disposition.starts_with("attachment;"), "{disposition}");
    assert!(disposition.contains(&filename), "{disposition}");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), content.as_slice());

    // Deleting the backup removes both the catalog row and the artifact.
    let res = app
        .delete_auth(&format!("/api/backups/{backup_id}"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(
        !dir.join(&filename).exists(),
        "backup file should be removed on delete"
    );

    let res = app
        .get_auth(&format!("/api/backups/{backup_id}/download"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let res = app.get_auth("/api/backups", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["total"], 0);

    let res = app
        .delete_auth(&format!("/api/backups/{backup_id}"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn create_list_and_conflict_download() {
    let app = TestApp::new("backups_flow").await;
    let token = admin_token(&app).await;

    let res = app.post_json("/api/backups", json!({}), Some(&token)).await;
    let body = expect(res, StatusCode::ACCEPTED).await;
    let backup_id = body["backup"]["id"]
        .as_str()
        .expect("backup id")
        .to_string();
    let job_id = body["jobId"].as_str().expect("job id").to_string();

    let row: (String, String) = sqlx::query_as(
        "SELECT b.status, j.kind FROM _backups b JOIN _jobs j ON j.id = b.job_id WHERE b.id = $1",
    )
    .bind(uuid::Uuid::parse_str(&backup_id).unwrap())
    .fetch_one(&app.db.pool)
    .await
    .unwrap();
    assert_eq!(row.0, "pending");
    assert_eq!(row.1, "backup.create");

    let _: uuid::Uuid = uuid::Uuid::parse_str(&job_id).unwrap();

    let res = app.get_auth("/api/backups", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["status"], "pending");

    let res = app
        .get_auth(&format!("/api/backups/{backup_id}/download"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn cron_validation_and_run_conflict() {
    let app = TestApp::new("crons_flow").await;
    let token = admin_token(&app).await;

    let res = app.get_auth("/api/crons", &token).await;
    let body = expect(res, StatusCode::OK).await;
    let crons = body.as_array().expect("cron list");
    let backup_cron = crons
        .iter()
        .find(|c| c["name"] == "db.backup")
        .expect("db.backup seed");

    let id = backup_cron["id"].as_str().unwrap();

    let res = app
        .patch_json(
            &format!("/api/crons/{id}"),
            json!({ "schedule": "not a cron" }),
            &token,
        )
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    let res = app
        .patch_json(
            &format!("/api/crons/{id}"),
            json!({ "schedule": "0 3 * * *", "enabled": true }),
            &token,
        )
        .await;
    expect(res, StatusCode::OK).await;

    let first = app
        .post_json(&format!("/api/crons/{id}/run"), json!({}), Some(&token))
        .await;
    expect(first, StatusCode::ACCEPTED).await;

    let second = app
        .post_json(&format!("/api/crons/{id}/run"), json!({}), Some(&token))
        .await;
    assert_eq!(second.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn backup_storage_cloud_is_normalized_to_s3() {
    let app = TestApp::new("backups_storage_alias").await;
    let token = admin_token(&app).await;

    // Saving the legacy admin-facing value canonicalizes it.
    let res = app
        .post_json(
            "/api/settings/backups",
            json!({ "storageType": "cloud", "dir": "./backups" }),
            Some(&token),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let stored: (String,) = sqlx::query_as("SELECT value FROM _settings WHERE name = 'backups'")
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    let stored: serde_json::Value = serde_json::from_str(&stored.0).unwrap();
    assert_eq!(stored["storageType"], "s3");

    // A legacy value already persisted in the settings table is also read as s3.
    sqlx::query("UPDATE _settings SET value = $1 WHERE name = 'backups'")
        .bind(r#"{"enabled":true,"dir":"./backups","storageType":"cloud"}"#)
        .execute(&app.db.pool)
        .await
        .unwrap();

    let res = app.get_auth("/api/settings/backups", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["storageType"], "s3");
}

#[tokio::test]
async fn backup_and_job_settings_are_stored_in_settings_table() {
    let app = TestApp::new("jobs_settings").await;
    let token = admin_token(&app).await;

    let res = app.get_auth("/api/settings/backups", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["pgDumpPath"], "pg_dump");

    let res = app
        .post_json(
            "/api/settings/backups",
            json!({
                "enabled": true,
                "dir": "/tmp/crabbase-test-backups",
                "pgDumpPath": "/usr/bin/pg_dump",
                "retentionDays": 7,
                "maxConcurrent": 1,
                "dumpSchema": false,
                "schema": "crabbase"
            }),
            Some(&token),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app.get_auth("/api/settings/backups", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["retentionDays"], 7);
    assert_eq!(body["dir"], "/tmp/crabbase-test-backups");

    let res = app
        .post_json(
            "/api/settings/jobs",
            json!({
                "enabled": true,
                "worker": false,
                "scheduler": false,
                "tickSeconds": 15,
                "leaseSeconds": 60,
                "concurrency": 2
            }),
            Some(&token),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app.get_auth("/api/settings/jobs", &token).await;
    let body = expect(res, StatusCode::OK).await;
    assert_eq!(body["tickSeconds"], 15);
    assert_eq!(body["worker"], false);
}
