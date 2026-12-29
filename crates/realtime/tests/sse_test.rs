//! HTTP/SSE integration tests for the `/api/realtime` endpoint.

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{StatusCode, Version};
use common::{
    SseStream, TestDb, create_auth_collection, create_collection, create_record, hidden_text_col,
    insert_superuser_token, json_body, open_sse, outbox_events, test_config, test_router,
    test_state, text_col, update_record, wait_for_connections,
};
use crabbase_auth::auth::{TokenParams, TokenType, create_token};
use crabbase_core::models::CreateCollectionRequest;
use crabbase_db::repositories::collections::CollectionRepository;
use crabbase_realtime::RealtimeState;
use crabbase_realtime::auth::{Identity, SubscriptionRule, compile_subscription_rule};
use crabbase_realtime::hub::Hub;
use crabbase_realtime::outbox::{ChangeEvent, Op, Origin};
use serde_json::{Value, json};

async fn setup(prefix: &str) -> (TestDb, RealtimeState, Router) {
    let db = TestDb::new(prefix).await;
    let state = test_state(db.pool.clone(), test_config());
    let router = test_router(state.clone());
    (db, state, router)
}

#[tokio::test]
async fn reconnect_with_last_event_id_receives_missed_events() {
    let (db, state, router) = setup("sse_reconnect").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "before disconnect"})).await;

    // Initial connection reads the first event and captures its SSE id cursor.
    let res = open_sse(&router, "/api/realtime?topics=notes", None, Some("0")).await;
    let mut stream = SseStream::new(res);
    let first = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("initial event");
    let cursor = first.id.clone().expect("SSE id field is the outbox cursor");
    assert_eq!(first.data["record"]["title"], "before disconnect");

    // Disconnect, then make changes while no stream is open.
    drop(stream);
    wait_for_connections(&state, 0).await;
    create_record(&db.pool, "notes", json!({"title": "missed one"})).await;
    create_record(&db.pool, "notes", json!({"title": "missed two"})).await;

    // Reconnect with the browser-style Last-Event-ID header; both missed
    // events arrive in order before any live traffic.
    let res = open_sse(&router, "/api/realtime?topics=notes", None, Some(&cursor)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);
    let one = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("first missed event");
    let two = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("second missed event");
    assert_eq!(one.data["record"]["title"], "missed one");
    assert_eq!(two.data["record"]["title"], "missed two");
    assert!(one.id.as_deref().unwrap().parse::<i64>().unwrap() > cursor.parse::<i64>().unwrap());
    assert!(two.id.as_deref().unwrap().parse::<i64>().unwrap() > cursor.parse::<i64>().unwrap());
    assert!(
        stream
            .next_change(Duration::from_millis(200))
            .await
            .is_none(),
        "already-delivered event must not be replayed again"
    );
}

#[tokio::test]
async fn last_event_id_resumes_the_outbox() {
    let (db, _state, router) = setup("sse_replay").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    for i in 0..4 {
        create_record(&db.pool, "notes", json!({"title": format!("n{i}")})).await;
    }
    let events = outbox_events(&db.pool).await;
    assert_eq!(events.len(), 4);

    let res = open_sse(
        &router,
        "/api/realtime?topics=notes",
        None,
        Some(&events[1].id.to_string()),
    )
    .await;

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get("x-accel-buffering").unwrap(),
        "no",
        "proxy buffering must be disabled"
    );
    assert!(
        res.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );

    let mut stream = SseStream::new(res);
    let first = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("first replay frame");
    let second = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("second replay frame");

    assert_eq!(first.id, Some(events[2].id.to_string()));
    assert_eq!(second.id, Some(events[3].id.to_string()));
    assert_eq!(first.data["seq"], events[2].id);
    assert_eq!(second.data["seq"], events[3].id);
    assert_eq!(first.data["topic"], "notes");
    assert_eq!(first.data["op"], "INSERT");
    assert_eq!(first.data["record"]["title"], "n2");
}

