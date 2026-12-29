//! Full-stack jobs, cron dispatch, and backup lifecycle e2e.

mod common;

use std::time::Duration;

use common::http::{admin_login, api_call, http_request};
use common::server::{TestServer, TestServerOptions};
use common::wait_until;
use serde_json::{Value, json};

#[test]
fn jobs_cron_and_backup_lifecycle() {
    let server = TestServer::start_with(
        "e2e_jobs",
        TestServerOptions {
            backups: true,
            ..Default::default()
        },
    );
    let port = server.port;
    let admin_token = admin_login(port);

    // ── Backup settings: local schema-scoped dumps ───────────────────────────
    let (status, _) = api_call(
        port,
        "POST",
        "/api/settings/backups",
        Some(&admin_token),
        Some(&json!({
            "enabled": true,
            "dir": server.backups_dir.to_string_lossy(),
            "storageType": "local",
            "pgDumpPath": "pg_dump",
            "retentionDays": 14,
            "maxConcurrent": 1,
            "dumpSchema": true,
            "schema": server.schema
        })),
    );
    assert_eq!(status, 200);

    // ── Cron dispatch through the real worker ────────────────────────────────
    let (status, crons) = api_call(port, "GET", "/api/crons", Some(&admin_token), None);
    assert_eq!(status, 200);
    let cleanup_cron = crons
        .as_array()
        .expect("cron list")
        .iter()
        .find(|cron| cron["name"] == json!("otp.cleanup"))
        .expect("otp.cleanup cron");
    let cron_id = cleanup_cron["id"].as_str().unwrap().to_string();

    let (status, run) = api_call(
        port,
        "POST",
        &format!("/api/crons/{cron_id}/run"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 202, "cron run failed: {run}");
    let job_id = run["jobId"].as_str().expect("jobId").to_string();

    let mut job = Value::Null;
    assert!(
        wait_until(Duration::from_secs(15), || {
            let (status, current) = api_call(
                port,
                "GET",
                &format!("/api/jobs/{job_id}"),
                Some(&admin_token),
                None,
            );
            if status == 200 {
                job = current.clone();
                current["status"] == json!("succeeded")
            } else {
                false
            }
        }),
        "cron job did not succeed; last job: {job}\n{}",
        server.log_tail()
    );
    assert_eq!(job["status"], json!("succeeded"), "job: {job}");
    assert_eq!(job["kind"], json!("otp.cleanup"));

    let (status, jobs) = api_call(
        port,
        "GET",
        "/api/jobs?status=succeeded&kind=otp.cleanup&per_page=5",
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(jobs["perPage"], json!(5));
    assert!(
        jobs["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == json!(job_id))
    );

    // ── Manual backup via pg_dump, download, and delete ──────────────────────
    let (status, backup_create) = api_call(
        port,
        "POST",
        "/api/backups",
        Some(&admin_token),
        Some(&json!({})),
    );
    assert_eq!(status, 202, "backup create failed: {backup_create}");
    let backup_id = backup_create["backup"]["id"]
        .as_str()
        .expect("backup id")
        .to_string();

    let mut backup_item = Value::Null;
    assert!(
        wait_until(Duration::from_secs(30), || {
            let (status, list) = api_call(port, "GET", "/api/backups", Some(&admin_token), None);
            if status != 200 {
                return false;
            }
            if let Some(item) = list["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == json!(backup_id))
            {
                backup_item = item.clone();
                item["status"] == json!("completed") || item["status"] == json!("failed")
            } else {
                false
            }
        }),
        "backup job did not finish; last backup: {backup_item}\n{}",
        server.log_tail()
    );
    assert_eq!(
        backup_item["status"],
        json!("completed"),
        "backup failed: {backup_item}"
    );
    assert_eq!(backup_item["storageBackend"], json!("local"));
    assert!(backup_item["sizeBytes"].as_i64().unwrap() > 0);
    let backup_filename = backup_item["filename"].as_str().unwrap().to_string();
    let backup_path = server.backups_dir.join(&backup_filename);
    assert!(
        backup_path.exists(),
        "backup file missing from disk at {}",
        backup_path.display()
    );

    let auth_header = format!("Bearer {admin_token}");
    let download = http_request(
        port,
        "GET",
        &format!("/api/backups/{backup_id}/download"),
        &[("Authorization", &auth_header)],
        None,
    )
    .expect("backup download");
    assert_eq!(download.status, 200);
    assert!(
        download.body.starts_with(b"PGDMP"),
        "download does not look like a custom-format pg_dump"
    );
    assert!(
        download
            .headers
            .get("content-disposition")
            .unwrap()
            .contains(backup_filename.as_str())
    );

    let (status, _) = api_call(
        port,
        "DELETE",
        &format!("/api/backups/{backup_id}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 204);
    let gone_download = http_request(
        port,
        "GET",
        &format!("/api/backups/{backup_id}/download"),
        &[("Authorization", &auth_header)],
        None,
    )
    .unwrap();
    assert_eq!(gone_download.status, 404);
    assert!(
        !backup_path.exists(),
        "deleting the backup left its file on disk at {}",
        backup_path.display()
    );
}
