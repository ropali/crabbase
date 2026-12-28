use sqlx::PgPool;

/// The advisory lock key that serializes concurrent partition creation across
/// replicas (`CREATE TABLE ... PARTITION OF` takes an ACCESS EXCLUSIVE lock on
/// the parent).
const PARTITION_LOCK_KEY: i64 = 0xC2AB_0001;

/// Create today's outbox partition. Idempotent.
pub async fn ensure_partitions(pool: &PgPool) -> Result<(), sqlx::Error> {
    // `CREATE TABLE ... PARTITION OF` takes an ACCESS EXCLUSIVE lock on the
    // parent; serialize concurrent replicas with a transaction-scoped advisory
    // lock. The lock is bound to this transaction's connection and released
    // automatically on commit or rollback, so it can never leak into a pooled
    // connection.
    let mut tx = pool.begin().await?;

    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(PARTITION_LOCK_KEY)
        .execute(&mut *tx)
        .await?;

    let start = chrono::Utc::now().date_naive();
    let end = start.succ_opt().unwrap_or(start);

    sqlx::query(&format!(
        "CREATE TABLE IF NOT EXISTS _crabbase_outbox_{}
         PARTITION OF _crabbase_outbox
         FOR VALUES FROM ('{start}') TO ('{end}')",
        start.format("%Y%m%d")
    ))
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// Drop daily outbox partitions older than `retention_days`. Returns the
/// number of partitions dropped.
pub async fn purge_expired(pool: &PgPool, retention_days: u32) -> Result<i32, sqlx::Error> {
    let retain = format!("{} days", retention_days.max(1));
    sqlx::query_scalar::<_, i32>("SELECT crabbase_realtime_purge($1::interval)")
        .bind(retain)
        .fetch_one(pool)
        .await
}