#[tokio::test]
async fn no_cursor_starts_from_now_and_delivers_live_events() {
    let (db, state, router) = setup("sse_live").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "old"})).await;
    let old_id = outbox_events(&db.pool).await[0].id;

    let res = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);

    let live = ChangeEvent {
        id: old_id + 1,
        collection: "notes".to_string(),
        op: Op::Update,
        record_id: Some("live".to_string()),
        record: Some(json!({"id": "live", "title": "live"})),
        old_record: None,
        committed_at: chrono::Utc::now(),
        origin: Origin::Api,
    };
    state.hub.event_sender().send(live).unwrap();

    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("live change frame");
    assert_eq!(frame.data["seq"], old_id + 1);
    assert_eq!(frame.data["record"]["title"], "live");
    assert_eq!(frame.id, Some((old_id + 1).to_string()));
}

#[tokio::test]
async fn one_stream_multiplexes_many_topics() {
    let (db, _state, router) = setup("sse_mux").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_collection(&db.pool, "orders", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "note"})).await;
    create_record(&db.pool, "orders", json!({"title": "order"})).await;

    let res = open_sse(
        &router,
        "/api/realtime?topics=notes,orders",
        None,
        Some("0"),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);

    // Multiple topics over HTTP/1.1 emits the advisory warning first.
    let warning = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("protocol warning");
    assert_eq!(warning.event, "warning");
    assert_eq!(warning.data["code"], "http_1_1_multiplexing");

    let mut topics = Vec::new();
    for _ in 0..2 {
        let frame = stream
            .next_change(Duration::from_secs(2))
            .await
            .expect("multiplexed change frame");
        topics.push(frame.data["topic"].as_str().unwrap().to_string());
    }
    topics.sort();
    assert_eq!(topics, vec!["notes".to_string(), "orders".to_string()]);
}

#[tokio::test]
async fn http2_does_not_emit_connection_header_or_multiplex_warning() {
    let (db, _state, router) = setup("sse_h2").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_collection(&db.pool, "orders", vec![text_col("title")], true).await;

    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/api/realtime?topics=notes,orders")
        .version(Version::HTTP_2)
        .body(axum::body::Body::empty())
        .unwrap();
    let res = tower::ServiceExt::oneshot(router.clone(), req)
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers().get("connection").is_none(),
        "Connection is forbidden on HTTP/2"
    );
    let mut stream = SseStream::new(res);
    assert!(
        stream
            .next_frame(Duration::from_millis(200))
            .await
            .is_none(),
        "HTTP/2 must not emit the HTTP/1.1 multiplex warning"
    );
}

