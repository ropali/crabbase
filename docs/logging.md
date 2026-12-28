# Logging

Crabbase has three logging channels:

1. **Console (stdout)** — always on; filtered by `RUST_LOG`.
2. **JSON files** — optional daily rotating files on disk.
3. **Database audit log** — optional `_logs` table in PostgreSQL, browsable in
   the dashboard's **Logs** page and via the Logs API.

You can use any combination. File/database logging is opt-in; console logging
always works.

---

## Console logging

Logs go to stdout. Control verbosity with `RUST_LOG` (default `info`):

```sh
RUST_LOG=info make serve
RUST_LOG=debug make serve
```

In containers, this is usually all you need — let the platform collect stdout
and handle rotation/shipping.

## JSON file logging

Enable daily rotating JSON files when you want local files (or a local shipper):

```toml
[logging.file]
enabled = true
dir = "logs"        # relative to the working directory, or absolute
max_files = 7       # keep the newest 7 daily files
```

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Turn on JSON file logging |
| `dir` | `"logs"` | Output directory (`app.log.YYYY-MM-DD` files) |
| `max_files` | `7` | Number of daily files to keep; must be > 0 |

- Files rotate daily in UTC; older files beyond `max_files` are deleted.
- `RUST_LOG_FILE` sets the file log level independently of `RUST_LOG`.
- If the directory cannot be created, Crabbase logs a warning and keeps running
  with console logging only.
- In containers, prefer stdout unless you mount `dir` on a persistent volume.

---

## Database audit logging

### Step 1: create the log database (optional but recommended)

Keep audit logs separate from your application data. Crabbase creates the schema
and tables, but **does not create the database** — do that once yourself:

```sh
createdb -h localhost -U postgres cb_logs
```

If the configured log database doesn't exist, startup stops with an actionable
error showing the `CREATE DATABASE` command.

### Step 2: configure

```toml
[logging.database]
enabled = true

host     = "localhost"
port     = 5432
user     = "postgres"
password = "postgres"   # or $LOG_DB_PASSWORD
database = "cb_logs"
schema   = "logs"

batch_size           = 100
flush_interval_ms    = 250
queue_capacity       = 8192
pool_max_connections = 2
insert_timeout_ms    = 2000
synchronous_commit   = false
min_level            = "warn"
```

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Turn on database audit logging |
| `host` / `port` / `user` / `password` / `database` | — | PostgreSQL connection for logs |
| `schema` | `"logs"` | Schema that holds `_logs` (created if missing) |
| `batch_size` | `100` | Events per insert batch |
| `flush_interval_ms` | `250` | Max time before a partial batch is flushed |
| `queue_capacity` | `8192` | Buffer size; when full, events are dropped rather than blocking requests |
| `pool_max_connections` | `2` | Connection pool size for logging |
| `insert_timeout_ms` | `2000` | Timeout per batch insert |
| `synchronous_commit` | `false` | Faster writes; last moments may be lost on OS crash if `false` |
| `min_level` | `"warn"` | Lowest event level persisted (`RUST_LOG` still controls console/file) |

`password` supports the `$ENV_VAR` syntax, e.g. `password = "$LOG_DB_PASSWORD"`.

### Where to put the log tables

| Layout | `database` | `schema` | Notes |
|---|---|---|---|
| Dedicated log database (recommended) | `cb_logs` | `logs` | Separate backups/retention/permissions; can move to another server later |
| Same database, separate schema | app DB | `logs` | Good minimum when you don't want another database |
| Same database, same schema as app | app DB | `crabbase` | Works, but mixes logs with application tables; not recommended |

### What gets recorded

Every API request writes one audit row, **except**:

- `/api/health`
- `/api/logs*`
- `/api/docs`
- `/api/openapi.json`
- CORS `OPTIONS` preflight requests
- Realtime SSE streams (`/api/realtime`, long-lived) are not covered by the
  request audit log

Whether an event is stored depends on `min_level`:

| Result | Level | Stored with default `"warn"`? |
|---|---|---|
| `2xx` / `3xx` successful requests | `INFO` | No |
| `4xx` errors and denials (`401`/`403`) | `WARN` | Yes |
| `5xx` server errors | `ERROR` | Yes |

- `min_level = "warn"` (default) keeps failures/denials without storing every
  routine request.
- `min_level = "info"` stores every successful request too — use this if the
  Logs page is your audit trail (and size retention accordingly).
- Background events from jobs/workers/bootstrap are also stored if they meet
  `min_level`.

Useful fields on each row:

