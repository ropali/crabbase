use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Row, Transaction, postgres::PgRow};

pub const NOTIFY_CHANNEL: &str = "crabbase_cdc";

/// Which collection instance produced a change. Useful for filtering admin
/// streams and for suppressing self-generated noise in tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// A client called the REST API.
    Api,
    /// An admin used the dashboard.
    Admin,
    /// Raw SQL. We cannot know the caller.
    Sql,
    /// A future background job.
    Hook,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Origin::Api => "api",
            Origin::Admin => "admin",
            Origin::Sql => "sql",
            Origin::Hook => "hook",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Op {
    Insert,
    Update,
    Delete,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Op::Insert => "INSERT",
            Op::Update => "UPDATE",
            Op::Delete => "DELETE",
        }
    }
}

/// One committed change to one row. This is the unit the whole pipeline speaks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeEvent {
    /// Monotonic cursor. Also the replay token.
    pub id: i64,
    pub collection: String,
    pub op: Op,
    pub record_id: Option<String>,
    /// The new row for INSERT/UPDATE; the deleted row for DELETE.
    pub record: Option<serde_json::Value>,
    /// The previous row for UPDATE/DELETE.
    pub old_record: Option<serde_json::Value>,
    pub committed_at: chrono::DateTime<chrono::Utc>,
    pub origin: Origin,
}

impl ChangeEvent {
    /// The row this event is *about*, whichever side of the change carries it.
    /// Authorization rules should be evaluated against this.
    pub fn effective_record(&self) -> Option<&serde_json::Value> {
        match self.op {
            Op::Insert | Op::Update => self.record.as_ref(),
            // For DELETE, `record` holds the row as it was. Falls back to old_record
            // so a rule that only populated old_record still works.
            Op::Delete => self.record.as_ref().or(self.old_record.as_ref()),
        }
    }

    /// A synthetic marker emitted by `truncate` (no row payload, DELETE op).
    pub fn is_collection_resync(&self) -> bool {
        self.op == Op::Delete && self.record.is_none() && self.old_record.is_none()
    }
}

/// Decode one `_crabbase_outbox` row. Used by both the reader and the SSE
/// replay query so the two paths cannot drift.
pub fn row_to_event(row: &PgRow) -> ChangeEvent {
    ChangeEvent {
        id: row.try_get("id").unwrap_or_default(),
        collection: row.try_get("collection").unwrap_or_default(),
        op: match row.try_get::<String, _>("op").unwrap_or_default().as_str() {
            "INSERT" => Op::Insert,
            "UPDATE" => Op::Update,
            _ => Op::Delete,
        },
        record_id: row.try_get("record_id").unwrap_or_default(),
        record: row.try_get("record").unwrap_or_default(),
        old_record: row.try_get("old_record").unwrap_or_default(),
        committed_at: row
            .try_get::<chrono::DateTime<chrono::Utc>, _>("committed_at")
            .unwrap_or_else(|_| chrono::Utc::now()),
        origin: match row
            .try_get::<String, _>("origin")
            .unwrap_or_default()
            .as_str()
        {
            "admin" => Origin::Admin,
            "hook" => Origin::Hook,
            "sql" => Origin::Sql,
            _ => Origin::Api,
        },
    }
}

/// Writes change events. Every method takes the caller's transaction so the
/// event and the row change commit or roll back together.
#[derive(Debug, Clone, Default)]
pub struct RealtimeSink {
    /// When false, every emit is a no-op. Lets you disable realtime per
    /// deployment without changing call sites.
    enabled: bool,
}

impl RealtimeSink {
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    pub fn disabled() -> Self {
        Self { enabled: false }
    }

    /// Emit one change event inside an existing transaction.
    ///
    /// `NOTIFY` is issued here rather than at commit time. Postgres delivers
    /// notifications only on COMMIT, so a rolled-back write produces no
    /// notification -- and because the outbox INSERT is in the same
    /// transaction, there is no orphan row either.
    pub async fn emit(
        &self,
        conn: &mut PgConnection,
        collection: &str,
        op: Op,
        record_id: Option<&str>,
        record: Option<&serde_json::Value>,
        old_record: Option<&serde_json::Value>,
        origin: Origin,
    ) -> Result<(), sqlx::Error> {
        if !self.enabled {
            return Ok(());
        }

        self.insert_row(conn, collection, op, record_id, record, old_record, origin)
            .await?;

        // The payload is only a wakeup hint. The reader fetches the real rows
        // from the outbox. Notifications fold within a transaction and are
        // bounded at 8000 bytes, so they are never the source of truth.
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(NOTIFY_CHANNEL)
            .bind(collection)
            .execute(&mut *conn)
            .await?;

        Ok(())
    }