#[tokio::test]
async fn select_projects_columns_and_sanitizes_hidden_fields() {
    let (db, _state, router) = setup("sse_select").await;
    create_collection(
        &db.pool,
        "docs",
        vec![
            text_col("title"),
            text_col("body"),
            hidden_text_col("secret"),
        ],
        true,
    )
    .await;
    create_record(
        &db.pool,
        "docs",
        json!({"title": "t", "body": "b", "secret": "s"}),
    )
    .await;

    // The outbox stores the raw row (sanitization happens at render time).
    let raw_events = outbox_events(&db.pool).await;
    assert_eq!(raw_events[0].record.as_ref().unwrap()["secret"], "s");

    // Explicit projection keeps only the requested columns.
    let res = open_sse(
        &router,
        "/api/realtime?topics=docs&select=title",
        None,
        Some("0"),
    )
    .await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("projected frame");
    assert_eq!(frame.data["record"], json!({"title": "t"}));
    assert!(frame.data.get("old_record").is_none());

    // Omitted select still returns the full sanitized record (hidden removed).
    let res = open_sse(&router, "/api/realtime?topics=docs", None, Some("0")).await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("full frame");
    let record = frame.data["record"].as_object().unwrap();
    assert_eq!(record["title"], "t");
    assert_eq!(record["body"], "b");
    assert!(
        !record.contains_key("secret"),
        "hidden field leaked in event payload: {record:?}"
    );

    // Asking for a hidden column is rejected.
    let res = open_sse(
        &router,
        "/api/realtime?topics=docs&select=secret",
        None,
        Some("0"),
    )
    .await;
    let mut stream = SseStream::new(res);
    let warning = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("select warning");
    assert_eq!(warning.event, "warning");
    assert_eq!(warning.data["code"], "rule_failed");
    assert!(
        stream
            .next_frame(Duration::from_millis(200))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn record_scoped_topic_only_delivers_that_record_and_checks_visibility() {
    let (db, _state, router) = setup("sse_record").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    let first = create_record(&db.pool, "notes", json!({"title": "one"})).await;
    create_record(&db.pool, "notes", json!({"title": "two"})).await;

    let res = open_sse(
        &router,
        &format!("/api/realtime?topics=notes:{}", first.id),
        None,
        Some("0"),
    )
    .await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("record-scoped frame");
    assert_eq!(frame.data["topic"], format!("notes:{}", first.id));
    assert_eq!(frame.data["record_id"], Value::Null);
    assert_eq!(frame.data["record"]["title"], "one");
    assert!(
        stream
            .next_change(Duration::from_millis(200))
            .await
            .is_none(),
        "other records must not be delivered to a record-scoped topic"
    );

    // A non-existent record is rejected at join time.
    let res = open_sse(
        &router,
        "/api/realtime?topics=notes:00000000-0000-0000-0000-000000000000",
        None,
        Some("0"),
    )
    .await;
    let mut stream = SseStream::new(res);
    let warning = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("forbidden record warning");
    assert_eq!(warning.event, "warning");
    assert_eq!(warning.data["code"], "forbidden");
}

#[tokio::test]
async fn stale_and_future_cursors_emit_resync() {
    let (db, _state, router) = setup("sse_cursor").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "a"})).await;
    create_record(&db.pool, "notes", json!({"title": "b"})).await;
    let events = outbox_events(&db.pool).await;
    let oldest = events[0].id;
    let newest = events[1].id;

    // Simulate retention having removed the oldest event.
    sqlx::query("DELETE FROM _crabbase_outbox WHERE id = $1")
        .bind(oldest)
        .execute(&db.pool)
        .await
        .unwrap();

    // Cursor before the oldest available event -> cursor_too_old.
    let res = open_sse(
        &router,
        "/api/realtime?topics=notes",
        None,
        Some(&(oldest - 1).to_string()),
    )
    .await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("resync frame");
    assert_eq!(frame.event, "resync");
    assert_eq!(frame.data["reason"], "cursor_too_old");
    assert_eq!(frame.data["oldest_available"], newest);
    assert_eq!(frame.data["action"], "refetch_and_reconnect");

    // Cursor from the future -> cursor_too_old.
    let res = open_sse(
        &router,
        "/api/realtime?topics=notes",
        None,
        Some("999999999"),
    )
    .await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("future cursor resync");
    assert_eq!(frame.event, "resync");
    assert_eq!(frame.data["reason"], "cursor_too_old");
}

#[tokio::test]
async fn oversized_replay_emits_resync() {
    let (db, _state, router) = setup("sse_replay_limit").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;

    sqlx::query(
        r#"
        INSERT INTO _crabbase_outbox (collection, op, record_id, record, origin)
        SELECT 'notes', 'INSERT', g::text, jsonb_build_object('id', g::text), 'api'
        FROM generate_series(1, 1001) AS g
        "#,
    )
    .execute(&db.pool)
    .await
    .unwrap();

    let res = open_sse(&router, "/api/realtime?topics=notes", None, Some("0")).await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("replay too large resync");
    assert_eq!(frame.event, "resync");
    assert_eq!(frame.data["reason"], "replay_too_large");
    assert_eq!(frame.data["count"], 1001);
}

