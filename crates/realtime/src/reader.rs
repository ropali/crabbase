use std::time::Duration;

use sqlx::postgres::{PgListener, PgPool, PgPoolOptions};

use crate::outbox::{ChangeEvent, NOTIFY_CHANNEL, row_to_event};

pub struct CdcReaderConfig {
    pub batch_size: i64,
    pub poll_interval: Duration,
    pub poll_jitter: Duration,
}

impl Default for CdcReaderConfig {
    fn default() -> Self {
        Self {
            batch_size: 500,
            poll_interval: Duration::from_secs(1),
            poll_jitter: Duration::from_millis(250),
        }
    }
}

pub struct CdcReader {
    pool: PgPool,
    /// A dedicated pool. LISTEN is session state and cannot live on a pooled
    /// connection that gets handed to other queries - it would break under
    /// PgBouncer transaction mode AND leak listeners across borrowers.
    listener_pool: PgPool,
    tx: tokio::sync::broadcast::Sender<ChangeEvent>,
    cfg: CdcReaderConfig,
}

impl CdcReader {
    pub fn new(
        pool: PgPool,
        tx: tokio::sync::broadcast::Sender<ChangeEvent>,
        cfg: CdcReaderConfig,
    ) -> Self {
        let listener_pool = PgPoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .connect_lazy_with(pool.connect_options().as_ref().clone());
        Self {
            pool,
            listener_pool,
            tx,
            cfg,
        }
    }

    /// Run until cancelled. Keeps one listener for the process lifetime and
    /// reconnects in place (`PgListener` reconnects on `recv` errors when its
    /// `eager_reconnect` is enabled, which is the default).
    pub async fn run(self, shutdown: tokio_util::sync::CancellationToken) {
        // Cold start: begin at the newest row, do not replay history. Clients
        // reconnect with their own Last-Event-ID and replay from the outbox.
        let mut last_seen = current_max_id(&self.pool).await.unwrap_or(0);

        'outer: loop {
            let mut listener = match PgListener::connect_with(&self.listener_pool).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::warn!(error = %e, "cdc listener connect failed; retrying");
                    tokio::select! {
                        _ = shutdown.cancelled() => break 'outer,
                        _ = tokio::time::sleep(Duration::from_secs(2)) => continue 'outer,
                    }
                }
            };
            if let Err(e) = listener.listen(NOTIFY_CHANNEL).await {
                tracing::warn!(error = %e, "LISTEN failed; retrying");
                let _ =
                    tokio::time::timeout(self.cfg.poll_interval + jitter(), listener.recv()).await;
                continue 'outer;
            }
            tracing::info!(channel = NOTIFY_CHANNEL, "cdc listener established");

            loop {
                // Wake on NOTIFY, bounded by a jittered poll as the safety net
                // for a dropped notification or lost connection.
                tokio::select! {
                    _ = shutdown.cancelled() => break 'outer,
                    _ = tokio::time::timeout(
                        self.cfg.poll_interval + jitter(),
                        listener.recv(),
                    ) => {}
                }

                // Drain until behind. Bounded per query so a huge backlog cannot
                // starve the runtime.
                loop {
                    let rows = match self.fetch_batch(last_seen, self.cfg.batch_size).await {
                        Ok(r) => r,
                        Err(e) => {
                            tracing::error!(error = %e, "cdc reader iteration failed");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            break;
                        }
                    };
                    if rows.is_empty() {
                        break;
                    }
                    last_seen = rows.last().map(|e| e.id).unwrap_or(last_seen);
                    for ev in rows {
                        // NoReceivers just means nobody is subscribed right now,
                        // which is normal during a quiet period. Not an error.
                        let _ = self.tx.send(ev);
                    }
                }
            }
        }
    }

    async fn fetch_batch(
        &self,
        after_id: i64,
        limit: i64,
    ) -> Result<Vec<ChangeEvent>, sqlx::Error> {
        let rows = sqlx::query(
            r#"
            SELECT id, collection, op, record_id, record, old_record, committed_at, origin
            FROM _crabbase_outbox
            WHERE id > $1
            ORDER BY id
            LIMIT $2
            "#,
        )
        .bind(after_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows.iter().map(row_to_event).collect())
    }
}

async fn current_max_id(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(id), 0) FROM _crabbase_outbox")
        .fetch_one(pool)
        .await
}

fn jitter() -> Duration {
    use rand::Rng;
    let mut rng = rand::rng();
    Duration::from_millis(rng.random_range(0..250))
}
