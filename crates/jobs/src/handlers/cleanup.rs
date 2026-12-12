use serde_json::{Value, json};
use tracing::info;

use crate::{
    handler::{JobContext, JobError, JobHandler},
    models::Job,
};

pub struct LogsCleanupHandler;

#[async_trait::async_trait]
impl JobHandler for LogsCleanupHandler {
    fn kind(&self) -> &'static str {
        "logs.cleanup"
    }

    async fn run(&self, ctx: &JobContext, job: &Job) -> Result<Value, JobError> {
        let older_than_days = job
            .payload
            .get("olderThanDays")
            .and_then(Value::as_i64)
            .unwrap_or(30)
            .max(1);

        // Logging can live in another schema or another database entirely, so
        // this deliberately opens the log connection instead of borrowing the
        // application pool.
        let Some(logs) = ctx.database.logs.as_ref() else {
            return Ok(json!({
                "olderThanDays": older_than_days,
                "deleted": 0,
                "skipped": "database logging is disabled",
            }));
        };

        let pool = crabbase_db::connection::pool(&logs.url, &logs.schema, 1)
            .map_err(|e| JobError::Retryable(e.to_string()))?;

        let table = format!(
            "{}.{}",
            crabbase_core::utils::string_utils::quote_ident(&logs.schema),
            crabbase_core::utils::string_utils::quote_ident("_logs"),
        );

        let result = sqlx::query(&format!(
            "DELETE FROM {table} WHERE created < now() - $1 * interval '1 day'"
        ))
        .bind(older_than_days)
        .execute(&pool)
        .await
        .map_err(|e| JobError::Retryable(e.to_string()))?;

        let deleted = result.rows_affected();
        pool.close().await;

        info!(
            target: "crabbase_jobs::cleanup",
            action = "logs.cleanup",
            older_than_days = %older_than_days,
            deleted = %deleted,
            outcome = "success",
            "audit log retention"
        );

        Ok(json!({
            "olderThanDays": older_than_days,
            "deleted": deleted,
        }))
    }
}

pub struct JobsCleanupHandler;

#[async_trait::async_trait]
impl JobHandler for JobsCleanupHandler {
    fn kind(&self) -> &'static str {
        "jobs.cleanup"
    }

    async fn run(&self, ctx: &JobContext, job: &Job) -> Result<Value, JobError> {
        let older_than_days = job
            .payload
            .get("olderThanDays")
            .and_then(Value::as_i64)
            .unwrap_or(30)
            .max(1);

        // Only terminal rows are eligible; queued and running work must stay.
        // Recent rows are kept so failures remain inspectable for a while.
        let result = sqlx::query(
            r#"
            DELETE FROM _jobs
            WHERE status IN ('succeeded', 'failed', 'cancelled')
              AND COALESCE(finished, created) < now() - $1 * interval '1 day'
            "#,
        )
        .bind(older_than_days)
        .execute(&ctx.pool)
        .await
        .map_err(|e| JobError::Retryable(e.to_string()))?;

        let deleted = result.rows_affected();

        info!(
            target: "crabbase_jobs::cleanup",
            action = "jobs.cleanup",
            older_than_days = %older_than_days,
            deleted = %deleted,
            outcome = "success",
            "terminal job retention"
        );

        Ok(json!({
            "olderThanDays": older_than_days,
            "deleted": deleted,
        }))
    }
}

pub struct OtpCleanupHandler;

/// Rows removed per statement. Keeps the deletes short so they never hold a
/// long lock on `_refresh_tokens` while sessions are rotating.
const TOKEN_CLEANUP_BATCH: i64 = 1000;

/// Batches per run. A large backlog drains over a few 15-minute ticks instead
/// of one long transaction; each run still bounds its own work.
const TOKEN_CLEANUP_MAX_BATCHES: usize = 10;

#[async_trait::async_trait]
impl JobHandler for OtpCleanupHandler {
    fn kind(&self) -> &'static str {
        "otp.cleanup"
    }

    async fn run(&self, ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        let result = sqlx::query(
            "DELETE FROM _otps WHERE created + COALESCE(valid_for, 300) * interval '1 second' < now()",
        )
        .execute(&ctx.pool)
        .await
        .map_err(|e| JobError::Retryable(e.to_string()))?;

        let deleted = result.rows_affected();
        let refresh_tokens_deleted = purge_expired_refresh_tokens(&ctx.pool)
            .await
            .map_err(|e| JobError::Retryable(e.to_string()))?;

        info!(
            target: "crabbase_jobs::cleanup",
            action = "otp.cleanup",
            deleted = %deleted,
            refresh_tokens_deleted = %refresh_tokens_deleted,
            outcome = "success",
            "expired OTPs and refresh tokens deleted"
        );

        Ok(json!({
            "deleted": deleted,
            "refreshTokensDeleted": refresh_tokens_deleted,
        }))
    }
}

/// Delete expired refresh tokens, leaves first.
///
/// `_refresh_tokens.parent_id` is `ON DELETE CASCADE`, and rotation gives the
/// new token a fresh `expires_at` while the consumed parent keeps its old one.
/// Deleting an expired parent therefore cascades into tokens that are still
/// valid, logging users out early. Only delete expired rows without children;
/// an ancestor becomes a leaf on a later batch (or a later run) once its
/// children are gone.
async fn purge_expired_refresh_tokens(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    let mut total = 0;

    for _ in 0..TOKEN_CLEANUP_MAX_BATCHES {
        let result = sqlx::query(
            r#"
            DELETE FROM _refresh_tokens
            WHERE id IN (
                SELECT t.id
                FROM _refresh_tokens t
                WHERE t.expires_at < now()
                  AND NOT EXISTS (
                      SELECT 1 FROM _refresh_tokens c WHERE c.parent_id = t.id
                  )
                LIMIT $1
            )
            "#,
        )
        .bind(TOKEN_CLEANUP_BATCH)
        .execute(pool)
        .await?;

        let deleted = result.rows_affected();
        total += deleted;

        if deleted < TOKEN_CLEANUP_BATCH as u64 {
            break;
        }
    }

    Ok(total)
}

pub struct DbVacuumHandler;

#[async_trait::async_trait]
impl JobHandler for DbVacuumHandler {
    fn kind(&self) -> &'static str {
        "db.vacuum"
    }

    fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(60 * 60)
    }

    async fn run(&self, ctx: &JobContext, _job: &Job) -> Result<Value, JobError> {
        // VACUUM cannot run inside a transaction and cannot be a prepared
        // statement; `raw_sql` uses the simple protocol.
        sqlx::raw_sql("VACUUM (ANALYZE)")
            .execute(&ctx.pool)
            .await
            .map_err(|e| JobError::Retryable(e.to_string()))?;

        info!(
            target: "crabbase_jobs::cleanup",
            action = "db.vacuum",
            outcome = "success",
            "database vacuumed"
        );

        Ok(json!({ "status": "vacuumed" }))
    }
}
