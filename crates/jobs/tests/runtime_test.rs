//! Integration tests for the job runtime loop: scheduler dispatch, worker
//! retries, lease heartbeats, and graceful cancellation.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use crabbase_jobs::{
    DatabaseParts, Job, JobContext, JobError, JobHandler, JobRepository, NewJob, Registry, Worker,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, postgres::PgConnectOptions};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct TestDb {
    pool: PgPool,
    schema: String,
    db_url: String,
}

impl TestDb {
    async fn new(prefix: &str) -> Self {
        let db_url = std::env::var("TEST_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());
        let schema = format!("{prefix}_{}", Uuid::new_v4().simple());
        let init = PgPoolOptions::new()
            .max_connections(1)
            .connect(&db_url)
            .await
            .expect("connect to postgres");
        sqlx::query(&format!("CREATE SCHEMA \"{schema}\""))
            .execute(&init)
            .await
            .expect("create schema");
        init.close().await;

        let mut options: PgConnectOptions = db_url.parse().expect("parse db url");
        options = options.options([("search_path", schema.as_str())]);
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .expect("connect scoped pool");
        sqlx::migrate!("../../migrations")
            .run(&pool)
            .await
            .expect("run migrations");

        Self {
            pool,
            schema,
            db_url,
        }
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let db_url = self.db_url.clone();
        let schema = self.schema.clone();
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                if let Ok(pool) = PgPoolOptions::new()
                    .max_connections(1)
                    .connect(&db_url)
                    .await
                {
                    let _ = sqlx::query(&format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE"))
                        .execute(&pool)
                        .await;
                    pool.close().await;
                }
            });
        })
        .join();
    }
}

fn test_database_parts() -> DatabaseParts {
    let db_url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());
    let rest = db_url
        .strip_prefix("postgres://")
        .or_else(|| db_url.strip_prefix("postgresql://"))
        .unwrap_or(&db_url);
    let (creds, hostpart) = rest.split_once('@').unwrap_or(("postgres:postgres", rest));
    let (user, password) = creds.split_once(':').unwrap_or((creds, ""));
    let (hostport, database) = hostpart.split_once('/').unwrap_or((hostpart, "crabbase"));
    let (host, port) = hostport.rsplit_once(':').unwrap_or((hostpart, "5432"));
    DatabaseParts {
        host: host.to_string(),
        port: port.parse().unwrap_or(5432),
        user: user.to_string(),
        password: password.to_string(),
        database: database.split('?').next().unwrap_or(database).to_string(),
        logs: None,
    }
}

fn job_context(pool: PgPool) -> JobContext {
    JobContext {
        pool,
        database: test_database_parts(),
        realtime_retention_days: 3,
    }
}

