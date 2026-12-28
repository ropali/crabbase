# Getting started

Crabbase is a self-hosted backend you run next to your PostgreSQL database. One
binary gives you:

- a REST API generated from collections you define
- JWT authentication and per-collection access rules
- file uploads (local disk or S3-compatible storage)
- realtime record changes over SSE
- an admin dashboard
- backups, cron jobs, and audit logging

You do **not** need to write backend code or edit config files for every
collection — almost everything is managed in the dashboard.

## What you need

1. **PostgreSQL 14+** — local, Docker, or a managed service (RDS, Neon,
   Supabase, Cloud SQL, …). Crabbase creates its tables automatically in a
   configured database/schema, but **does not create the database itself**.
2. **The Crabbase binary** — download a release for your OS/architecture, or
   [build from source](#building-from-source).
3. A browser for the dashboard (optional — everything is also available over
   the REST API).

---

## 1. Download Crabbase

Download the latest release archive for your platform from
<https://github.com/ropali/crabbase/releases/latest>:

```sh
mkdir crabbase && cd crabbase
# Extract the archive matching your OS/architecture, e.g.:
tar -xzf ~/Downloads/crabbase-v0.1.0-x86_64-unknown-linux-gnu.tar.gz --strip-components=1
```

The extracted folder contains the `crabbase` binary, `README.md`, `LICENSE`,
and `example.crabbase.toml`. Create your config:

```sh
cp example.crabbase.toml crabbase.toml
```

## 2. Prepare PostgreSQL

Create a database for Crabbase if you don't have one:

```sh
createdb -h localhost -U postgres crabbase
```

Need a quick local PostgreSQL for testing? Start one with Docker:

```sh
docker run -d --name crabbase-postgres \
  -e POSTGRES_USER=postgres \
  -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=crabbase \
  -p 5432:5432 postgres:16-alpine
```

For production, point Crabbase at your managed or self-hosted PostgreSQL and
use a dedicated user/database. The database user needs permission to create
tables (migrations run on startup).

## 3. Configure `crabbase.toml`

A minimal config looks like this:

```toml
[database]
host = "localhost"
port = 5432
user = "postgres"
password = "postgres"   # or "$DB_PASSWORD" to read from an environment variable
database = "crabbase"
schema = "crabbase"     # tables are created in this schema
max_connections = 10

[server]
host = "0.0.0.0"
port = 8989
max_request_body_mb = 100
# cors_origins = ["https://your-frontend.example.com"]

[admin]
host = "0.0.0.0"
port = 9898

# Initial superuser (created on first start if missing)
[[initial_users]]
email = "admin@crabbase.local"
name = "admin"
password = "admin123"
```

Important notes:

- **Change the default password** in `[[initial_users]]` before first start (or
  immediately in the dashboard afterwards). Editing this file later will not
  update an existing account.
- A password value starting with `$` is read from the environment, e.g.
  `password = "$DB_PASSWORD"`.
- `[server].cors_origins` is an allowlist of browser origins
  (`https://app.example.com`). Empty means allow any origin (`*`) — fine for
  local development, not for production.
- Optional settings for realtime (`[realtime]`), logging (`[logging]`), and
  local/S3 storage are documented in their guides; sensible defaults are used
  if omitted.

## 4. Start Crabbase

```sh
./crabbase admin --config crabbase.toml
```

`admin` starts the **dashboard and the full API** on `http://localhost:9898`.
On startup Crabbase connects to PostgreSQL, runs migrations automatically, and
creates any missing `[[initial_users]]` accounts.

Open <http://localhost:9898> and log in with the admin email/password from your
config.

> **Separating admin and public API (recommended for production):**
> run `./crabbase admin` on an internal port for yourself, and one or more
> `./crabbase serve --config crabbase.toml` instances (port `8989` by default)
> for your apps. They share the same PostgreSQL database, so changes made in the
> dashboard are immediately visible to all API instances.

## 5. Create your first collection

In the dashboard:

1. Click **Create Collection** in the sidebar.
2. Give it a name (e.g. `posts`), choose type **Base**, and add fields like
   `title` (PlainText) and `body` (RichText).
3. Save. A database table and REST endpoints now exist for `posts`.

By default, collections are **admin-only**. To let your app read or write
records, open the collection's **Edit Schema** drawer and set rules:

- `list_rule = ""` → anyone can list records
- `view_rule = ""` → anyone can read a single record
- `create_rule = ""` → anyone can create records
- or write an expression like `owner = @request.auth.id` to restrict by user

See [Collections & records → API rules](collections-and-records.md#api-rules)
for the full rule language.

## 6. Call the API from your app

The `admin` process serves the API on the same port as the dashboard (`9898`).
Get an access token and start using the generated endpoints:

```sh
# Log in as admin
TOKEN=$(curl -s -X POST http://localhost:9898/api/auth/_superusers/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"admin@crabbase.local","password":"admin123"}' \
  | jq -r .tokens.accessToken)

# Create a record (as admin; or set create_rule = "" for public writes)
curl -X POST http://localhost:9898/api/collections/posts/records \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"data":{"title":"Hello","body":"World"}}'

# List records (public if list_rule = "")
curl http://localhost:9898/api/collections/posts/records
```

If you also run `./crabbase serve`, use `http://localhost:8989` for the same
endpoints. Your app only needs the base URL, the collection endpoints, and auth
tokens from `/api/auth/...`.

## Next steps

| I want to… | Read |
|---|---|
| Define schemas, CRUD records, filter/sort/expand, write rules | [Collections & records](collections-and-records.md) |
| Add user accounts, login, refresh/logout, password reset | [Authentication](authentication.md) |
| Upload files and serve them (public or protected) | [Files & uploads](files-and-uploads.md) |
| Push live record changes to clients over SSE | [Realtime (SSE)](realtime.md) |
| Configure SMTP, app URL, email templates, storage | [Settings & email](settings-email.md) |
| Schedule and restore database backups, manage cron jobs | [Backups & cron jobs](backups-and-jobs.md) |
| Configure console, file, and database audit logs | [Logging](logging.md) |

---

## Production checklist

Before exposing Crabbase to real users:

- Change the default superuser password and use HTTPS behind a reverse proxy.
- Set `[server].cors_origins` to your real frontend origins.
- Back up the database — see [Backups & cron jobs](backups-and-jobs.md).
- Use S3-compatible storage or a shared volume if you run more than one
  Crabbase instance, since local uploaded files stay on one node.
- Review the production notes in [Realtime](realtime.md#production-deployment-checklist),
  [Files & uploads](files-and-uploads.md#limits-and-caveats), and
  [Logging](logging.md#production-checklist).
- Put `admin` on a private network and expose `serve` to public traffic.
- Use a dedicated PostgreSQL database/user with strong credentials.

---

## Configuration reference

| Section | Common options |
|---|---|
| `[database]` | `host`, `port`, `user`, `password`, `database`, `schema`, `max_connections` |
| `[server]` | `host`, `port` (API), `max_request_body_mb`, `cors_origins` |
| `[admin]` | `host`, `port` (dashboard + API) |
| `[[initial_users]]` | `email`, `name`, `password` (created on startup if missing) |
| `[realtime]` | `enabled`, `max_connections`, `max_queue_depth`, `broadcast_capacity`, `heartbeat_secs`, `retention_days` — see [Realtime](realtime.md#configuration) |
| `[logging.file]` | `enabled`, `dir`, `max_files` — see [Logging](logging.md#json-file-logging) |
| `[logging.database]` | `enabled`, connection info, `min_level` — see [Logging](logging.md#database-audit-logging) |

Environment variables: any `password` starting with `$` is read from the
environment at startup (startup fails clearly if unset). Logging verbosity for
console output is controlled by `RUST_LOG` (default `info`).

## Troubleshooting

| Problem | Check |
|---|---|
| `Cannot connect to Postgres` | Host/port/user/password/database in `[database]`; database exists and PostgreSQL is running |
| `env variable ... not set` | A `$VAR` password reference points at an unset environment variable |
| Config error about invalid TOML / missing sections | `[database]`, `[server]`, and `[admin]` are required |
| Port already in use | Change `[server].port` or `[admin].port` |
| Login fails | Use the `[[initial_users]]` credentials; changing config later does not update existing users |
| Browser can't call API cross-origin | Add your frontend origin to `[server].cors_origins` |
| `413 PAYLOAD_TOO_LARGE` | Increase `[server].max_request_body_mb` and check proxy limits |
| Dashboard/API docs missing | `/api/docs` is debug-only; release binaries include the dashboard |

---

## Building from source

This section is for contributors who want to compile Crabbase themselves.
Release binaries do not require these tools.

Prerequisites: Rust (stable), [Trunk](https://trunkrs.dev) with the
`wasm32-unknown-unknown` target, and PostgreSQL 14+.

```sh
git clone https://github.com/ropali/crabbase.git
cd crabbase

rustup target add wasm32-unknown-unknown
cargo install trunk

# Build the admin UI assets once (not needed for API-only `serve`)
cd crates/admin-ui && trunk build --release && cd ../..

# Run the dashboard + API
cargo run -- admin --config crabbase.toml

# Or API-only
cargo run -- serve --config crabbase.toml
```

Common development commands:

```sh
make build             # debug build
make admin             # run dashboard + API
make serve             # run API only
make test              # unit + DB + realtime + HTTP API tests (needs Postgres)
make test-unit         # fast unit tests, no database
make test-raw          # raw cargo test --workspace
make release           # build dashboard + release binary
```

See the repository `README.md` for the full development and testing reference.
