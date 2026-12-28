// Turns CDC evens into an SSE byte stream for one connection

use axum::response::sse::Event;
use crabbase_core::models::Collection;
use serde_json::{Map, Value};
use sqlx::{Pool, Postgres};
use tokio::sync::{broadcast, mpsc};

use crate::auth::{SubscriptionRule, sanitize_event_record};
use crate::outbox::ChangeEvent;
use crate::sse::ConnectionGuard;
use crate::sse::topic::Topic;

#[derive(Debug, Clone)]
pub enum StreamNotice {
    CursorTooOld { oldest_available: i64 },
    ReplayTooLarge { count: usize },
    TopicForbidden { topic: String },
    ProtocolDegraded { detail: String },
    RuleFailed { topic: String },
}

pub struct TopicAuthorization {
    pub topic: Topic,
    pub rule: SubscriptionRule,
    // Collection metadata for sanization + project, `None` only for an
    // admin wildcard topic (admin sees raw rows, still projected if select set)
    pub collection: Option<Collection>,
}

pub struct AuthorizedStream {
    pub entries: Vec<TopicAuthorization>,
    pub is_admin: bool,
    pub auth_id: Option<String>,
}

impl AuthorizedStream {
    // Decide weather to deliver `ev` on topic index `i`
    pub async fn permits(&self, i: usize, ev: &ChangeEvent, db: &Pool<Postgres>) -> bool {
        let entry = &self.entries[i];
        if !entry.topic.matches(&ev.collection, ev.record_id.as_deref()) {
            return false;
        }
        entry
            .rule
            .allows(
                db,
                ev.effective_record(),
                &ev.collection,
                ev.record_id.as_deref(),
            )
            .await
    }

    pub fn render_record(&self, i: usize, value: Option<&Value>) -> Option<Value> {
        let value = value?;

        let entry = &self.entries[i];
        let sanitized = match &entry.collection {
            Some(col) => sanitize_event_record(value, col, self.is_admin, self.auth_id.as_deref()),
            None => value.clone(),
        };

        match &entry.topic.select {
            None => Some(sanitized),
            Some(select) => {
                let Some(obj) = sanitized.as_object() else {
                    return Some(sanitized);
                };
                let mut out = Map::new();

                for c in select {
                    if let Some(v) = obj.get(c) {
                        out.insert(c.clone(), v.clone());
                    }
                }
                Some(Value::Object(out))
            }
        }
    }
}