#[tokio::test]
async fn forbidden_topic_yields_warning_and_no_changes() {
    let (db, _state, router) = setup("sse_forbidden").await;
    create_collection(&db.pool, "secret", vec![text_col("title")], false).await;
    create_record(&db.pool, "secret", json!({"title": "classified"})).await;

    // Anonymous subscription to an admin-only collection.
    let res = open_sse(&router, "/api/realtime?topics=secret", None, Some("0")).await;
    let mut stream = SseStream::new(res);
    let warning = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("forbidden warning");
    assert_eq!(warning.event, "warning");
    assert_eq!(warning.data["code"], "forbidden");
    assert_eq!(warning.data["topic"], "secret");
    assert!(
        stream
            .next_change(Duration::from_millis(200))
            .await
            .is_none(),
        "forbidden collection must not deliver changes"
    );

    // Anonymous wildcard is admin-only too.
    let res = open_sse(&router, "/api/realtime?topics=", None, Some("0")).await;
    let mut stream = SseStream::new(res);
    let warning = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("wildcard warning");
    assert_eq!(warning.event, "warning");
    assert_eq!(warning.data["code"], "forbidden");
    assert_eq!(warning.data["topic"], "*");
}

#[tokio::test]
async fn admin_token_allows_wildcard_and_bad_tokens_rejected() {
    let (db, _state, router) = setup("sse_admin").await;
    create_collection(&db.pool, "secret", vec![text_col("title")], false).await;
    create_record(&db.pool, "secret", json!({"title": "classified"})).await;
    let token = insert_superuser_token(&db.pool).await;

    // Admin wildcard receives every collection's events.
    let res = open_sse(&router, "/api/realtime?topics=", Some(&token), Some("0")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("wildcard change frame");
    assert_eq!(frame.data["topic"], "*");
    assert_eq!(frame.data["collection"], "secret");

    // Invalid/garbage token.
    let res = open_sse(
        &router,
        "/api/realtime?topics=secret",
        Some("not-a-jwt"),
        None,
    )
    .await;
    let (status, body) = json_body(res).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "UNAUTHORIZED");

    // Non-auth token types are rejected even if signed with a valid layout.
    let file_token = create_token(TokenParams {
        user_id: "u",
        collection_id: "c",
        collection_name: "users",
        secret: "whatever",
        token_type: TokenType::File,
        duration: Some(60),
        jti: None,
        family_id: None,
    })
    .unwrap();
    let res = open_sse(
        &router,
        "/api/realtime?topics=secret",
        Some(&file_token),
        None,
    )
    .await;
    let (status, body) = json_body(res).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn truncate_marker_becomes_collection_resync_frame() {
    let (db, _state, router) = setup("sse_truncate").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "a"})).await;
    let insert_id = outbox_events(&db.pool).await[0].id;

    crabbase_db::repositories::collections::CollectionRepository::new(db.pool.clone())
        .with_realtime(common::sink())
        .truncate("notes".to_string())
        .await
        .unwrap();

    let res = open_sse(
        &router,
        "/api/realtime?topics=notes",
        None,
        Some(&insert_id.to_string()),
    )
    .await;
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("truncate resync frame");
    assert_eq!(frame.event, "resync");
    assert_eq!(frame.data["reason"], "collection_truncated");
    assert_eq!(frame.data["action"], "refetch_and_reconnect");
}

#[tokio::test]
async fn replay_dedupes_high_water_and_delivers_post_snapshot_live_events() {
    let (db, state, router) = setup("sse_dedupe").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "v1"})).await;
    let replayed = outbox_events(&db.pool).await[0].clone();

    let res = open_sse(&router, "/api/realtime?topics=notes", None, Some("0")).await;
    let mut stream = SseStream::new(res);

    // Broadcast the replayed event again plus a genuinely newer live event.
    // The duplicate (id <= high_water) must be skipped; the new one delivered.
    state.hub.event_sender().send(replayed.clone()).unwrap();
    let live = ChangeEvent {
        id: replayed.id + 1,
        collection: "notes".to_string(),
        op: Op::Update,
        record_id: replayed.record_id.clone(),
        record: Some(json!({"id": replayed.record_id.clone().unwrap(), "title": "v2"})),
        old_record: None,
        committed_at: chrono::Utc::now(),
        origin: Origin::Api,
    };
    state.hub.event_sender().send(live).unwrap();

    let first = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("replayed frame");
    assert_eq!(first.data["seq"], replayed.id);
    assert_eq!(first.data["record"]["title"], "v1");

    let second = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("post-snapshot live frame");
    assert_eq!(second.data["seq"], replayed.id + 1);
    assert_eq!(second.data["record"]["title"], "v2");

    assert!(
        stream
            .next_change(Duration::from_millis(200))
            .await
            .is_none(),
        "duplicate live event must not be delivered twice"
    );
}

