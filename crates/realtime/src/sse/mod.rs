pub mod stream;
pub mod topic;

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderName, HeaderValue, Version, header},
    response::{
        IntoResponse, Response,
        sse::{KeepAlive, Sse},
    },
};
use serde::Deserialize;
use sqlx::{Pool, Postgres};

use crabbase_core::errors::APIError;
use crabbase_core::models::Collection;

use crate::RealtimeState;
use crate::auth::{Identity, RuleError, compile_subscription_rule};
use crate::hub::Hub;
use crate::outbox::{ChangeEvent, row_to_event};
use crate::sse::stream::*;
use crate::sse::topic::*;

#[derive(Debug, Deserialize)]
pub struct StreamParams {
    pub topics: Option<String>,
    pub select: Option<String>,
}

pub async fn handler(
    State(state): State<RealtimeState>,
    Query(params): Query<StreamParams>,
    req: axum::extract::Request,
) -> Response {
    //  1. connection admission
    if let Err(code) = state.hub.try_acquire_connection() {
        return APIError::Conflict { message: code }.into_response();
    }
    let guard = ConnectionGuard(Arc::clone(&state.hub));

    // 2. auth (optional: anonymous can subscribe to public rules)
    // Header or ?token= (EventSource cannot set headers). Reuses the same
    // Claims/AuthUser/AuthRecord flow as middleware::auth::extract_auth_context.
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string)
        .or_else(|| {
            req.uri()
                .query()
                .and_then(|q| {
                    serde_urlencoded::from_str::<std::collections::HashMap<String, String>>(q).ok()
                })
                .and_then(|m| m.get("token").cloned())
        });

    let identity = match token.as_deref() {
        None => Identity::anonymous(),
        Some(t) => match crate::auth::authenticate(&state.db, t).await {
            Ok(i) => i,
            Err(err) => return err.into_response(),
        },
    };

    // 3. topics parsing
    let topics = match parse_topics(
        params.topics.as_deref().unwrap_or(""),
        params.select.as_deref(),
    ) {
        Ok(t) => t,
        Err(_) => {
            return APIError::Validation {
                message: "invalid topics parameter".into(),
                details: serde_json::Value::Null,
            }
            .into_response();
        }
    };

    // 4. subscribe BEFORE the replay read
    // Subscribe first, then take the outbox snapshot. Anything committed
    // between the snapshot and broadcast attach is still seen on the
    // broadcast channel (id > high_water) and deduped by id.
    let events = state.hub.subscribe();

    // 5. resume cursor + bounded replay
    let requested = req
        .headers()
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok());

    let (high_water, notices, replay) = match resolve_cursor(&state.db, requested).await {
        Ok(v) => v,
        Err(err) => return err.into_response(),
    };
    let mut notices = notices;

    // 6. authorize every topic
    let mut entries = Vec::with_capacity(topics.len());
    for t in &topics {
        if t.collection == "*" && !identity.is_admin() {
            notices.push(StreamNotice::TopicForbidden { topic: t.wire() });
            continue;
        }

        let collection: Option<Collection> = if t.collection == "*" {
            None
        } else {
            match state.collection_repo().get_by_name(&t.collection).await {
                Ok(col) => {
                    if let Some(select) = &t.select
                        && let Err(reason) = crate::auth::validate_select(select, &col)
                    {
                        notices.push(StreamNotice::RuleFailed {
                            topic: format!("{} ({reason})", t.wire()),
                        });
                        continue;
                    }
                    if let Some(rid) = &t.record_id {
                        let ctx = identity.auth_ctx();
                        if state
                            .records_repo()
                            .get_record(&t.collection, rid, None, &ctx)
                            .await
                            .is_err()
                        {
                            notices.push(StreamNotice::TopicForbidden { topic: t.wire() });
                            continue;
                        }
                    }
                    Some(col)
                }
                Err(_) => {
                    notices.push(StreamNotice::TopicForbidden { topic: t.wire() });
                    continue;
                }
            }
        };

        let rule = match &collection {
            None => crate::auth::SubscriptionRule::AllowAll, // wildcard is admin-only (checked above)
            Some(col) => match compile_subscription_rule(col, &identity) {
                Ok(rule) => rule,
                Err(RuleError::Forbidden) => {
                    notices.push(StreamNotice::TopicForbidden { topic: t.wire() });
                    continue;
                }
                Err(_) => {
                    notices.push(StreamNotice::RuleFailed { topic: t.wire() });
                    continue;
                }
            },
        };

        entries.push(TopicAuthorization {
            topic: t.clone(),
            rule,
            collection,
        });
    }

    // Warn on HTTP/1.1 only; HTTP/2 removes the 6-stream browser cap.
    if req.version() != Version::HTTP_2 && entries.len() > 1 {
        notices.push(StreamNotice::ProtocolDegraded {
            detail: "HTTP/1.1: browsers cap SSE at 6 connections per origin; use HTTP/2".into(),
        });
    }

    let auth = AuthorizedStream {
        entries,
        is_admin: identity.is_admin(),
        auth_id: identity.user_id.clone(),
    };

    let stream = build_stream(
        auth,
        events,
        notices,
        high_water,
        replay,
        state.config.max_queue_depth,
        state.db.clone(),
        guard,
    );

    //  7. response
    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(state.config.heartbeat_secs))
            .text("keepalive"),
    );

    let mut res = sse.into_response();
    res.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    // `Connection` is forbidden on HTTP/2; only send it for HTTP/1.1.
    if req.version() != Version::HTTP_2 {
        res.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    }
    res
}

