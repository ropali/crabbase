//! S3 backup integration tests against the local floci AWS emulator.
//!
//! These cover the real S3 upload/download/delete path for backups plus the
//! retention prune handler. They use the local floci endpoint
//! (`http://127.0.0.1:4566` by default, override with
//! `CRABBASE_TEST_S3_ENDPOINT`) and skip cleanly when it is not running, so
//! CI environments without the emulator still pass.

mod common;

use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::PathBuf,
    time::Duration,
};

use axum::http::{StatusCode, header};
use common::{TestApp, expect, insert_superuser, login};
use crabbase_jobs::handlers::backup::{BackupCreateHandler, BackupPruneHandler};
use crabbase_jobs::{DatabaseParts, Job, JobContext, JobHandler};
use http_body_util::BodyExt;
use serde_json::json;

fn test_db_url() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string())
}

fn test_database_parts() -> DatabaseParts {
    let url = test_db_url();
    let rest = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))
        .unwrap_or(&url);
    let (creds, hostpart) = rest.split_once('@').unwrap_or(("postgres:postgres", rest));
    let (user, password) = creds.split_once(':').unwrap_or((creds, ""));
    let (hostport, database) = hostpart.split_once('/').unwrap_or((hostpart, "crabbase"));
    let (host, port) = hostport.rsplit_once(':').unwrap_or((hostport, "5432"));
    DatabaseParts {
        host: host.to_string(),
        port: port.parse().unwrap_or(5432),
        user: user.to_string(),
        password: password.to_string(),
        database: database.split('?').next().unwrap_or(database).to_string(),
        logs: None,
    }
}

fn s3_endpoint() -> Option<String> {
    let endpoint = std::env::var("CRABBASE_TEST_S3_ENDPOINT")
        .or_else(|_| std::env::var("S3_ENDPOINT"))
        .unwrap_or_else(|_| "http://127.0.0.1:4566".to_string());
    let authority = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .unwrap_or(&endpoint);
    let reachable = authority
        .to_socket_addrs()
        .ok()?
        .any(|socket| TcpStream::connect_timeout(&socket, Duration::from_millis(500)).is_ok());
    if reachable {
        return Some(endpoint);
    }
    let required = std::env::var("CRABBASE_TEST_S3_REQUIRED")
        .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    if required {
        panic!("S3/floci endpoint {endpoint} is required but not reachable");
    }
    None
}

fn parse_endpoint(endpoint: &str) -> (String, u16) {
    let authority = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .unwrap_or(endpoint);
    let (host, port) = authority.rsplit_once(':').unwrap_or((authority, "80"));
    (host.to_string(), port.parse().unwrap_or(80))
}

struct S3Client {
    endpoint: String,
    host: String,
    port: u16,
    bucket: String,
}

impl S3Client {
    fn new(endpoint: String, bucket: String) -> Self {
        let (host, port) = parse_endpoint(&endpoint);
        Self {
            endpoint,
            host,
            port,
            bucket,
        }
    }

    fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> std::io::Result<(u16, Vec<u8>)> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;

        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n",
            self.host, self.port
        );
        let body = body.unwrap_or(&[]);
        if body.is_empty() {
            request.push_str("Content-Length: 0\r\n");
        } else {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes())?;
        stream.write_all(body)?;
        stream.flush()?;

        let mut raw = Vec::new();
        stream.read_to_end(&mut raw)?;
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no headers"))?;
        let headers = String::from_utf8_lossy(&raw[..split]).to_string();
        let status = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no status"))?;
        let chunked = headers
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked");
        let body = if chunked {
            decode_chunked(&raw[split + 4..])?
        } else {
            raw[split + 4..].to_vec()
        };
        Ok((status, body))
    }

    fn create_bucket(&self) -> std::io::Result<u16> {
        Ok(self.raw("PUT", &format!("/{}", self.bucket), Some(&[]))?.0)
    }

    fn put(&self, key: &str, data: &[u8]) -> std::io::Result<u16> {
        Ok(self
            .raw("PUT", &format!("/{}/{}", self.bucket, key), Some(data))?
            .0)
    }

    fn get(&self, key: &str) -> std::io::Result<(u16, Vec<u8>)> {
        self.raw("GET", &format!("/{}/{}", self.bucket, key), None)
    }

    fn delete(&self, key: &str) -> std::io::Result<u16> {
        Ok(self
            .raw("DELETE", &format!("/{}/{}", self.bucket, key), None)?
            .0)
    }

    fn delete_bucket(&self) -> std::io::Result<u16> {
        Ok(self.raw("DELETE", &format!("/{}", self.bucket), None)?.0)
    }
}