#[tokio::test]
async fn lagged_broadcast_receiver_is_told_to_resync() {
    let db = TestDb::new("sse_lagged").await;
    let mut config = test_config();
    config.broadcast_capacity = 2;
    let state = test_state(db.pool.clone(), config);
    let router = test_router(state.clone());
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;

    let res = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    let mut stream = SseStream::new(res);

    // Fill the tiny broadcast ring before the stream task can drain it.
    for i in 1..=5_i64 {
        let ev = ChangeEvent {
            id: i,
            collection: "notes".to_string(),
            op: Op::Insert,
            record_id: Some(i.to_string()),
            record: Some(json!({"id": i.to_string(), "title": "burst"})),
            old_record: None,
            committed_at: chrono::Utc::now(),
            origin: Origin::Api,
        };
        let _ = state.hub.event_sender().send(ev);
    }

    let frame = stream
        .next_frame(Duration::from_secs(2))
        .await
        .expect("lagged resync frame");
    assert_eq!(frame.event, "resync");
    assert_eq!(frame.data["reason"], "lagged");
    assert_eq!(frame.data["action"], "refetch_and_reconnect");
}

#[tokio::test]
async fn headers_stats_and_connection_admission_lifetime() {
    let db = TestDb::new("sse_stats").await;
    let mut config = test_config();
    config.max_connections = 1;
    let state = test_state(db.pool.clone(), config);
    let router = test_router(state.clone());
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;

    let res = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get("x-accel-buffering").unwrap(), "no");
    assert_eq!(
        res.headers().get("connection").unwrap(),
        "keep-alive",
        "HTTP/1.1 response should advertise keep-alive"
    );
    assert_eq!(state.hub.connection_count(), 1);

    // Stats reports this process's live connection count.
    let stats_req = axum::http::Request::builder()
        .uri("/api/realtime/stats")
        .body(axum::body::Body::empty())
        .unwrap();
    let stats_res = tower::ServiceExt::oneshot(router.clone(), stats_req)
        .await
        .unwrap();
    let (status, body) = json_body(stats_res).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["connections"], 1);
    assert_eq!(body["max_connections"], 1);

    // Second connection is rejected while the first stream is open.
    let second = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    let (status, body) = json_body(second).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "CONFLICT");
    assert_eq!(body["message"], "too_many_connections");

    // Dropping the response closes the stream, releasing the admission slot.
    drop(res);
    wait_for_connections(&state, 0).await;

    let third = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    assert_eq!(third.status(), StatusCode::OK);
}

