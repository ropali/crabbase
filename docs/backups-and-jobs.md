# Backups & cron jobs

Crabbase has a built-in job queue and scheduler — no Redis and no external cron
needed. Jobs run inside the Crabbase binary (`serve` and `admin` start them by
default; `crabbase worker` runs only the background runtime). Backups are a
built-in job.

You can manage everything from the dashboard (**Settings → Backups**,
**Settings → Crons**, **Jobs**, **Backups**) or the admin API below.

All endpoints in this guide require a **superuser** bearer token:

```sh
TOKEN=$(curl -s -X POST http://localhost:8989/api/auth/_superusers/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"admin@crabbase.local","password":"admin123"}' \
  | jq -r .tokens.accessToken)
```

## Built-in scheduled tasks

Schedules use UTC. Times shown are defaults.

| Name | What it does | Default schedule | Enabled |
|---|---|---|---|
| `db.backup` | Creates a database backup (`backup.create`) | Daily 02:00 | No — enable it |
| `backups.prune` | Deletes old backups, keeping the newest successful one (`keepDays: 14`) | Daily 04:00 | Yes |
| `logs.cleanup` | Deletes audit log rows older than `olderThanDays: 30` | Daily 03:00 | Yes |
| `jobs.cleanup` | Deletes finished/failed job rows older than `olderThanDays: 7` | Daily 03:30 | Yes |
| `otp.cleanup` | Deletes expired one-time codes and refresh tokens | Every 15 min | Yes |
| `db.vacuum` | Runs `VACUUM (ANALYZE)` | Sunday 05:00 | Yes |
| `realtime.maintenance` | Maintains realtime event retention | Hourly | Yes |

You can inspect and change schedules under **Settings → Crons** or
`GET/PATCH /api/crons`.

---

## Backups

### Prerequisites

- `pg_dump` must be installed on the machine running Crabbase, matching your
  PostgreSQL server's major version (e.g. `postgresql-client-16`). Startup
  checks this and refuses to start with a clear error if it is missing or too
  old.
- Choose where backups are stored:
  - **Local disk** (default: `./backups`): needs enough free space and
    persistence (a Docker volume or host mount).
  - **S3-compatible storage**: configure **Settings → Storage** first, then set
    `storageType: "s3"` in backup settings.

### Backup settings

Read current settings:

```sh
curl http://localhost:8989/api/settings/backups -H "Authorization: Bearer $TOKEN"
```

Defaults (partial JSON is valid; missing keys keep defaults):

```json
{
  "enabled": true,
  "dir": "./backups",
  "storageType": "local",
  "pgDumpPath": "pg_dump",
  "retentionDays": 14,
  "maxConcurrent": 1,
  "dumpSchema": false,
  "schema": "crabbase"
}
```

Update:

```sh
curl -X POST http://localhost:8989/api/settings/backups \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "enabled": true,
    "storageType": "local",
    "dir": "./backups",
    "retentionDays": 14,
    "maxConcurrent": 1
  }'
```

- `storageType`: `"local"` or `"s3"`. Old `"cloud"` values are treated as `"s3"`.
- Backup settings are read at the start of each backup/prune job, so changes
  apply to the next run.
- Set `dumpSchema: true` to dump only the configured `schema` instead of the
  whole database.
- `enabled: false` makes backup jobs fail with a clear "backups disabled"
  message; scheduled backups are additionally controlled by the `db.backup`
  cron being enabled.

### Taking and managing backups

Enable scheduled backups (dashboard or API):

```sh
# Find the cron id, then enable it (PATCH accepts schedule/enabled)
curl http://localhost:8989/api/crons -H "Authorization: Bearer $TOKEN"
curl -X PATCH http://localhost:8989/api/crons/<cron-id> \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"enabled": true, "schedule": "0 2 * * *"}'
```

Run a backup immediately:

```sh
curl -X POST http://localhost:8989/api/backups \
  -H "Authorization: Bearer $TOKEN"
```

This returns `202 Accepted` and queues a `backup.create` job. Track progress via
the returned job or `GET /api/backups`.

| Method | Path | Notes |
|---|---|---|
| `GET` | `/api/backups` | Paginated backup catalog |
| `POST` | `/api/backups` | Queue a manual backup (`202`) |
| `GET` | `/api/backups/{id}/download` | Download the dump; `409` until completed |
| `DELETE` | `/api/backups/{id}` | Delete the backup record, then the file |

### Retention policy

`backups.prune` runs daily at 04:00 UTC (`keepDays: 14` by default). It deletes
completed backups older than the window **except the newest successful backup**,
so you never prune your only good copy. Records are deleted before files.

Backups contain the entire database — including password hashes and secret
settings. Store them encrypted/access-controlled and treat downloads as
sensitive.

---

## Restoring a backup

Restoring over a live database from the dashboard is intentionally unsupported.
Restore into a fresh database, validate it, then point Crabbase at it.

