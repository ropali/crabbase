//! Core full-stack e2e: health, auth, settings, collections, files, docs, shutdown.

mod common;

use common::http::{api_call, http_request};
use common::server::TestServer;
use serde_json::json;

#[test]
fn core_stack_health_auth_files_docs_and_shutdown() {
    let mut server = TestServer::start("e2e_core");
    let port = server.port;

    // ── Health probe ──────────────────────────────────────────────────────────
    let health = http_request(port, "GET", "/api/health", &[], None).unwrap();
    assert_eq!(health.status, 200);
    let health = health.json();
    assert_eq!(health["status"], json!("ok"));
    assert_eq!(health["version"], json!(env!("CARGO_PKG_VERSION")));

    // ── Bootstrap login + profile ─────────────────────────────────────────────
    let (status, login) = api_call(
        port,
        "POST",
        "/api/auth/_superusers/login",
        None,
        Some(&json!({
            "email": common::server::ADMIN_EMAIL,
            "password": common::server::ADMIN_PASSWORD
        })),
    );
    assert_eq!(status, 200, "login failed: {login}");
    let admin_token = login["tokens"]["accessToken"]
        .as_str()
        .expect("accessToken")
        .to_string();
    assert!(login["tokens"]["refreshToken"].is_string());

    let (status, profile) = api_call(port, "GET", "/api/auth/profile", Some(&admin_token), None);
    assert_eq!(status, 200);
    assert_eq!(profile["email"], json!(common::server::ADMIN_EMAIL));

    // ── Storage settings (local disk) ────────────────────────────────────────
    let (status, _) = api_call(
        port,
        "POST",
        "/api/settings/storage",
        Some(&admin_token),
        Some(&json!({
            "storageType": "local",
            "local": { "basePath": server.uploads_dir.to_string_lossy() },
            "s3": {
                "bucket": "",
                "region": "us-east-1",
                "accessKey": "",
                "secret": "",
                "endpoint": "",
                "forcePathStyle": true
            }
        })),
    );
    assert_eq!(status, 200);

    // ── Collection create + get ──────────────────────────────────────────────
    let (status, collection) = api_call(
        port,
        "POST",
        "/api/collections",
        Some(&admin_token),
        Some(&json!({
            "name": "e2e_notes",
            "collection_type": "base",
            "columns": [
                { "name": "title", "type": "text", "index": false },
                { "name": "body", "type": "text", "index": false },
                { "name": "cover", "type": "file", "index": false }
            ],
            "list_rule": "",
            "view_rule": "",
            "create_rule": "",
            "update_rule": "",
            "delete_rule": ""
        })),
    );
    assert_eq!(status, 200, "create collection failed: {collection}");
    assert_eq!(collection["name"], json!("e2e_notes"));

    let (status, fetched_collection) = api_call(
        port,
        "GET",
        "/api/collections/e2e_notes",
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(fetched_collection["name"], json!("e2e_notes"));

    // ── Files: multipart upload, download, attach, cleanup ───────────────────
    let boundary = "----crabbase-e2e-boundary";
    let file_bytes = b"hello e2e file bytes";
    let mut multipart = Vec::new();
    multipart.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    multipart.extend_from_slice(
        b"Content-Disposition: form-data; name=\"cover\"; filename=\"cover.txt\"\r\nContent-Type: text/plain\r\n\r\n",
    );
    multipart.extend_from_slice(file_bytes);
    multipart.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let auth_header = format!("Bearer {admin_token}");
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let upload_res = http_request(
        port,
        "POST",
        "/api/collections/e2e_notes/records/upload",
        &[
            ("Authorization", &auth_header),
            ("Content-Type", &content_type),
        ],
        Some(&multipart),
    )
    .expect("upload request");
    assert_eq!(
        upload_res.status,
        200,
        "upload failed: {}",
        String::from_utf8_lossy(&upload_res.body)
    );
    let uploaded = upload_res.json();
    let file_id = uploaded["files"][0]["id"]
        .as_str()
        .expect("file id")
        .to_string();
    let file_key = uploaded["files"][0]["key"]
        .as_str()
        .expect("file key")
        .to_string();
    assert_eq!(uploaded["files"][0]["backend"], json!("local"));
    let uploaded_path = server.uploads_dir.join(&file_key);
    assert!(
        uploaded_path.exists(),
        "uploaded file missing from disk at {}",
        uploaded_path.display()
    );

    let (status, with_file) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "with file", "cover": file_id } })),
    );
    assert_eq!(status, 200, "attach file failed: {with_file}");
    let file_record_id = with_file["id"].as_str().unwrap().to_string();

    let download = http_request(port, "GET", &format!("/api/files/{file_key}"), &[], None)
        .expect("file download");
    assert_eq!(download.status, 200);
    assert_eq!(download.body, file_bytes);

    let (status, files_list) = api_call(
        port,
        "GET",
        "/api/collections/e2e_notes/files",
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    let listed = files_list["items"]
        .as_array()
        .or_else(|| files_list["files"].as_array())
        .expect("file list array");
    assert!(
        listed.iter().any(|item| item["id"] == json!(file_id)),
        "uploaded file missing from collection listing: {files_list}"
    );

    let (status, _) = api_call(
        port,
        "DELETE",
        &format!("/api/collections/e2e_notes/records/{file_record_id}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    let gone = http_request(port, "GET", &format!("/api/files/{file_key}"), &[], None)
        .expect("file lookup after delete");
    assert_eq!(gone.status, 404);
    assert!(
        !uploaded_path.exists(),
        "deleting the record left file bytes on disk at {}",
        uploaded_path.display()
    );

    // ── Debug API docs endpoints ─────────────────────────────────────────────
    if cfg!(debug_assertions) {
        let docs = http_request(port, "GET", "/api/docs", &[], None).unwrap();
        assert_eq!(docs.status, 200);
        assert!(
            String::from_utf8_lossy(&docs.body)
                .to_ascii_lowercase()
                .contains("swagger")
        );
        let openapi = http_request(port, "GET", "/api/openapi.json", &[], None).unwrap();
        assert_eq!(openapi.status, 200);
        let spec = openapi.json();
        assert!(
            spec.get("openapi").is_some(),
            "openapi spec missing: {spec}"
        );
        assert!(spec["paths"].get("/jobs").is_some());
        assert!(spec["paths"].get("/backups").is_some());
    }

    // ── Graceful SIGTERM shutdown ────────────────────────────────────────────
    #[cfg(unix)]
    {
        let exit_status = server.shutdown_with_sigterm();
        assert!(
            exit_status.success(),
            "server exited with {exit_status} after SIGTERM:\n{}",
            server.log_tail()
        );
        assert!(
            server.log_text().contains("shutdown signal received"),
            "graceful shutdown was not logged:\n{}",
            server.log_tail()
        );
    }
}