const REPLAY_LIMIT: i64 = 1000;

/// Resolve the resume cursor and read the bounded replay window.
/// Returns `(high_water, notices, replay)`.
async fn resolve_cursor(
    db: &Pool<Postgres>,
    requested: Option<i64>,
) -> Result<(i64, Vec<StreamNotice>, Vec<ChangeEvent>), APIError> {
    let oldest: Option<i64> = sqlx::query_scalar("SELECT MIN(id) FROM _crabbase_outbox")
        .fetch_one(db)
        .await
        .map_err(|e| internal(e))?;
    let newest: i64 = sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(id) FROM _crabbase_outbox")
        .fetch_one(db)
        .await
        .map_err(|e| internal(e))?
        .unwrap_or(0);
    let oldest = oldest.unwrap_or(0);

    // No cursor: start from now. Do not replay the database history.
    let Some(cursor) = requested else {
        return Ok((newest, Vec::new(), Vec::new()));
    };

    // Cursor from the future (restored backup / fresh outbox): do not rewind silently.
    if cursor > newest {
        return Ok((
            newest,
            vec![StreamNotice::CursorTooOld {
                oldest_available: oldest,
            }],
            Vec::new(),
        ));
    }

    // Cursor older than the retention window: physically gone.
    if oldest > 0 && cursor < oldest - 1 {
        return Ok((
            newest,
            vec![StreamNotice::CursorTooOld {
                oldest_available: oldest,
            }],
            Vec::new(),
        ));
    }

    // Fetch LIMIT + 1 so a too-large gap is detected instead of silently truncated.
    let rows = sqlx::query(
        "SELECT id, collection, op, record_id, record, old_record, committed_at, origin
         FROM _crabbase_outbox
         WHERE id > $1 AND id <= $2
         ORDER BY id
         LIMIT $3",
    )
    .bind(cursor)
    .bind(newest)
    .bind(REPLAY_LIMIT + 1)
    .fetch_all(db)
    .await
    .map_err(|e| internal(e))?;

    if rows.len() as i64 > REPLAY_LIMIT {
        return Ok((
            newest,
            vec![StreamNotice::ReplayTooLarge { count: rows.len() }],
            Vec::new(),
        ));
    }

    let events: Vec<ChangeEvent> = rows.iter().map(row_to_event).collect();
    Ok((newest, Vec::new(), events))
}

fn internal(err: sqlx::Error) -> APIError {
    APIError::Internal {
        message: "realtime query failed".into(),
        details: serde_json::json!(err.to_string()),
    }
}

/// Releases the connection slot on every exit path. Held by the stream task
/// for the whole connection lifetime.
pub(crate) struct ConnectionGuard(Arc<Hub>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.release_connection();
    }
}

pub async fn stats(State(state): State<RealtimeState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "connections": state.hub.connection_count(),
        "max_connections": state.config.max_connections,
    }))
}
