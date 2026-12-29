//! Shared test helpers for the realtime integration tests.

#![allow(dead_code)]

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use crabbase_auth::auth::{TokenParams, TokenType, create_token};
use crabbase_core::models::{
    Column, CreateCollectionRequest, CreateRecordRequest, DataTypes, UpdateRecordRequest,
};
use crabbase_core::rules::compiler::SqlContext;
use crabbase_db::repositories::collections::CollectionRepository;
use crabbase_db::repositories::records::RecordsRepository;
use crabbase_realtime::outbox::{RealtimeSink, row_to_event};
use crabbase_realtime::{RealtimeConfig, RealtimeState};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Pool, Postgres, postgres::PgPoolOptions};
use tower::ServiceExt;

/// Schema-isolated test database. The schema is dropped on drop.
pub struct TestDb {
    pub pool: Pool<Postgres>,
    pub schema: String,
    db_url: String,
}

impl TestDb {
    pub async fn new(prefix: &str) -> Self {
        let db_url = std::env::var("TEST_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());

        let schema = format!("{}_{}", prefix, uuid::Uuid::new_v4().simple());
        let root_pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(&db_url)
            .await
            .expect("connect to postgres");

        let ident = format!("\"{}\"", schema);
        sqlx::query(&format!("CREATE SCHEMA {}", ident))
            .execute(&root_pool)
            .await
            .expect("create test schema");
        root_pool.close().await;

        let mut opts: sqlx::postgres::PgConnectOptions = db_url.parse().expect("parse db url");
        opts = opts.options([("search_path", schema.as_str())]);

        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await
            .expect("connect test pool");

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
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                let Ok(pool) = PgPoolOptions::new()
                    .max_connections(1)
                    .connect(&db_url)
                    .await
                else {
                    return;
                };
                let ident = format!("\"{}\"", schema);
                let _ = sqlx::query(&format!("DROP SCHEMA IF EXISTS {} CASCADE", ident))
                    .execute(&pool)
                    .await;
                pool.close().await;
            });
        })
        .join();
    }
}

pub fn text_col(name: &str) -> Column {
    Column {
        name: name.to_string(),
        data_type: DataTypes::PlainText,
        ..Default::default()
    }
}

pub fn hidden_text_col(name: &str) -> Column {
    Column {
        name: name.to_string(),
        data_type: DataTypes::PlainText,
        hidden: true,
        ..Default::default()
    }
}

/// Create a base collection with public list/view rules unless overridden.
pub async fn create_collection(
    pool: &PgPool,
    name: &str,
    columns: Vec<Column>,
    public: bool,
) -> crabbase_core::models::Collection {
    let rule = public.then(String::new);
    CollectionRepository::new(pool.clone())
        .create(CreateCollectionRequest {
            name: name.to_string(),
            collection_type: None,
            columns,
            list_rule: rule.clone(),
            view_rule: rule.clone(),
            create_rule: rule.clone(),
            update_rule: rule.clone(),
            delete_rule: rule,
        })
        .await
        .expect("create collection")
}

pub fn sink() -> RealtimeSink {
    RealtimeSink::new(true)
}

pub async fn create_auth_collection(
    pool: &PgPool,
    name: &str,
    public: bool,
) -> crabbase_core::models::Collection {
    let rule = public.then(String::new);
    CollectionRepository::new(pool.clone())
        .create(CreateCollectionRequest {
            name: name.to_string(),
            collection_type: Some("auth".to_string()),
            columns: vec![text_col("name")],
            list_rule: rule.clone(),
            view_rule: rule.clone(),
            create_rule: rule.clone(),
            update_rule: rule.clone(),
            delete_rule: rule,
        })
        .await
        .expect("create auth collection")
}

pub async fn create_record(
    pool: &PgPool,
    collection: &str,
    data: Value,
) -> crabbase_core::models::Record {
    let data = data.as_object().cloned().expect("object data");
    RecordsRepository::new(pool.clone())
        .with_realtime(sink())
        .create_record(
            collection.to_string(),
            CreateRecordRequest { data },
            SqlContext::admin(),
        )
        .await
        .expect("create record")
}

pub async fn update_record(
    pool: &PgPool,
    collection: &str,
    id: &str,
    data: Value,
) -> crabbase_core::models::Record {
    let data = data.as_object().cloned().expect("object data");
    RecordsRepository::new(pool.clone())
        .with_realtime(sink())
        .update_record(
            collection,
            id,
            UpdateRecordRequest { data },
            &SqlContext::admin(),
        )
        .await
        .expect("update record")
}

pub async fn delete_record(pool: &PgPool, collection: &str, id: &str) {
    RecordsRepository::new(pool.clone())
        .with_realtime(sink())
        .delete_record(collection, id, &SqlContext::admin())
        .await
        .expect("delete record");
}

pub fn test_config() -> RealtimeConfig {
    RealtimeConfig {
        heartbeat_secs: 15,
        max_queue_depth: 8,
        max_connections: 100,
        broadcast_capacity: 64,
        retention_days: 3,
    }
}

