//! Server lifecycle harness for the full-stack e2e tests.
//!
//! Spawns the real `crabbase serve` binary with an isolated schema and log
//! schema, captures logs, waits for readiness, and cleans up on drop.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{thread, time::Duration as StdDuration};

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::http::http_request;

pub const ADMIN_EMAIL: &str = "e2e-admin@example.com";
pub const ADMIN_PASSWORD: &str = "e2e-admin-password";

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse `TEST_DATABASE_URL` (preferred) or `DATABASE_URL` into the pieces the
/// spawned server config needs.
fn database_from_env() -> (String, u16, String, String, String, String) {
    let url = std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(&url);
    let rest = rest.split(|c| c == '?' || c == '#').next().unwrap_or(rest);

    let (authority, path) = rest
        .split_once('/')
        .map(|(authority, path)| (authority, Some(path)))
        .unwrap_or((rest, None));
    let (userinfo, hostpart) = authority
        .rsplit_once('@')
        .map(|(userinfo, host)| (Some(userinfo), host))
        .unwrap_or((None, authority));

    let (user, password) = match userinfo {
        Some(info) => {
            let (user, password) = info.split_once(':').unwrap_or((info, ""));
            (percent_decode(user), percent_decode(password))
        }
        None => ("postgres".to_string(), "postgres".to_string()),
    };

    let (host, port) = if let Some(stripped) = hostpart.strip_prefix('[') {
        if let Some((host, rest)) = stripped.split_once(']') {
            let port = rest
                .strip_prefix(':')
                .and_then(|port| port.parse().ok())
                .unwrap_or(5432);
            (host.to_string(), port)
        } else {
            (hostpart.to_string(), 5432)
        }
    } else if let Some((host, port)) = hostpart.rsplit_once(':') {
        (host.to_string(), port.parse().unwrap_or(5432))
    } else {
        (hostpart.to_string(), 5432)
    };

    let database = path
        .filter(|path| !path.is_empty())
        .map(percent_decode)
        .unwrap_or_else(|| "crabbase".to_string());

    // `[logging.database].password` cannot be empty in TOML config. Trust-auth
    // servers ignore whatever password is supplied, so use a placeholder when
    // the URL intentionally omits one.
    let password = if password.is_empty() {
        "crabbase-e2e-empty-password".to_string()
    } else {
        password
    };

    (host, port, user, password, database, url)
}

fn toml_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn drop_schemas(db_url: &str, schemas: &[String]) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(async {
        if let Ok(pool) = PgPoolOptions::new()
            .max_connections(1)
            .connect(db_url)
            .await
        {
            for schema in schemas {
                let _ = sqlx::query(&format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE"))
                    .execute(&pool)
                    .await;
            }
            pool.close().await;
        }
    });
}

pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for escape in chars.by_ref() {
                if escape.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

struct ServerGuard {
    child: Child,
    dir: PathBuf,
    log_file: PathBuf,
    db_url: String,
    schemas: Vec<String>,
}

impl ServerGuard {
    fn log_tail(&self) -> String {
        let mut text = String::new();
        if let Ok(mut file) = File::open(&self.log_file) {
            let _ = file.read_to_string(&mut text);
        }
        let mut start = text.len().saturating_sub(4000);
        while start < text.len() && !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_string()
    }
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        drop_schemas(&self.db_url, &self.schemas);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for_server_port(guard: &mut ServerGuard) -> Result<u16, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(&guard.log_file) {
            let text = strip_ansi(&text);
            if let Some(rest) = text.split("Starting API server on http://").nth(1)
                && let Some(authority) = rest.split('/').next()
                && let Some((_, port)) = authority.rsplit_once(':')
                && let Ok(port) = port.trim().parse::<u16>()
                && port != 0
            {
                return Ok(port);
            }
        }
        if let Ok(Some(status)) = guard.child.try_wait() {
            return Err(format!(
                "server exited before binding a port ({status}):\n{}",
                guard.log_tail()
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "server did not report its listening port within 20s:\n{}",
                guard.log_tail()
            ));
        }
        thread::sleep(StdDuration::from_millis(50));
    }
}