```bash
# 1. Download the backup file from Backups in the dashboard or via
#    GET /api/backups/{id}/download, then inspect it:
pg_restore --list backups/crabbase-20261030T020000Z-<id>.dump

# 2. Restore into a scratch database:
createdb -h localhost -U postgres crabbase_restore
pg_restore -h localhost -U postgres -d crabbase_restore \
  --no-owner --no-privileges --exit-on-error \
  backups/crabbase-20261030T020000Z-<id>.dump

# 3. Check the restore:
psql -h localhost -U postgres -d crabbase_restore -c \
  "SELECT count(*) FROM _collections;"
psql -h localhost -U postgres -d crabbase_restore -c \
  "SELECT count(*) FROM _superusers;"

# 4. Stop Crabbase, update [database] in crabbase.toml to use crabbase_restore
#    (or rename the databases), then start Crabbase again.
```

- Never run `pg_restore --clean` against a live Crabbase database.
- If the dump was schema-scoped (`dumpSchema: true`), add `--schema=crabbase`
  (or your configured schema) to `pg_restore`.
- Keep a copy of the old database until you have verified the restored one.

---

## Cron schedules and jobs

### Schedules

- All schedules are 5-field cron expressions in **UTC** (`minute hour day month weekday`).
- A schedule is computed from database time; missed runs are skipped (no burst
  of catch-up jobs after downtime).
- Only one queued/running job is allowed per cron at a time; a "Run now" while
  one is active returns `409 Conflict`.

### Cron API

| Method | Path | Notes |
|---|---|---|
| `GET` | `/api/crons` | List schedules with `nextRun`, `lastStatus`, `lastError` |
| `PATCH` | `/api/crons/{id}` | Update `schedule` and/or `enabled`; invalid expressions return `400` |
| `POST` | `/api/crons/{id}/run` | Queue immediately (`202`); `409` if already queued/running |

### Jobs API

| Method | Path | Notes |
|---|---|---|
| `GET` | `/api/jobs?status=failed&kind=backup.create` | List/filter jobs |
| `GET` | `/api/jobs/{id}` | Job details, including `lastError` |

### Job runtime settings

Job runtime settings are stored in the database and read at **process start** —
restart Crabbase after changing them:

```sh
curl http://localhost:8989/api/settings/jobs -H "Authorization: Bearer $TOKEN"
```

```json
{
  "enabled": true,
  "worker": true,
  "scheduler": true,
  "tickSeconds": 30,
  "leaseSeconds": 900,
  "concurrency": 1
}
```

Save changes with `POST /api/settings/jobs` using the same shape.

- **API replicas:** on public `serve` instances, set `worker: false` and
  `scheduler: false` if you run a dedicated worker; keep them `true` on one
  instance or run `crabbase worker`.
- **Dedicated worker:** start `crabbase worker --config crabbase.toml` and raise
  `concurrency` as needed. `pg_dump` is I/O-heavy — don't over-subscribe it.
- Besides expired OTPs, `otp.cleanup` also removes expired refresh tokens in
  batches without invalidating still-valid child tokens.
- `jobs.cleanup` never deletes queued/running jobs and only removes terminal
  (`succeeded`/`failed`/`cancelled`) rows older than `olderThanDays`.

---

## Operations

### Check queue health

Use the dashboard (Jobs page) or the API:

```sh
curl "http://localhost:8989/api/jobs?status=failed" \
  -H "Authorization: Bearer $TOKEN"
```

If you need to inspect the database directly:

```sql
-- Running jobs whose lease expired (the reaper will requeue these automatically)
SELECT id, kind, attempts, locked_by, locked_until, last_error
FROM _jobs
WHERE status = 'running' AND locked_until < now();

-- Queue summary
SELECT
    count(*) FILTER (WHERE status = 'queued')    AS queued,
    count(*) FILTER (WHERE status = 'running')   AS running,
    count(*) FILTER (WHERE status = 'failed')    AS failed,
    min(run_at) FILTER (WHERE status = 'queued') AS oldest_queued
FROM _jobs;
```

To force a stuck job back into the queue:

```sql
UPDATE _jobs
SET status = 'queued', locked_by = NULL, locked_until = NULL, run_at = now()
WHERE id = '<uuid>';
```

Alert on: oldest queued job older than 5 minutes, increasing failed jobs, or no
successful backup for more than twice the backup interval.

### Scaling multiple instances

- Running multiple schedulers/workers is safe: jobs are claimed atomically, and
  cron dispatch is deduplicated.
- Local backups depend on the dump file being on the node serving a download.
  Use S3 storage or a shared volume if downloads should work from any replica.
- S3 backups can be downloaded and pruned from any replica with the same storage
  configuration.

### Troubleshooting

| Symptom | Check |
|---|---|
| Startup fails on `pg_dump` preflight | Install `postgresql-client` matching the Postgres server major version (or set `pgDumpPath`) |
| Backup job fails with "backups are disabled" | `enabled` is false in backup settings |
| Manual backup does nothing | Enable `db.backup` / check `GET /api/crons` and job result for errors |
| Download returns `409` | The backup is still running or failed; check `GET /api/backups/{id}` / job error |
| `403` on backup/cron/job endpoints | You need a superuser token (`_superusers`) |
| Cron doesn't run | Check `jobs.enabled`, `worker`, and `scheduler` settings, then restart the process |

## Related docs

- [Settings & email](settings-email.md)
- [Logging](logging.md) — audit logs and `logs.cleanup`
- [Realtime (SSE)](realtime.md) — realtime maintenance and retention