    /// Emit many events for one transaction, with a single NOTIFY at the end.
    pub async fn emit_batch(
        &self,
        conn: &mut PgConnection,
        collection: &str,
        events: &[(
            Op,
            Option<String>,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
        )],
        origin: Origin,
    ) -> Result<(), sqlx::Error> {
        if !self.enabled || events.is_empty() {
            return Ok(());
        }
        for (op, record_id, record, old) in events {
            self.insert_row(
                conn,
                collection,
                *op,
                record_id.as_deref(),
                record.as_ref(),
                old.as_ref(),
                origin,
            )
            .await?;
        }
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(NOTIFY_CHANNEL)
            .bind(collection)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// Row insert without the wakeup notification.
    async fn insert_row(
        &self,
        conn: &mut PgConnection,
        collection: &str,
        op: Op,
        record_id: Option<&str>,
        record: Option<&serde_json::Value>,
        old_record: Option<&serde_json::Value>,
        origin: Origin,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"
            INSERT INTO _crabbase_outbox
                (collection, op, record_id, record, old_record, origin)
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(collection)
        .bind(op.as_str())
        .bind(record_id)
        .bind(record)
        .bind(old_record)
        .bind(origin.as_str())
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    /// Emit a synthetic collection-level resync marker (truncate). Subscribers
    /// refetch instead of receiving one event per deleted row.
    pub async fn resync(
        &self,
        conn: &mut PgConnection,
        collection: &str,
    ) -> Result<(), sqlx::Error> {
        if !self.enabled {
            return Ok(());
        }
        emit_collection_resync(conn, collection).await
    }
}

/// Helper for the common "inside a sqlx Transaction" case.
impl RealtimeSink {
    pub async fn emit_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        collection: &str,
        op: Op,
        record_id: Option<&str>,
        record: Option<&serde_json::Value>,
        old_record: Option<&serde_json::Value>,
        origin: Origin,
    ) -> Result<(), sqlx::Error> {
        self.emit(
            &mut *tx, collection, op, record_id, record, old_record, origin,
        )
        .await
    }
}

/// Emit a single synthetic resync marker for a collection (used by truncate).
/// Subscribers refetch instead of receiving one DELETE per removed row.
pub async fn emit_collection_resync(
    conn: &mut PgConnection,
    collection: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO _crabbase_outbox
            (collection, op, record_id, record, old_record, origin)
        VALUES ($1, 'DELETE', NULL, NULL, NULL, 'api')
        "#,
    )
    .bind(collection)
    .execute(&mut *conn)
    .await?;

    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(NOTIFY_CHANNEL)
        .bind(collection)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(
        op: Op,
        record: Option<serde_json::Value>,
        old: Option<serde_json::Value>,
    ) -> ChangeEvent {
        ChangeEvent {
            id: 1,
            collection: "notes".to_string(),
            op,
            record_id: Some("r1".to_string()),
            record,
            old_record: old,
            committed_at: chrono::Utc::now(),
            origin: Origin::Api,
        }
    }

    #[test]
    fn effective_record_picks_the_right_side_of_a_change() {
        let row = json!({"id": "r1", "title": "x"});
        assert_eq!(
            event(Op::Insert, Some(row.clone()), None)
                .effective_record()
                .unwrap()["title"],
            "x"
        );
        assert_eq!(
            event(Op::Update, Some(row.clone()), Some(json!({"title": "old"})))
                .effective_record()
                .unwrap()["title"],
            "x"
        );
        assert_eq!(
            event(Op::Delete, Some(row.clone()), Some(row.clone()))
                .effective_record()
                .unwrap()["title"],
            "x"
        );
        // Delete falls back to old_record when record is absent.
        assert_eq!(
            event(Op::Delete, None, Some(row.clone()))
                .effective_record()
                .unwrap()["title"],
            "x"
        );
    }

    #[test]
    fn truncate_marker_is_recognized() {
        assert!(event(Op::Delete, None, None).is_collection_resync());
        assert!(!event(Op::Delete, Some(json!({})), Some(json!({}))).is_collection_resync());
        assert!(!event(Op::Insert, None, None).is_collection_resync());
    }
}