fn wait_for_http(port: u16, guard: &mut ServerGuard) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(response) = http_request(port, "GET", "/api/health", &[], None)
            && response.status == 200
        {
            return Ok(());
        }
        if let Ok(Some(status)) = guard.child.try_wait() {
            return Err(format!(
                "server exited before becoming healthy ({status}):\n{}",
                guard.log_tail()
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "server did not become healthy within 20s:\n{}",
                guard.log_tail()
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_log(guard: &mut ServerGuard, needle: &str, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(text) = std::fs::read_to_string(&guard.log_file)
            && strip_ansi(&text).contains(needle)
        {
            return Ok(());
        }
        if let Ok(Some(status)) = guard.child.try_wait() {
            return Err(format!(
                "server exited before logging '{needle}' ({status}):\n{}",
                guard.log_tail()
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "server did not log '{needle}' within {timeout:?}:\n{}",
                guard.log_tail()
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Options for [`TestServer::start_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct TestServerOptions {
    /// Enable the database audit log pipeline (`min_level = "info"`).
    pub logging: bool,
    /// Leave backups enabled before the server starts (runs the `pg_dump`
    /// preflight). Off by default so only the backup test requires `pg_dump`.
    pub backups: bool,
}

/// Create the isolated schema, run migrations, and apply pre-start settings
/// (the server runs backup preflight before it starts listening, so the
/// `backups.enabled` setting must be written before spawn).
fn prepare_schema(db_url: &str, schema: &str, backups_enabled: bool) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build schema setup runtime");
    rt.block_on(async {
        let root = PgPoolOptions::new()
            .max_connections(1)
            .connect(db_url)
            .await
            .expect("connect to prepare e2e schema");
        let ident = format!("\"{schema}\"");
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {ident}"))
            .execute(&root)
            .await
            .expect("create e2e schema");
        root.close().await;

        let mut opts: PgConnectOptions = db_url.parse().expect("parse e2e database url");
        opts = opts.options([("search_path", schema)]);
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("connect to e2e schema");
        sqlx::migrate!("../migrations")
            .run(&pool)
            .await
            .expect("run e2e migrations");

        sqlx::query(
            "UPDATE _settings
             SET value = jsonb_set(value::jsonb, '{enabled}', to_jsonb($1::bool))::text
             WHERE name = 'backups'",
        )
        .bind(backups_enabled)
        .execute(&pool)
        .await
        .expect("set backups.enabled for e2e server");
        pool.close().await;
    });
}

/// A running `crabbase serve` process bound to an ephemeral port and an
/// isolated database schema. Dropping stops the process and removes the schemas
/// and temporary directory.
pub struct TestServer {
    guard: ServerGuard,
    pub port: u16,
    pub schema: String,
    pub logs_schema: String,
    pub dir: PathBuf,
    pub uploads_dir: PathBuf,
    pub backups_dir: PathBuf,
}

impl TestServer {
    /// Start a server with logging and backups disabled.
    pub fn start(prefix: &str) -> Self {
        Self::start_with(prefix, TestServerOptions::default())
    }

    /// Start a server with explicit options.
    pub fn start_with(prefix: &str, options: TestServerOptions) -> Self {
        let (db_host, db_port, db_user, db_password, db_name, db_url) = database_from_env();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let schema = format!("{prefix}_{suffix}");
        let logs_schema = format!("{prefix}_logs_{suffix}");

        prepare_schema(&db_url, &schema, options.backups);

        let dir = std::env::temp_dir().join(format!("crabbase-{prefix}-{suffix}"));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("e2e.toml");
        let log_file = dir.join("server.log");
        let uploads_dir = dir.join("uploads");
        let backups_dir = dir.join("backups");

        let logging_section = if options.logging {
            format!(
                r#"
[logging.database]
enabled = true
host = "{db_host}"
port = {db_port}
user = "{db_user}"
password = "{db_password}"
database = "{db_name}"
schema = "{logs_schema}"
batch_size = 10
flush_interval_ms = 100
queue_capacity = 256
pool_max_connections = 2
insert_timeout_ms = 1000
synchronous_commit = true
min_level = "info"
"#,
                db_host = toml_string(&db_host),
                db_user = toml_string(&db_user),
                db_password = toml_string(&db_password),
                db_name = toml_string(&db_name),
            )
        } else {
            String::new()
        };

        let config = format!(
            r#"
[database]
host = "{db_host}"
port = {db_port}
user = "{db_user}"
password = "{db_password}"
database = "{db_name}"
schema = "{schema}"
max_connections = 10

[server]
host = "127.0.0.1"
port = 0
max_request_body_mb = 10

[admin]
host = "127.0.0.1"
port = 0

[realtime]
enabled = true
heartbeat_secs = 15

[[initial_users]]
email = "{ADMIN_EMAIL}"
name = "admin"
password = "{ADMIN_PASSWORD}"
{logging_section}
"#,
            db_host = toml_string(&db_host),
            db_user = toml_string(&db_user),
            db_password = toml_string(&db_password),
            db_name = toml_string(&db_name),
        );
        std::fs::write(&config_path, config).unwrap();

        let stdout = File::create(&log_file).unwrap();
        let stderr = stdout.try_clone().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_crabbase"))
            .arg("serve")
            .arg("--config")
            .arg(&config_path)
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("spawn crabbase server");

        let mut guard = ServerGuard {
            child,
            dir: dir.clone(),
            log_file: log_file.clone(),
            db_url: db_url.clone(),
            schemas: vec![schema.clone(), logs_schema.clone()],
        };

        let port = wait_for_server_port(&mut guard).unwrap_or_else(|m| panic!("{m}"));
        wait_for_http(port, &mut guard).unwrap_or_else(|m| panic!("{m}"));
        wait_for_log(
            &mut guard,
            "cdc listener established",
            Duration::from_secs(10),
        )
        .unwrap_or_else(|m| panic!("{m}"));

        Self {
            guard,
            port,
            schema,
            logs_schema,
            dir,
            uploads_dir,
            backups_dir,
        }
    }

    pub fn log_tail(&self) -> String {
        self.guard.log_tail()
    }

    pub fn log_text(&self) -> String {
        strip_ansi(&self.guard.log_tail())
    }

    #[cfg(unix)]
    pub fn shutdown_with_sigterm(&mut self) -> std::process::ExitStatus {
        let pid = self.guard.child.id().to_string();
        let kill_status = Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("send SIGTERM");
        assert!(kill_status.success(), "kill -TERM failed");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut exit_status = None;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.guard.child.try_wait() {
                exit_status = Some(status);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        exit_status.unwrap_or_else(|| {
            panic!(
                "server did not exit after SIGTERM within 10s:\n{}",
                self.guard.log_tail()
            )
        })
    }
}