async fn wait_for<F, Fut>(timeout: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if check().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn runtime_scheduler_dispatches_due_cron_and_worker_runs_it() {
    let db = TestDb::new("jobs_runtime_cron").await;
    let pool = db.pool.clone();

    sqlx::query(
        "INSERT INTO _otps (collection_ref, otp_hash, sent_to, valid_for, created)
         VALUES ('users', 'expired-hash', 'user@example.com', 300, now() - interval '1 hour')",
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO _settings (name, value) VALUES ('jobs', $1)
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(
        json!({
            "enabled": true,
            "worker": true,
            "scheduler": true,
            "tickSeconds": 1,
            "leaseSeconds": 30,
            "concurrency": 1
        })
        .to_string(),
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "UPDATE _crons
         SET enabled = TRUE, next_run = now() - interval '1 minute'
         WHERE name = 'otp.cleanup'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let runtime = crabbase_jobs::start(pool.clone(), test_database_parts(), 3)
        .await
        .expect("start job runtime");

    let succeeded = wait_for(Duration::from_secs(10), || {
        let pool = pool.clone();
        async move {
            let row: Option<(String, Option<Value>, Option<String>)> = sqlx::query_as(
                "SELECT status, result, last_error FROM _jobs
                 WHERE kind = 'otp.cleanup'
                 ORDER BY created DESC LIMIT 1",
            )
            .fetch_optional(&pool)
            .await
            .unwrap();
            matches!(row, Some((status, Some(result), None)) if status == "succeeded" && result["deleted"] == json!(1))
        }
    })
    .await;
    assert!(succeeded, "scheduled otp.cleanup job did not succeed");

    let (last_status, last_run): (Option<String>, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT last_status, last_run FROM _crons WHERE name = 'otp.cleanup'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(last_status.as_deref(), Some("succeeded"));
    assert!(last_run.is_some(), "cron last_run was not updated");

    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM _otps")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0, "expired OTP should be cleaned up");

    runtime.shutdown().await;
}

struct FlakyHandler {
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl JobHandler for FlakyHandler {
    fn kind(&self) -> &'static str {
        "test.flaky"
    }

    async fn run(&self, _ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == 1 {
            Err(JobError::Retryable("temporary failure".to_string()))
        } else {
            Ok(json!({ "call": call }))
        }
    }
}

#[tokio::test]
async fn worker_retries_retryable_failure_then_succeeds() {
    let db = TestDb::new("jobs_runtime_retry").await;
    let pool = db.pool.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let registry = Arc::new(Registry::new(vec![Arc::new(FlakyHandler {
        calls: calls.clone(),
    })]));
    let repo = JobRepository::new(pool.clone());
    let worker = Worker::new(
        repo.clone(),
        registry,
        job_context(pool.clone()),
        "test-worker".to_string(),
        Duration::from_secs(30),
    );
    let cancel = CancellationToken::new();
    let handle = tokio::spawn(worker.run(cancel.clone()));

    let job = repo
        .enqueue(NewJob {
            kind: "test.flaky".to_string(),
            max_attempts: 2,
            ..NewJob::new("test.flaky")
        })
        .await
        .unwrap()
        .expect("job enqueued");

    let failed_once = wait_for(Duration::from_secs(5), || {
        let repo = repo.clone();
        async move {
            matches!(
                repo.get(job.id).await.unwrap(),
                Some(Job {
                    attempts: 1,
                    ref status,
                    ref last_error,
                    ..
                }) if status == "queued" && last_error.as_deref() == Some("retryable: temporary failure")
            )
        }
    })
    .await;
    assert!(failed_once, "first attempt should requeue with backoff");

    let after_first = repo.get(job.id).await.unwrap().unwrap();
    assert!(
        after_first.run_at > chrono::Utc::now(),
        "retryable failure must schedule a backoff run_at"
    );

    // Make the retry due now instead of waiting 30 seconds for backoff.
    sqlx::query("UPDATE _jobs SET run_at = now() WHERE id = $1")
        .bind(job.id)
        .execute(&pool)
        .await
        .unwrap();

    let succeeded = wait_for(Duration::from_secs(6), || {
        let repo = repo.clone();
        async move {
            matches!(
                repo.get(job.id).await.unwrap(),
                Some(Job { ref status, .. }) if status == "succeeded"
            )
        }
    })
    .await;
    assert!(succeeded, "second attempt should succeed");

    let finished = repo.get(job.id).await.unwrap().unwrap();
    assert_eq!(finished.attempts, 2);
    assert_eq!(finished.result, Some(json!({ "call": 2 })));
    assert_eq!(finished.last_error, None);
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    cancel.cancel();
    let _ = handle.await;
}

struct SlowHandler {
    started: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl JobHandler for SlowHandler {
    fn kind(&self) -> &'static str {
        "test.slow"
    }

    async fn run(&self, _ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        self.started.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(2600)).await;
        Ok(json!({ "done": true }))
    }
}

#[tokio::test]
async fn worker_renews_lease_while_job_runs() {
    let db = TestDb::new("jobs_runtime_heartbeat").await;
    let pool = db.pool.clone();
    let started = Arc::new(AtomicBool::new(false));
    let registry = Arc::new(Registry::new(vec![Arc::new(SlowHandler {
        started: started.clone(),
    })]));
    let repo = JobRepository::new(pool.clone());
    let worker = Worker::new(
        repo.clone(),
        registry,
        job_context(pool.clone()),
        "lease-worker".to_string(),
        Duration::from_secs(2),
    );
    let cancel = CancellationToken::new();
    let handle = tokio::spawn(worker.run(cancel.clone()));

    let job = repo
        .enqueue(NewJob::new("test.slow"))
        .await
        .unwrap()
        .expect("job enqueued");

    let running = wait_for(Duration::from_secs(5), || {
        let repo = repo.clone();
        let started = started.clone();
        async move {
            started.load(Ordering::SeqCst)
                && matches!(
                    repo.get(job.id).await.unwrap(),
                    Some(Job { ref status, .. }) if status == "running"
                )
        }
    })
    .await;
    assert!(running, "job should be running");

    let initial_locked_until = repo
        .get(job.id)
        .await
        .unwrap()
        .unwrap()
        .locked_until
        .expect("running job has a lease");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let renewed = repo.get(job.id).await.unwrap().unwrap();
    assert_eq!(renewed.status, "running");
    let renewed_locked_until = renewed.locked_until.expect("lease still present");
    assert!(
        renewed_locked_until > initial_locked_until,
        "heartbeat must extend locked_until ({renewed_locked_until} <= {initial_locked_until})"
    );

    let succeeded = wait_for(Duration::from_secs(5), || {
        let repo = repo.clone();
        async move {
            matches!(
                repo.get(job.id).await.unwrap(),
                Some(Job { ref status, .. }) if status == "succeeded"
            )
        }
    })
    .await;
    assert!(succeeded, "slow job should finish successfully");

    cancel.cancel();
    let _ = handle.await;
}

struct BlockingHandler {
    started: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl JobHandler for BlockingHandler {
    fn kind(&self) -> &'static str {
        "test.cancel"
    }

    async fn run(&self, _ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        self.started.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(60)).await;
        Ok(json!({ "done": true }))
    }
}

#[tokio::test]
async fn worker_shutdown_cancels_running_job_and_requeues_it() {
    let db = TestDb::new("jobs_runtime_cancel").await;
    let pool = db.pool.clone();
    let started = Arc::new(AtomicBool::new(false));
    let registry = Arc::new(Registry::new(vec![Arc::new(BlockingHandler {
        started: started.clone(),
    })]));
    let repo = JobRepository::new(pool.clone());
    let worker = Worker::new(
        repo.clone(),
        registry,
        job_context(pool.clone()),
        "cancel-worker".to_string(),
        Duration::from_secs(30),
    );
    let cancel = CancellationToken::new();
    let handle = tokio::spawn(worker.run(cancel.clone()));

    let job = repo
        .enqueue(NewJob::new("test.cancel"))
        .await
        .unwrap()
        .expect("job enqueued");

    let running = wait_for(Duration::from_secs(5), || {
        let started = started.clone();
        async move { started.load(Ordering::SeqCst) }
    })
    .await;
    assert!(running, "job never started");

    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("worker should stop promptly on cancel")
        .expect("worker task panicked");

    let after = repo.get(job.id).await.unwrap().unwrap();
    assert_eq!(after.status, "queued");
    assert_eq!(after.attempts, 1);
    assert_eq!(after.last_error.as_deref(), Some("cancelled by shutdown"));
    assert!(after.locked_by.is_none());
    assert!(after.locked_until.is_none());
    assert!(
        after.run_at > chrono::Utc::now(),
        "cancelled job should be requeued with retry backoff"
    );
}