fn decode_chunked(mut data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk"))?;
        let size_line = String::from_utf8_lossy(&data[..line_end]);
        let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short chunk",
            ));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

fn unique_bucket() -> String {
    format!("crabbase-backup-{}", uuid::Uuid::new_v4().simple())
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("crabbase-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn write_fake_pg_dump(dir: &PathBuf) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join("fake_pg_dump");
    std::fs::write(
        &path,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'pg_dump (PostgreSQL) 16.0'; exit 0; fi\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do case \"$1\" in --file) shift; out=\"$1\" ;; esac; shift; done\nprintf 'fake-s3-backup-dump' > \"$out\"\n",
    )
    .unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

async fn configure_s3(
    app: &TestApp,
    admin: &str,
    endpoint: &str,
    bucket: &str,
    dir: &PathBuf,
    pg_dump: &str,
) {
    let res = app
        .post_json(
            "/api/settings/storage",
            json!({
                "storageType": "s3",
                "local": { "basePath": dir.join("local-uploads").to_string_lossy() },
                "s3": {
                    "bucket": bucket,
                    "region": "us-east-1",
                    "accessKey": "test-access-key",
                    "secret": "test-secret-key",
                    "endpoint": endpoint,
                    "forcePathStyle": true
                }
            }),
            Some(admin),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app
        .post_json(
            "/api/settings/backups",
            json!({
                "enabled": true,
                "dir": dir.to_string_lossy(),
                "storageType": "s3",
                "pgDumpPath": pg_dump,
                "retentionDays": 14,
                "maxConcurrent": 1,
                "dumpSchema": false,
                "schema": "crabbase"
            }),
            Some(admin),
        )
        .await;
    expect(res, StatusCode::OK).await;
}

#[cfg(unix)]
#[tokio::test]
async fn s3_backup_upload_download_delete_roundtrip() {
    let Some(endpoint) = s3_endpoint() else {
        eprintln!("skipping S3 backup test: floci/S3 endpoint is not reachable");
        return;
    };

    let app = TestApp::new("backup_s3_flow").await;
    insert_superuser(&app.db.pool, "admin@example.com", "secret123").await;
    let token = login(&app, "_superusers", "admin@example.com", "secret123").await;

    let bucket = unique_bucket();
    let s3 = S3Client::new(endpoint.clone(), bucket.clone());
    assert_eq!(s3.create_bucket().expect("create bucket"), 200);

    let dir = temp_dir("backup-s3-flow");
    let script = write_fake_pg_dump(&dir);
    configure_s3(
        &app,
        &token,
        &endpoint,
        &bucket,
        &dir,
        script.to_str().unwrap(),
    )
    .await;

    let res = app.post_json("/api/backups", json!({}), Some(&token)).await;
    let body = expect(res, StatusCode::ACCEPTED).await;
    let backup_id = body["backup"]["id"].as_str().unwrap().to_string();
    let job_id = body["jobId"].as_str().unwrap().to_string();
    let filename = body["backup"]["filename"].as_str().unwrap().to_string();

    let job: Job = sqlx::query_as("SELECT * FROM _jobs WHERE id = $1")
        .bind(uuid::Uuid::parse_str(&job_id).unwrap())
        .fetch_one(&app.db.pool)
        .await
        .unwrap();
    let ctx = JobContext {
        pool: app.db.pool.clone(),
        database: test_database_parts(),
        realtime_retention_days: 3,
    };

    let result = BackupCreateHandler
        .run(&ctx, &job)
        .await
        .expect("backup create handler succeeds");
    assert_eq!(result["backupId"], json!(backup_id));

    let saved: (String, String, Option<i64>) =
        sqlx::query_as("SELECT status, storage_backend, size_bytes FROM _backups WHERE id = $1")
            .bind(uuid::Uuid::parse_str(&backup_id).unwrap())
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(saved.0, "completed");
    assert_eq!(saved.1, "s3");
    assert_eq!(saved.2, Some(19));

    let key = format!("backups/{filename}");
    let (status, object_bytes) = s3.get(&key).expect("read uploaded object");
    assert_eq!(status, 200, "object was not uploaded to S3");
    assert_eq!(object_bytes, b"fake-s3-backup-dump");

    // API download streams the object back from S3.
    let res = app
        .get_auth(&format!("/api/backups/{backup_id}/download"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains(&filename),
        true
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), b"fake-s3-backup-dump");

    // Deleting the backup removes the catalog row, local file, and S3 object.
    let res = app
        .delete_auth(&format!("/api/backups/{backup_id}"), &token)
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let (status, _) = s3.get(&key).expect("query deleted object");
    assert_ne!(status, 200, "S3 object survived backup delete");
    assert!(!dir.join(&filename).exists());

    let _ = s3.delete_bucket();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn s3_backup_prune_removes_old_objects_and_keeps_newest_completed() {
    let Some(endpoint) = s3_endpoint() else {
        eprintln!("skipping S3 backup prune test: floci/S3 endpoint is not reachable");
        return;
    };

    let app = TestApp::new("backup_s3_prune").await;
    insert_superuser(&app.db.pool, "admin@example.com", "secret123").await;
    let token = login(&app, "_superusers", "admin@example.com", "secret123").await;

    let bucket = unique_bucket();
    let s3 = S3Client::new(endpoint.clone(), bucket.clone());
    assert_eq!(s3.create_bucket().expect("create bucket"), 200);

    let dir = temp_dir("backup-s3-prune");
    configure_s3(&app, &token, &endpoint, &bucket, &dir, "pg_dump").await;

    sqlx::query(
        "INSERT INTO _backups (filename, status, storage_backend, triggered_by, created)
         VALUES
             ('old.dump',    'completed', 's3', 'scheduled', now() - interval '40 days'),
             ('newest.dump', 'completed', 's3', 'scheduled', now() - interval '20 days'),
             ('failed.dump', 'failed',    's3', 'scheduled', now() - interval '40 days')",
    )
    .execute(&app.db.pool)
    .await
    .unwrap();

    for (name, body) in [
        ("backups/old.dump", b"old".as_slice()),
        ("backups/newest.dump", b"newest".as_slice()),
        ("backups/failed.dump", b"failed".as_slice()),
    ] {
        assert_eq!(s3.put(name, body).expect("seed S3 object"), 200);
    }

    let job = Job {
        id: uuid::Uuid::new_v4(),
        kind: "backups.prune".to_string(),
        payload: json!({ "keepDays": 14 }),
        status: "running".to_string(),
        priority: 0,
        run_at: chrono::Utc::now(),
        attempts: 0,
        max_attempts: 3,
        locked_by: None,
        locked_until: None,
        last_error: None,
        result: None,
        dedupe_key: None,
        cron_id: None,
        created: chrono::Utc::now(),
        started: Some(chrono::Utc::now()),
        finished: None,
    };
    let ctx = JobContext {
        pool: app.db.pool.clone(),
        database: test_database_parts(),
        realtime_retention_days: 3,
    };

    let result = BackupPruneHandler
        .run(&ctx, &job)
        .await
        .expect("prune handler succeeds");
    assert_eq!(result["keepDays"], 14);
    assert_eq!(result["removed"], 1);
    assert_eq!(result["filenames"], json!(["old.dump"]));

    let remaining: Vec<String> =
        sqlx::query_scalar("SELECT filename FROM _backups ORDER BY filename")
            .fetch_all(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(
        remaining,
        vec!["failed.dump".to_string(), "newest.dump".to_string()]
    );

    let (status, _) = s3.get("backups/old.dump").expect("check old object");
    assert_ne!(status, 200, "old S3 backup object was not deleted");
    let (status, body) = s3.get("backups/newest.dump").expect("check newest object");
    assert_eq!(status, 200);
    assert_eq!(body, b"newest");
    let (status, _) = s3.get("backups/failed.dump").expect("check failed object");
    assert_eq!(
        status, 200,
        "non-completed backup object must not be pruned"
    );

    let _ = s3.delete("backups/newest.dump");
    let _ = s3.delete("backups/failed.dump");
    let _ = s3.delete_bucket();
    let _ = std::fs::remove_dir_all(&dir);
}