| Field | Meaning |
|---|---|
| `severity`, `level` | `INFO` / `WARN` / `ERROR` |
| `action` | Resource + verb, e.g. `record.create`, `collection.truncate`, `auth.login` |
| `method`, `path` | Request method and URL |
| `status_code`, `duration_ms` | Response status and duration |
| `actor_id`, `actor_collection` | Authenticated user id and collection (when known) |
| `target_collection`, `target_id` | Path parameters identifying the target record/collection |
| `ip_address` | Client IP (`X-Forwarded-For`, then `X-Real-IP`, then socket IP) |
| `outcome` | `success`, `denied`, or `failure` |
| `data` | Extra context (route template, row counts, denial reason, etc.); sensitive keys are redacted |

Sensitive keys inside `data` are redacted automatically (`password`, `token`,
`secret`, `otp`, `authorization`, `api_key`), but log rows still contain user
IPs/emails/etc. Treat `_logs` as sensitive data.

---

## Reading the logs

Use the dashboard **Logs** page, or the admin-only API:

```sh
# Global log settings are required; data endpoints need a superuser token.
curl "http://localhost:8989/api/logs?page=1&per_page=50&range=24h&level=Error&search=record" \
  -H "Authorization: Bearer $TOKEN"

curl "http://localhost:8989/api/logs/stats?range=24h" \
  -H "Authorization: Bearer $TOKEN"
```

- `range` accepts `5m`, `15m`, `30m`, `1h`, `2h`, `6h`, `24h`, `7d`, `30d`, and
  `all`.
- `level` filters by severity; `search` does a text search; `superusers=true`
  filters to superuser actions.
- When database logging is disabled, these endpoints answer
  `{"enabled": false}` and the dashboard shows a setup hint.
- The Logs page polls periodically; with `min_level = "info"` those list calls
  also appear as log rows.

### Retention

The built-in `logs.cleanup` cron runs daily at 03:00 UTC and deletes rows older
than 30 days by default. Change the schedule via **Settings → Crons** or
`PATCH /api/crons/{id}`. Deleting rows does not immediately return disk space
to the OS; monitor table size and autovacuum.

Retention uses the same log database connection, so it works even when logs live
in a separate database/schema.

---

## Production checklist

### Permissions and storage

- Use a dedicated log database (`cb_logs`) or at minimum a dedicated schema.
- The log role needs `CONNECT` on the database; `CREATE` on the schema (schema
  creation happens on startup); and `SELECT`/`INSERT`/`DELETE` on `_logs` for
  writing, reading, and retention.
- Store the password via an environment variable (`$LOG_DB_PASSWORD`), not in
  plain text.
- Put the log database on a local/private network. A slow/unreachable log
  database should never stop the API — events beyond `queue_capacity` are
  dropped.
- Back up `_logs` separately if you need audit history; application backups only
  cover the app database unless you point them at the log database.
- Keep the log database in UTC for consistent timestamps/stats.

### Verbosity and volume

- Start with `min_level = "warn"` (failures/denials only). Switch to `"info"`
  when you need a full access trail, and plan storage for it.
- Avoid `debug`/`trace` in production; volume grows quickly.
- The defaults (`batch_size = 100`, `flush_interval_ms = 250`,
  `queue_capacity = 8192`) fit typical traffic. Increase `queue_capacity` for
  bursts; keep `batch_size` modest.
- Keep `synchronous_commit = false` for performance. Set it to `true` only if
  audit records must survive a power/OS crash; expect slower writes.
- Keep `pool_max_connections` small (2).

### Operations

- Watch stdout/console for dropped-event messages when the log database is
  unreachable.
- Test log database outages/permission changes in staging; confirm the Logs page
  still reports `enabled: false` vs. errors correctly.
- Graceful shutdown lets buffered audit events flush; give containers a
  termination grace period.
- Confirm startup shows the resolved target, e.g. `Log target: cb_logs/logs ✓`.

### Verification

```sh
psql "postgres://postgres:postgres@localhost:5432/cb_logs" \
  -c "SET search_path TO logs; SELECT count(*) FROM _logs;"
```

Trigger a login failure or failed request, then check that a `WARN` row appears
within a second or so.

---

## Troubleshooting

| Symptom | Check |
|---|---|
| Startup stops with "Cannot connect to the log database" | Create the database once (`CREATE DATABASE cb_logs`) or fix host/port/credentials |
| Dashboard Logs page says logging is not enabled | Set `[logging.database].enabled = true` and restart |
| Successful requests aren't showing up | Set `min_level = "info"` (default `"warn"` stores only 4xx/5xx) |
| `403` on `/api/logs` | Use a superuser token (`_superusers`) |
| Log DB unreachable but API works | Expected: log writes are best-effort and dropped when the queue fills; restore DB connectivity |
| No audit rows for realtime SSE | Realtime streams are not included in request audit logging |
