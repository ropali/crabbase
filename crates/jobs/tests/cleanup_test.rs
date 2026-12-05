use chrono::Utc;
use crabbase_jobs::handlers::cleanup::OtpCleanupHandler;
use crabbase_jobs::{DatabaseParts, Job, JobContext, JobHandler};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, postgres::PgConnectOptions};
use uuid::Uuid;

async fn test_pool(schema: &str) -> PgPool {
    let db_url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());

    let init = PgPoolOptions::new()
        .max_connections(1)
        .connect(&db_url)
        .await
        .expect("connect to postgres");

    let schema = format!("{schema}_{}", Uuid::new_v4().simple());
    let ident = format!("\"{schema}\"");
    sqlx::query(&format!("CREATE SCHEMA {ident}"))
        .execute(&init)
        .await
        .expect("create schema");
    init.close().await;

    let mut options: PgConnectOptions = db_url.parse().unwrap();
    options = options.options([("search_path", schema.as_str())]);

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("connect scoped pool");

    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("run migrations");

    pool
}

fn job_context(pool: PgPool) -> JobContext {
    JobContext {
        pool,
        database: DatabaseParts {
            host: "localhost".to_string(),
            port: 5432,
            user: "postgres".to_string(),
            password: "postgres".to_string(),
            database: "crabbase".to_string(),
            logs: None,
        },
    }
}

fn dummy_job() -> Job {
    let now = Utc::now();

    Job {
        id: Uuid::new_v4(),
        kind: "otp.cleanup".to_string(),
        payload: serde_json::json!({}),
        status: "running".to_string(),
        priority: 0,
        run_at: now,
        attempts: 0,
        max_attempts: 3,
        locked_by: None,
        locked_until: None,
        last_error: None,
        result: None,
        dedupe_key: None,
        cron_id: None,
        created: now,
        started: Some(now),
        finished: None,
    }
}

#[tokio::test]
async fn otp_cleanup_purges_expired_rows_and_keeps_valid_tokens() {
    let pool = test_pool("cleanup_handler").await;

    sqlx::query(
        "INSERT INTO _otps (collection_ref, otp_hash, sent_to, valid_for, created)
         VALUES ('col', 'expired-otp', 'user@example.com', 300, now() - interval '1 hour'),
                ('col', 'fresh-otp',   'user@example.com', 300, now())",
    )
    .execute(&pool)
    .await
    .unwrap();

    let expired_leaf = Uuid::new_v4();
    let expired_parent = Uuid::new_v4();
    let live_child = Uuid::new_v4();
    let live_leaf = Uuid::new_v4();
    let family = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO _refresh_tokens
             (id, family_id, collection_ref, record_ref, token_hash, expires_at)
         VALUES ($1, $3, 'col', 'rec', 'expired-leaf',   now() - interval '1 hour'),
                ($2, $3, 'col', 'rec', 'expired-parent', now() - interval '1 hour'),
                ($4, $3, 'col', 'rec', 'live-leaf',      now() + interval '7 days')",
    )
    .bind(expired_leaf)
    .bind(expired_parent)
    .bind(family)
    .bind(live_leaf)
    .execute(&pool)
    .await
    .unwrap();

    // The still-valid token was issued by rotating the expired parent.
    sqlx::query(
        "INSERT INTO _refresh_tokens
             (id, family_id, collection_ref, record_ref, token_hash, parent_id, used, expires_at)
         VALUES ($1, $2, 'col', 'rec', 'live-child', $3, TRUE, now() + interval '7 days')",
    )
    .bind(live_child)
    .bind(family)
    .bind(expired_parent)
    .execute(&pool)
    .await
    .unwrap();

    let result = OtpCleanupHandler
        .run(&job_context(pool.clone()), &dummy_job())
        .await
        .expect("cleanup handler succeeds");

    assert_eq!(result["deleted"], 1, "only the expired OTP is deleted");
    assert_eq!(
        result["refreshTokensDeleted"], 1,
        "only the expired leaf token is deleted"
    );

    let otp_count: i64 = sqlx::query_scalar("SELECT count(*) FROM _otps")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(otp_count, 1, "the fresh OTP survives");

    let tokens: Vec<(String,)> =
        sqlx::query_as("SELECT token_hash FROM _refresh_tokens ORDER BY token_hash")
            .fetch_all(&pool)
            .await
            .unwrap();
    let tokens: Vec<String> = tokens.into_iter().map(|(hash,)| hash).collect();

    assert_eq!(
        tokens,
        vec![
            "expired-parent".to_string(),
            "live-child".to_string(),
            "live-leaf".to_string(),
        ],
        "an expired ancestor must not cascade into a live token"
    );
}
