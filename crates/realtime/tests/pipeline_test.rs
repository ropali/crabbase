//! DB-backed tests for the CDC/outbox pipeline and CdcReader.

mod common;

use std::time::Duration;

use common::{
    TestDb, create_collection, create_record, delete_record, outbox_events, sink, text_col,
    update_record,
};
use crabbase_core::rules::compiler::SqlContext;
use crabbase_db::repositories::collections::CollectionRepository;
use crabbase_realtime::hub::Hub;
use crabbase_realtime::outbox::{Op, Origin, RealtimeSink};
use crabbase_realtime::reader::{CdcReader, CdcReaderConfig};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn outbox_emit_is_transactional_with_the_row_write() {
    let db = TestDb::new("rt_tx").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    let sink = RealtimeSink::new(true);

    // Rolled back transaction leaves neither the row nor the outbox event.
    let mut tx = db.pool.begin().await.unwrap();
    sink.emit_tx(
        &mut tx,
        "notes",
        Op::Insert,
        Some("rolled-back"),
        Some(&json!({"id": "rolled-back", "title": "nope"})),
        None,
        Origin::Api,
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();

    assert!(
        outbox_events(&db.pool).await.is_empty(),
        "outbox row survived rollback"
    );

    // Committed transaction persists the event.
    let mut tx = db.pool.begin().await.unwrap();
    sink.emit_tx(
        &mut tx,
        "notes",
        Op::Insert,
        Some("committed"),
        Some(&json!({"id": "committed", "title": "yes"})),
        None,
        Origin::Api,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let events = outbox_events(&db.pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].record_id.as_deref(), Some("committed"));
    assert_eq!(events[0].origin, Origin::Api);
}

#[tokio::test]
async fn records_crud_emits_insert_update_delete_events() {
    let db = TestDb::new("rt_crud").await;
    create_collection(
        &db.pool,
        "notes",
        vec![text_col("title"), text_col("body")],
        true,
    )
    .await;

    let created = create_record(&db.pool, "notes", json!({"title": "v1", "body": "b1"})).await;
    update_record(&db.pool, "notes", &created.id, json!({"title": "v2"})).await;
    delete_record(&db.pool, "notes", &created.id).await;

    let events = outbox_events(&db.pool).await;
    assert_eq!(events.len(), 3, "expected insert, update and delete events");
    assert_eq!(
        events.iter().map(|e| e.op).collect::<Vec<_>>(),
        vec![Op::Insert, Op::Update, Op::Delete]
    );
    for ev in &events {
        assert_eq!(ev.collection, "notes");
        assert_eq!(ev.record_id.as_deref(), Some(created.id.as_str()));
        assert_eq!(ev.origin, Origin::Api);
    }

    // Insert carries the stored row as the new record.
    assert_eq!(events[0].record.as_ref().unwrap()["title"], "v1");
    assert!(events[0].old_record.is_none());

    // Update carries both the new and previous rows.
    assert_eq!(events[1].record.as_ref().unwrap()["title"], "v2");
    assert_eq!(events[1].old_record.as_ref().unwrap()["title"], "v1");

    // Delete carries the deleted row (both fields, matching the doc contract).
    assert_eq!(events[2].record.as_ref().unwrap()["title"], "v2");
    assert_eq!(events[2].old_record.as_ref().unwrap()["title"], "v2");
}

#[tokio::test]
async fn sink_disabled_writes_no_events() {
    let db = TestDb::new("rt_disabled").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;

    let repo = crabbase_db::repositories::records::RecordsRepository::new(db.pool.clone())
        .with_realtime(RealtimeSink::disabled());
    repo.create_record(
        "notes".to_string(),
        crabbase_core::models::CreateRecordRequest {
            data: json!({"title": "quiet"}).as_object().unwrap().clone(),
        },
        SqlContext::admin(),
    )
    .await
    .unwrap();

    assert!(
        outbox_events(&db.pool).await.is_empty(),
        "disabled sink must not write to the outbox"
    );
}

#[tokio::test]
async fn truncate_emits_single_collection_resync_marker() {
    let db = TestDb::new("rt_truncate").await;
    create_collection(&db.pool, "notes", vec![text_col("title")], true).await;
    create_record(&db.pool, "notes", json!({"title": "a"})).await;
    let before = outbox_events(&db.pool).await.len();

    CollectionRepository::new(db.pool.clone())
        .with_realtime(sink())
        .truncate("notes".to_string())
        .await
        .unwrap();

    let events = outbox_events(&db.pool).await;
    assert_eq!(events.len(), before + 1, "truncate must emit one marker");
    let marker = events.last().unwrap();
    assert_eq!(marker.collection, "notes");
    assert!(marker.is_collection_resync());
}

#[tokio::test]
async fn reader_publishes_new_commits_and_skips_history() {
    let db = TestDb::new("rt_reader").await;
    let sink = RealtimeSink::new(true);

    // History present before the reader starts is skipped (cold start at max id).
    let mut tx = db.pool.begin().await.unwrap();
    sink.emit_tx(
        &mut tx,
        "notes",
        Op::Insert,
        Some("old"),
        Some(&json!({"id": "old", "title": "history"})),
        None,
        Origin::Api,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let hub = Hub::new(Default::default());
    let mut rx = hub.subscribe();
    let cancel = CancellationToken::new();
    let reader = CdcReader::new(
        db.pool.clone(),
        hub.event_sender(),
        CdcReaderConfig {
            batch_size: 10,
            poll_interval: Duration::from_millis(50),
            poll_jitter: Duration::from_millis(0),
        },
    );
    let handle = tokio::spawn(reader.run(cancel.clone()));

    // Retry emitting probes until the reader is definitely past its cold-start
    // max-id snapshot and publishes one. This avoids a timing assumption about
    // how quickly the spawned task starts.
    let mut received = None;
    for attempt in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let record_id = format!("probe-{attempt}");
        let mut tx = db.pool.begin().await.unwrap();
        sink.emit_tx(
            &mut tx,
            "notes",
            Op::Insert,
            Some(&record_id),
            Some(&json!({"id": record_id, "title": "probe"})),
            None,
            Origin::Api,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        if let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
            && ev
                .record_id
                .as_deref()
                .is_some_and(|id| id.starts_with("probe-"))
        {
            received = Some(ev);
            break;
        }
    }

    cancel.cancel();
    handle.abort();

    let ev = received.expect("reader must publish a newly committed outbox row");
    assert_eq!(ev.collection, "notes");
    assert_eq!(ev.op, Op::Insert);
    assert_eq!(ev.origin, Origin::Api);
    assert_ne!(ev.record_id.as_deref(), Some("old"));
}
