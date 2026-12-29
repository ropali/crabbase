//! Full-stack audit log pipeline e2e.

mod common;

use std::time::Duration;

use common::http::{admin_login, api_call, http_request};
use common::server::{TestServer, TestServerOptions};
use common::wait_until;
use serde_json::{Value, json};

#[test]
fn audit_log_pipeline_captures_requests_and_excludes_internal_paths() {
    let server = TestServer::start_with(
        "e2e_logs",
        TestServerOptions {
            logging: true,
            ..Default::default()
        },
    );
    let port = server.port;
    let admin_token = admin_login(port);

    // Generate audited activity: collection create + record create.
    let (status, _) = api_call(
        port,
        "POST",
        "/api/collections",
        Some(&admin_token),
        Some(&json!({
            "name": "e2e_notes",
            "collection_type": "base",
            "columns": [{ "name": "title", "type": "text" }],
            "list_rule": "",
            "view_rule": "",
            "create_rule": "",
            "update_rule": "",
            "delete_rule": ""
        })),
    );
    assert_eq!(status, 200);
    let (status, _) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "audited" } })),
    );
    assert_eq!(status, 200);

    // Requests that must NOT produce audit rows.
    let health = http_request(port, "GET", "/api/health", &[], None).unwrap();
    assert_eq!(health.status, 200);
    let stats = http_request(port, "GET", "/api/realtime/stats", &[], None).unwrap();
    assert_eq!(stats.status, 200);

    let mut log_page = Value::Null;
    assert!(
        wait_until(Duration::from_secs(10), || {
            let (status, page) = api_call(
                port,
                "GET",
                "/api/logs?range=all&per_page=200",
                Some(&admin_token),
                None,
            );
            if status == 200 {
                log_page = page.clone();
                let items = page["items"].as_array();
                page["enabled"] == json!(true)
                    && page["total"].as_u64().unwrap_or(0) > 0
                    && items.is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item["action"] == json!("record.create"))
                    })
            } else {
                false
            }
        }),
        "audit logs did not appear; last page: {log_page}"
    );

    let items = log_page["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|item| item["action"] == json!("record.create")),
        "record.create missing from audit log: {log_page}"
    );
    assert!(
        items.iter().all(|item| item["path"] != json!("/api/logs")),
        "logs endpoint should not audit itself: {log_page}"
    );
    assert!(
        items
            .iter()
            .all(|item| item["path"] != json!("/api/health")),
        "health endpoint should not be audited: {log_page}"
    );
    assert!(
        items.iter().all(|item| {
            !item["path"]
                .as_str()
                .unwrap_or_default()
                .starts_with("/api/realtime")
        }),
        "realtime endpoints should not be audited: {log_page}"
    );

    let (status, log_stats) = api_call(
        port,
        "GET",
        "/api/logs/stats?range=24h",
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(log_stats["enabled"], json!(true));
    assert!(log_stats["total"].as_u64().unwrap() > 0);
    assert!(!log_stats["buckets"].as_array().unwrap().is_empty());
}