/// Build the stream body.
///
/// `high_water` is the newest outbox id at the moment the replay snapshot was
/// read. Live events with `id <= high_water` are already in `replay` (or older
/// than the snapshot) and are skipped; anything newer arrived after the snapshot
/// and is delivered live. The handler must subscribe to the broadcast BEFORE
/// calling `resolve_cursor` so nothing falls between snapshot and live attach.
pub(crate) fn build_stream(
    auth: AuthorizedStream,
    events: broadcast::Receiver<ChangeEvent>,
    notices: Vec<StreamNotice>,
    high_water: i64,
    mut replay: Vec<ChangeEvent>,
    queue_depth: usize,
    db: Pool<Postgres>,
    guard: ConnectionGuard,
) -> impl futures::Stream<Item = Result<Event, std::io::Error>> + Send + 'static {
    let (tx, rx) = mpsc::channel::<SseMsg>(queue_depth);

    tokio::spawn(async move {
        // Hold the admission slot for the whole life of the stream, not just
        // the handler call that produced the response.
        let _guard = guard;

        // 1. Notices first.
        for n in notices {
            if tx.send(SseMsg::Event(frame_for_notice(&n))).await.is_err() {
                return;
            }
        }

        // 2. Replay from the outbox (already ordered by id ASC).
        replay.sort_by_key(|e| e.id);
        for ev in replay {
            if ev.is_collection_resync() {
                for i in 0..auth.entries.len() {
                    if auth.entries[i]
                        .topic
                        .matches(&ev.collection, ev.record_id.as_deref())
                        && tx
                            .send(SseMsg::Event(frame_resync("collection_truncated", 0)))
                            .await
                            .is_err()
                    {
                        return;
                    }
                }
                continue;
            }
            for i in 0..auth.entries.len() {
                if !auth.permits(i, &ev, &db).await {
                    continue;
                }
                if tx
                    .send(SseMsg::Event(frame_change(i, &ev, &auth)))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }

        // 3. Live.
        let mut events = events;
        loop {
            let received = tokio::select! {
                biased;
                _ = tx.closed() => return,
                res = events.recv() => res,
            };
            match received {
                Ok(ev) => {
                    if ev.id <= high_water {
                        continue; // already replayed / older than snapshot
                    }
                    if ev.is_collection_resync() {
                        for i in 0..auth.entries.len() {
                            if auth.entries[i]
                                .topic
                                .matches(&ev.collection, ev.record_id.as_deref())
                            {
                                match tx.try_send(SseMsg::Event(frame_resync(
                                    "collection_truncated",
                                    0,
                                ))) {
                                    Ok(()) => {}
                                    Err(mpsc::error::TrySendError::Full(_)) => return,
                                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                                }
                            }
                        }
                        continue;
                    }
                    for i in 0..auth.entries.len() {
                        if !auth.permits(i, &ev, &db).await {
                            continue;
                        }
                        match tx.try_send(SseMsg::Event(frame_change(i, &ev, &auth))) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                // Queue full: wait for a slot (or receiver drop),
                                // tell the client to refetch and close.
                                let _ = tx
                                    .send(SseMsg::Event(frame_resync("slow_consumer", 0)))
                                    .await;
                                return;
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => return,
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    let _ = tx
                        .send(SseMsg::Event(frame_resync("lagged", n as usize)))
                        .await;
                    return;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    });

    async_stream::stream! {
        let mut rx = rx;
        while let Some(msg) = rx.recv().await {
            match msg {
                SseMsg::Event(e) => yield Ok::<Event, std::io::Error>(e),
                SseMsg::Comment(c) => yield Ok(Event::default().comment(c)),
                SseMsg::Retry(ms) => yield Ok(Event::default().retry(std::time::Duration::from_millis(ms))),
            }
        }
    }
}

enum SseMsg {
    Event(Event),
    Comment(String),
    Retry(u64),
}

/// One change, as an SSE frame. `id` is the outbox cursor — this is what the
/// browser echoes back in `Last-Event-ID`.
fn frame_change(topic_index: usize, ev: &ChangeEvent, auth: &AuthorizedStream) -> Event {
    let entry = &auth.entries[topic_index];
    let mut data = Map::new();
    data.insert("topic".into(), serde_json::json!(entry.topic.wire()));
    data.insert("collection".into(), serde_json::json!(ev.collection));
    data.insert("op".into(), serde_json::json!(ev.op));
    data.insert("seq".into(), serde_json::json!(ev.id));
    data.insert("committed_at".into(), serde_json::json!(ev.committed_at));

    if let Some(record) = auth.render_record(topic_index, ev.record.as_ref()) {
        data.insert("record".into(), record);
    }
    if let Some(old) = auth.render_record(topic_index, ev.old_record.as_ref()) {
        data.insert("old_record".into(), old);
    }

    Event::default()
        .event("change")
        .id(ev.id.to_string())
        .json_data(Value::Object(data))
        .unwrap_or_else(|_| {
            Event::default()
                .event("error")
                .data("{\"code\":\"encode\"}")
        })
}

fn frame_resync(reason: &str, count: usize) -> Event {
    Event::default()
        .event("resync")
        .json_data(serde_json::json!({
            "reason": reason,
            "count": count,
            "action": "refetch_and_reconnect"
        }))
        .unwrap_or_else(|_| Event::default().event("error").data("{}"))
}

fn frame_for_notice(n: &StreamNotice) -> Event {
    match n {
        StreamNotice::CursorTooOld { oldest_available } => Event::default()
            .event("resync")
            .json_data(serde_json::json!({
                "reason": "cursor_too_old",
                "oldest_available": oldest_available,
                "action": "refetch_and_reconnect"
            }))
            .unwrap_or_else(|_| Event::default().event("error").data("{}")),
        StreamNotice::ReplayTooLarge { count } => Event::default()
            .event("resync")
            .json_data(serde_json::json!({
                "reason": "replay_too_large",
                "count": count,
                "action": "refetch_and_reconnect"
            }))
            .unwrap_or_else(|_| Event::default().event("error").data("{}")),
        StreamNotice::TopicForbidden { topic } => Event::default()
            .event("warning")
            .json_data(serde_json::json!({ "code": "forbidden", "topic": topic }))
            .unwrap_or_else(|_| Event::default().event("error").data("{}")),
        StreamNotice::RuleFailed { topic } => Event::default()
            .event("warning")
            .json_data(serde_json::json!({ "code": "rule_failed", "topic": topic }))
            .unwrap_or_else(|_| Event::default().event("error").data("{}")),
        StreamNotice::ProtocolDegraded { detail } => Event::default()
            .event("warning")
            .json_data(serde_json::json!({ "code": "http_1_1_multiplexing", "detail": detail }))
            .unwrap_or_else(|_| Event::default().event("error").data("{}")),
    }
}
