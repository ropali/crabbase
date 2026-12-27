//! Scheduled maintenance for the realtime outbox.
//!
//! `ensure_partitions` still runs at bootstrap so today's partition exists
//! before the first write; the hourly cron job keeps rolling partitions
//! forward and drops expired ones.

use serde_json::{Value, json};
use tracing::{error, info};

use crate::{
    handler::{JobContext, JobError, JobHandler},
    models::Job,
};

pub struct RealtimeMaintenanceHandler;

#[async_trait::async_trait]
impl JobHandler for RealtimeMaintenanceHandler {
    fn kind(&self) -> &'static str {
        "realtime.maintenance"
    }

    async fn run(&self, ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        let retention_days = ctx.realtime_retention_days.max(1);

        if let Err(e) = crabbase_realtime::maintenance::ensure_partitions(&ctx.pool).await {
            error!(error = %e, "outbox partition creation failed");
            return Err(JobError::Retryable(e.to_string()));
        }

        let partitions_dropped =
            crabbase_realtime::maintenance::purge_expired(&ctx.pool, retention_days)
                .await
                .map_err(|e| JobError::Retryable(e.to_string()))?;

        info!(
            target: "crabbase_jobs::realtime",
            action = "realtime.maintenance",
            retention_days = %retention_days,
            partitions_dropped = %partitions_dropped,
            outcome = "success",
            "outbox maintenance applied"
        );

        Ok(json!({
            "retentionDays": retention_days,
            "partitionsDropped": partitions_dropped,
        }))
    }
}
