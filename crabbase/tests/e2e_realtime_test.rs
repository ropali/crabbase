//! Full-stack realtime e2e: live CDC events over SSE, replay, stats, scoped streams.

mod common;

use std::time::Duration;

use common::http::{admin_login, api_call};
use common::server::TestServer;
use common::sse::SseConnection;
use common::wait_until;
use serde_json::json;

fn wait_connections(port: u16, expected: u64) -> bool {
    wait_until(Duration::from_secs(5), || {
        let (status, stats) = api_call(port, "GET", "/api/realtime/stats", None, None);
        status == 200 && stats["connections"] == json!(expected)
    })
}

#[test]
fn realtime_live_replay_and_record_scoped_streams() {
    let server = TestServer::start("e2e_rt");
    let port = server.port;
    let admin_token = admin_login(port);

    // Public collection so anonymous SSE can subscribe.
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
                { "name": "body", "type": "text", "index": false }
            ],
            "list_rule": "",
            "view_rule": "",
            "create_rule": "",
            "update_rule": "",
            "delete_rule": ""
        })),
    );
    assert_eq!(status, 200, "create collection failed: {collection}");

    // ── Live INSERT / UPDATE / DELETE through CdcReader ─────────────────────
    let mut sse = SseConnection::connect(port, "/api/realtime?topics=e2e_notes", &[]);
    assert_eq!(sse.status, 200);
    assert!(
        sse.headers
            .get("content-type")
            .unwrap()
            .starts_with("text/event-stream"),
        "headers: {:?}",
        sse.headers
    );
    assert_eq!(
        sse.headers.get("x-accel-buffering").map(String::as_str),
        Some("no")
    );

    let (status, stats) = api_call(port, "GET", "/api/realtime/stats", None, None);
    assert_eq!(status, 200);
    assert_eq!(stats["connections"], json!(1));
    assert!(stats["max_connections"].as_u64().unwrap() >= 1);

    let (status, created) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "hello realtime", "body": "one" } })),
    );
    assert_eq!(status, 200, "create record failed: {created}");
    let record_id = created["id"].as_str().expect("record id").to_string();
    assert_eq!(created["data"]["title"], json!("hello realtime"));

    let insert = sse.expect_change(Duration::from_secs(8), "INSERT SSE event", &server);
    assert_eq!(insert.data["op"], json!("INSERT"));
    assert_eq!(insert.data["topic"], json!("e2e_notes"));
    assert_eq!(insert.data["collection"], json!("e2e_notes"));
    assert_eq!(insert.data["record"]["id"], json!(record_id));
    assert_eq!(insert.data["record"]["title"], json!("hello realtime"));
    assert!(insert.id.is_some(), "SSE id cursor missing");

    let (status, updated) = api_call(
        port,
        "PATCH",
        &format!("/api/collections/e2e_notes/records/{record_id}"),
        Some(&admin_token),
        Some(&json!({ "data": { "title": "updated realtime" } })),
    );
    assert_eq!(status, 200, "update record failed: {updated}");
    assert_eq!(updated["data"]["title"], json!("updated realtime"));

    let update = sse.expect_change(Duration::from_secs(8), "UPDATE SSE event", &server);
    assert_eq!(update.data["op"], json!("UPDATE"));
    assert_eq!(update.data["record"]["title"], json!("updated realtime"));
    assert_eq!(update.data["old_record"]["title"], json!("hello realtime"));
    assert!(update.id.is_some(), "update cursor missing");

    let (status, _) = api_call(
        port,
        "DELETE",
        &format!("/api/collections/e2e_notes/records/{record_id}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    let delete = sse.expect_change(Duration::from_secs(8), "DELETE SSE event", &server);
    assert_eq!(delete.data["op"], json!("DELETE"));
    assert_eq!(delete.data["record"]["id"], json!(record_id));
    let cursor = delete.id.clone().expect("delete cursor");

    drop(sse);
    assert!(
        wait_connections(port, 0),
        "SSE connection slot was not released"
    );

    // ── Replay offline change + continue live on the same connection ────────
    let (status, offline) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "missed while offline" } })),
    );
    assert_eq!(status, 200);
    let offline_id = offline["id"].as_str().unwrap().to_string();

    let mut replayed = SseConnection::connect(
        port,
        "/api/realtime?topics=e2e_notes",
        &[("Last-Event-ID", &cursor)],
    );
    assert_eq!(replayed.status, 200);
    let replay = replayed.expect_change(Duration::from_secs(8), "replayed SSE event", &server);
    assert_eq!(replay.data["op"], json!("INSERT"));
    assert_eq!(replay.data["record"]["id"], json!(offline_id));
    assert_eq!(
        replay.data["record"]["title"],
        json!("missed while offline")
    );
    let replay_seq = replay.id.as_deref().unwrap().parse::<i64>().unwrap();
    assert!(replay_seq > cursor.parse::<i64>().unwrap());

    assert!(
        replayed.next_frame(Duration::from_millis(400)).is_none(),
        "unexpected extra SSE frame after replay"
    );

    let (status, live_after_replay) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "live after replay" } })),
    );
    assert_eq!(status, 200);
    let live_record_id = live_after_replay["id"].as_str().unwrap().to_string();
    let live = replayed.expect_change(Duration::from_secs(8), "live change after replay", &server);
    assert_eq!(live.data["op"], json!("INSERT"));
    assert_eq!(live.data["record"]["id"], json!(live_record_id));
    assert_eq!(live.data["record"]["title"], json!("live after replay"));
    assert!(
        live.id.as_deref().unwrap().parse::<i64>().unwrap() > replay_seq,
        "live event cursor must advance past replayed events"
    );
    drop(replayed);
    assert!(
        wait_connections(port, 0),
        "replayed SSE connection slot was not released"
    );

    // ── Live record-scoped stream: only the subscribed record arrives ───────
    let (status, scoped_target) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "scoped target" } })),
    );
    assert_eq!(status, 200);
    let scoped_target_id = scoped_target["id"].as_str().unwrap().to_string();
    let (status, scoped_other) = api_call(
        port,
        "POST",
        "/api/collections/e2e_notes/records",
        Some(&admin_token),
        Some(&json!({ "data": { "title": "scoped other" } })),
    );
    assert_eq!(status, 200);
    let scoped_other_id = scoped_other["id"].as_str().unwrap().to_string();

    let mut scoped = SseConnection::connect(
        port,
        &format!("/api/realtime?topics=e2e_notes:{scoped_target_id}"),
        &[],
    );
    assert_eq!(scoped.status, 200);

    let (status, _) = api_call(
        port,
        "PATCH",
        &format!("/api/collections/e2e_notes/records/{scoped_other_id}"),
        Some(&admin_token),
        Some(&json!({ "data": { "title": "other updated" } })),
    );
    assert_eq!(status, 200);
    let (status, _) = api_call(
        port,
        "PATCH",
        &format!("/api/collections/e2e_notes/records/{scoped_target_id}"),
        Some(&admin_token),
        Some(&json!({ "data": { "title": "target updated" } })),
    );
    assert_eq!(status, 200);

    let scoped_update = scoped.expect_change(
        Duration::from_secs(8),
        "record-scoped UPDATE SSE event",
        &server,
    );
    assert_eq!(scoped_update.data["op"], json!("UPDATE"));
    assert_eq!(scoped_update.data["record"]["id"], json!(scoped_target_id));
    assert_eq!(
        scoped_update.data["record"]["title"],
        json!("target updated")
    );
    assert!(
        scoped.next_change(Duration::from_millis(400)).is_none(),
        "record-scoped stream received a change for another record"
    );

    let (status, _) = api_call(
        port,
        "DELETE",
        &format!("/api/collections/e2e_notes/records/{scoped_other_id}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);
    let (status, _) = api_call(
        port,
        "DELETE",
        &format!("/api/collections/e2e_notes/records/{scoped_target_id}"),
        Some(&admin_token),
        None,
    );
    assert_eq!(status, 200);

    let scoped_delete = scoped.expect_change(
        Duration::from_secs(8),
        "record-scoped DELETE SSE event",
        &server,
    );
    assert_eq!(scoped_delete.data["op"], json!("DELETE"));
    assert_eq!(scoped_delete.data["record"]["id"], json!(scoped_target_id));
    assert!(
        scoped.next_change(Duration::from_millis(400)).is_none(),
        "record-scoped stream received a delete for another record"
    );
    drop(scoped);
    assert!(
        wait_connections(port, 0),
        "record-scoped SSE connection slot was not released"
    );
}