#[tokio::test]
async fn auth_collection_events_sanitize_secrets_and_email_visibility() {
    let (db, state, router) = setup("sse_auth").await;
    let collection = create_auth_collection(&db.pool, "users", true).await;

    let alice = create_record(
        &db.pool,
        "users",
        json!({
            "email": "alice@example.com",
            "password": "alice-secret-pw",
            "name": "Alice",
            "verified": true
        }),
    )
    .await;
    let bob = create_record(
        &db.pool,
        "users",
        json!({
            "email": "bob@example.com",
            "password": "bob-secret-pw",
            "name": "Bob",
            "verified": true
        }),
    )
    .await;
    update_record(
        &db.pool,
        "users",
        &alice.id,
        json!({"name": "Alice Updated"}),
    )
    .await;

    let admin_token = insert_superuser_token(&db.pool).await;
    let alice_token_key: String =
        sqlx::query_scalar("SELECT token_key FROM users WHERE id = $1::uuid")
            .bind(&alice.id)
            .fetch_one(&db.pool)
            .await
            .expect("alice token_key");
    let collection_secret = collection
        .options
        .auth_token
        .as_ref()
        .and_then(|t| t.get("secret"))
        .and_then(Value::as_str)
        .expect("collection auth secret");
    let alice_token = create_token(TokenParams {
        user_id: &alice.id,
        collection_id: &collection.id,
        collection_name: &collection.name,
        secret: &format!("{collection_secret}-{alice_token_key}"),
        token_type: TokenType::Auth,
        duration: Some(3600),
        jti: None,
        family_id: None,
    })
    .expect("alice token");

    async fn replay_users(
        router: &Router,
        state: &RealtimeState,
        token: Option<&str>,
    ) -> Vec<common::SseFrame> {
        let res = open_sse(router, "/api/realtime?topics=users", token, Some("0")).await;
        assert_eq!(res.status(), StatusCode::OK, "token={token:?}");
        let mut stream = SseStream::new(res);
        let mut frames = Vec::new();
        for _ in 0..3 {
            frames.push(
                stream
                    .next_change(Duration::from_secs(2))
                    .await
                    .expect("auth collection change frame"),
            );
        }
        assert!(
            stream
                .next_change(Duration::from_millis(200))
                .await
                .is_none(),
            "unexpected extra auth event"
        );
        drop(stream);
        wait_for_connections(state, 0).await;
        frames
    }

    fn find_user_event<'a>(
        frames: &'a [common::SseFrame],
        user_id: &str,
        op: &str,
    ) -> &'a common::SseFrame {
        frames
            .iter()
            .find(|frame| {
                frame.data["op"] == json!(op) && frame.data["record"]["id"] == json!(user_id)
            })
            .unwrap_or_else(|| panic!("missing {op} event for {user_id}: {frames:?}"))
    }

    // 1. Anonymous: secrets stripped and email hidden (emailVisibility = false).
    let anonymous = replay_users(&router, &state, None).await;
    for frame in &anonymous {
        for side in ["record", "old_record"] {
            if let Some(record) = frame.data.get(side).and_then(Value::as_object) {
                assert!(
                    !record.contains_key("password"),
                    "leaked password: {frame:?}"
                );
                assert!(
                    !record.contains_key("token_key") && !record.contains_key("tokenKey"),
                    "leaked token_key: {frame:?}"
                );
                assert!(!record.contains_key("email"), "leaked email: {frame:?}");
            }
        }
    }
    let alice_update = find_user_event(&anonymous, &alice.id, "UPDATE");
    assert_eq!(alice_update.data["record"]["name"], "Alice Updated");
    assert_eq!(alice_update.data["old_record"]["name"], "Alice");
    assert!(alice_update.data["old_record"].get("email").is_none());

    // 2. Owner: sees own email (including old_record) but not Bob's.
    let owner = replay_users(&router, &state, Some(&alice_token)).await;
    let alice_insert = find_user_event(&owner, &alice.id, "INSERT");
    assert_eq!(alice_insert.data["record"]["email"], "alice@example.com");
    assert!(alice_insert.data["record"].get("password").is_none());
    let alice_update = find_user_event(&owner, &alice.id, "UPDATE");
    assert_eq!(alice_update.data["record"]["email"], "alice@example.com");
    assert_eq!(
        alice_update.data["old_record"]["email"],
        "alice@example.com"
    );
    assert!(alice_update.data["old_record"].get("token_key").is_none());
    let bob_insert = find_user_event(&owner, &bob.id, "INSERT");
    assert!(bob_insert.data["record"].get("email").is_none());

    // 3. Admin: sees every user's email but never password/token_key.
    let admin = replay_users(&router, &state, Some(&admin_token)).await;
    let alice_insert = find_user_event(&admin, &alice.id, "INSERT");
    let bob_insert = find_user_event(&admin, &bob.id, "INSERT");
    assert_eq!(alice_insert.data["record"]["email"], "alice@example.com");
    assert_eq!(bob_insert.data["record"]["email"], "bob@example.com");
    for frame in &admin {
        for side in ["record", "old_record"] {
            if let Some(record) = frame.data.get(side).and_then(Value::as_object) {
                assert!(
                    !record.contains_key("password"),
                    "leaked password: {frame:?}"
                );
                assert!(
                    !record.contains_key("token_key"),
                    "leaked token_key: {frame:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn postgres_fallback_rule_filters_events_and_fails_closed() {
    let (db, state, router) = setup("sse_pg_rule").await;
    let collection = CollectionRepository::new(db.pool.clone())
        .create(CreateCollectionRequest {
            name: "gated".to_string(),
            collection_type: None,
            columns: vec![text_col("status")],
            list_rule: Some("status = @request.query.status".to_string()),
            view_rule: Some(String::new()),
            create_rule: Some(String::new()),
            update_rule: Some(String::new()),
            delete_rule: Some(String::new()),
        })
        .await
        .expect("create gated collection");

    let rule = compile_subscription_rule(&collection, &Identity::anonymous())
        .expect("compile subscription rule");
    assert!(
        matches!(rule, SubscriptionRule::Postgres { .. }),
        "expected Postgres fallback rule, got {rule:?}"
    );

    // The SSE rule context has no query values, so @request.query.status binds "".
    create_record(&db.pool, "gated", json!({"status": ""})).await;
    create_record(&db.pool, "gated", json!({"status": "published"})).await;

    let res = open_sse(&router, "/api/realtime?topics=gated", None, Some("0")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);
    let frame = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("matching row delivered by Postgres rule");
    assert_eq!(frame.data["record"]["status"], "");
    assert!(
        stream
            .next_change(Duration::from_millis(300))
            .await
            .is_none(),
        "non-matching row must be filtered by the Postgres rule"
    );
    drop(stream);
    wait_for_connections(&state, 0).await;

    // SQL evaluation errors fail closed (deny).
    let broken = SubscriptionRule::Postgres {
        table: "\"table_that_does_not_exist\"".to_string(),
        clause: "TRUE".to_string(),
        bindings: vec![],
    };
    assert!(
        !broken
            .allows(&db.pool, Some(&json!({"id": "x"})), "gated", None)
            .await,
        "Postgres rule errors must deny"
    );
}

#[tokio::test]
async fn multiple_clients_receive_only_their_topics_and_count_tracks_connections() {
    let (db, state, router) = setup("sse_fanout").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_collection(&db.pool, "orders", vec![text_col("title")], false).await;
    let admin_token = insert_superuser_token(&db.pool).await;

    assert_eq!(state.hub.connection_count(), 0);

    let notes_res = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    assert_eq!(notes_res.status(), StatusCode::OK);
    let orders_res = open_sse(
        &router,
        "/api/realtime?topics=orders",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(orders_res.status(), StatusCode::OK);
    assert_eq!(state.hub.connection_count(), 2);

    let mut notes_stream = SseStream::new(notes_res);
    let mut orders_stream = SseStream::new(orders_res);

    state
        .hub
        .event_sender()
        .send(ChangeEvent {
            id: 1,
            collection: "notes".to_string(),
            op: Op::Insert,
            record_id: Some("n1".to_string()),
            record: Some(json!({"id": "n1", "title": "note"})),
            old_record: None,
            committed_at: chrono::Utc::now(),
            origin: Origin::Api,
        })
        .unwrap();
    state
        .hub
        .event_sender()
        .send(ChangeEvent {
            id: 2,
            collection: "orders".to_string(),
            op: Op::Insert,
            record_id: Some("o1".to_string()),
            record: Some(json!({"id": "o1", "title": "order"})),
            old_record: None,
            committed_at: chrono::Utc::now(),
            origin: Origin::Api,
        })
        .unwrap();

    let note = notes_stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("notes client receives its event");
    assert_eq!(note.data["collection"], "notes");
    assert_eq!(note.data["seq"], 1);

    let order = orders_stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("orders client receives its event");
    assert_eq!(order.data["collection"], "orders");
    assert_eq!(order.data["seq"], 2);

    assert!(
        notes_stream
            .next_change(Duration::from_millis(300))
            .await
            .is_none(),
        "notes client received another topic's event"
    );
    assert!(
        orders_stream
            .next_change(Duration::from_millis(300))
            .await
            .is_none(),
        "orders client received another topic's event"
    );

    drop(notes_stream);
    drop(orders_stream);
    wait_for_connections(&state, 0).await;
}

#[tokio::test]
async fn heartbeat_keepalive_arrives_without_disrupting_change_frames() {
    let db = TestDb::new("sse_heartbeat").await;
    let mut config = test_config();
    config.heartbeat_secs = 1;
    let state = test_state(db.pool.clone(), config);
    let router = test_router(state.clone());
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;

    let res = open_sse(&router, "/api/realtime?topics=notes", None, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);

    let item = stream
        .next_item(Duration::from_secs(3))
        .await
        .expect("keepalive frame within 3s");
    let comment = item
        .comment
        .unwrap_or_else(|| panic!("expected keepalive comment, got frame {:?}", item.frame));
    assert!(
        comment.contains("keepalive"),
        "unexpected keepalive comment: {comment:?}"
    );

    state
        .hub
        .event_sender()
        .send(ChangeEvent {
            id: 1,
            collection: "notes".to_string(),
            op: Op::Insert,
            record_id: Some("n1".to_string()),
            record: Some(json!({"id": "n1", "title": "after keepalive"})),
            old_record: None,
            committed_at: chrono::Utc::now(),
            origin: Origin::Api,
        })
        .unwrap();
    let change = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("change frame after keepalive");
    assert_eq!(change.data["seq"], 1);
    assert_eq!(change.data["record"]["title"], "after keepalive");

    drop(stream);
    wait_for_connections(&state, 0).await;
}

#[tokio::test]
async fn reconnect_after_router_restart_replays_missed_events_from_same_db() {
    let db = TestDb::new("sse_restart").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "before restart"})).await;

    // First "process": state + router/hub.
    let state1 = test_state(db.pool.clone(), test_config());
    let router1 = test_router(state1.clone());
    let res = open_sse(&router1, "/api/realtime?topics=notes", None, Some("0")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);
    let first = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("pre-restart event");
    let cursor = first.id.clone().expect("cursor");
    drop(stream);
    drop(router1);
    drop(state1);

    // Changes while the old process is gone.
    create_record(&db.pool, "notes", json!({"title": "missed one"})).await;
    create_record(&db.pool, "notes", json!({"title": "missed two"})).await;

    // Fresh process state/router against the same database.
    let state2 = test_state(db.pool.clone(), test_config());
    let router2 = test_router(state2.clone());
    let res = open_sse(&router2, "/api/realtime?topics=notes", None, Some(&cursor)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let mut stream = SseStream::new(res);
    let one = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("first missed event after restart");
    let two = stream
        .next_change(Duration::from_secs(2))
        .await
        .expect("second missed event after restart");
    assert_eq!(one.data["record"]["title"], "missed one");
    assert_eq!(two.data["record"]["title"], "missed two");
    assert!(one.id.as_deref().unwrap().parse::<i64>().unwrap() > cursor.parse::<i64>().unwrap());
    assert!(two.id.as_deref().unwrap().parse::<i64>().unwrap() > cursor.parse::<i64>().unwrap());
    assert!(
        stream
            .next_change(Duration::from_millis(200))
            .await
            .is_none()
    );
    drop(stream);
    wait_for_connections(&state2, 0).await;
}

#[tokio::test]
async fn hub_admission_tracks_limits() {
    let hub = Hub::new(crabbase_realtime::hub::HubConfig {
        max_connections: 2,
        ..Default::default()
    });
    hub.try_acquire_connection().unwrap();
    hub.try_acquire_connection().unwrap();
    assert!(hub.try_acquire_connection().is_err());
    assert_eq!(hub.connection_count(), 2);
    hub.release_connection();
    hub.try_acquire_connection().unwrap();
    assert_eq!(hub.connection_count(), 2);
    hub.release_connection();
    hub.release_connection();
    assert_eq!(hub.connection_count(), 0);
}