pub fn test_state(pool: PgPool, config: RealtimeConfig) -> RealtimeState {
    let hub = crabbase_realtime::hub::Hub::new(config.hub_config());
    RealtimeState {
        db: pool,
        hub,
        config,
    }
}

pub fn test_router(state: RealtimeState) -> Router {
    crabbase_realtime::routes(state)
}

pub async fn insert_superuser_token(pool: &PgPool) -> String {
    let token_key = format!("tk_{}", uuid::Uuid::new_v4().simple());
    let id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO _superusers (email, password, token_key, verified)
         VALUES ('admin@realtime.test', 'x', $1, TRUE)
         RETURNING id",
    )
    .bind(&token_key)
    .fetch_one(pool)
    .await
    .expect("insert superuser");

    let collection = CollectionRepository::new(pool.clone())
        .get_by_name("_superusers")
        .await
        .expect("get superuser collection");
    let secret = collection
        .options
        .auth_token
        .as_ref()
        .and_then(|t| t.get("secret"))
        .and_then(Value::as_str)
        .expect("auth token secret");
    let signing = format!("{}-{}", secret, token_key);

    create_token(TokenParams {
        user_id: &id.to_string(),
        collection_id: &collection.id,
        collection_name: "_superusers",
        secret: &signing,
        token_type: TokenType::Auth,
        duration: Some(3600),
        jti: None,
        family_id: None,
    })
    .expect("create token")
}

pub async fn open_sse(
    router: &Router,
    uri: &str,
    token: Option<&str>,
    last_event_id: Option<&str>,
) -> Response<Body> {
    let mut builder = Request::builder().method("GET").uri(uri);
    if let Some(token) = token {
        builder = builder.header("Authorization", format!("Bearer {token}"));
    }
    if let Some(id) = last_event_id {
        builder = builder.header("Last-Event-ID", id);
    }
    let request = builder.body(Body::empty()).expect("build request");
    router
        .clone()
        .oneshot(request)
        .await
        .expect("router oneshot")
}

pub async fn json_body(res: Response<Body>) -> (StatusCode, Value) {
    let status = res.status();
    let bytes = res
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SseFrame {
    pub event: String,
    pub id: Option<String>,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SseItem {
    pub frame: Option<SseFrame>,
    pub comment: Option<String>,
}

pub struct SseStream {
    body: Body,
    buf: String,
}

impl SseStream {
    pub fn new(res: Response<Body>) -> Self {
        Self {
            body: res.into_body(),
            buf: String::new(),
        }
    }

    /// Return the next parsed SSE item: either a frame or a comment/keepalive.
    pub async fn next_item(&mut self, timeout: Duration) -> Option<SseItem> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(idx) = self.buf.find("\n\n") {
                let raw = self.buf[..idx].to_string();
                self.buf.drain(..idx + 2);
                if let Some(frame) = parse_frame(&raw) {
                    return Some(SseItem {
                        frame: Some(frame),
                        comment: None,
                    });
                }
                let comment = raw
                    .lines()
                    .find_map(|line| line.strip_prefix(':').map(|c| c.trim().to_string()));
                if let Some(comment) = comment {
                    return Some(SseItem {
                        frame: None,
                        comment: Some(comment),
                    });
                }
                continue;
            }

            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }

            match tokio::time::timeout(remaining, self.body.frame()).await {
                Ok(Some(Ok(frame))) => {
                    if let Some(data) = frame.data_ref() {
                        self.buf.push_str(&String::from_utf8_lossy(data));
                    }
                }
                _ => return None,
            }
        }
    }

    /// Return the next parsed SSE frame, skipping comment/keepalive frames.
    pub async fn next_frame(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match self.next_item(remaining).await? {
                SseItem {
                    frame: Some(frame), ..
                } => return Some(frame),
                _ => continue,
            }
        }
    }

    /// Return the next `change` event frame, skipping warnings/keepalives.
    pub async fn next_change(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let frame = self.next_frame(remaining).await?;
            if frame.event == "change" {
                return Some(frame);
            }
        }
    }
}

fn parse_frame(raw: &str) -> Option<SseFrame> {
    let mut event = None;
    let mut id = None;
    let mut data = String::new();

    for line in raw.lines() {
        if line.starts_with(':') || line.is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("event:") {
            event = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("id:") {
            id = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
    }

    let event = event?;
    let data = serde_json::from_str(&data).unwrap_or(json!({ "raw": data }));
    Some(SseFrame { event, id, data })
}

/// Poll until the hub connection count reaches `expected`.
pub async fn wait_for_connections(state: &RealtimeState, expected: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if state.hub.connection_count() == expected {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "hub connection count stayed at {}, expected {}",
                state.hub.connection_count(),
                expected
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn outbox_events(pool: &PgPool) -> Vec<crabbase_realtime::outbox::ChangeEvent> {
    let rows = sqlx::query(
        "SELECT id, collection, op, record_id, record, old_record, committed_at, origin
         FROM _crabbase_outbox ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("fetch outbox");
    rows.iter().map(row_to_event).collect()
}
