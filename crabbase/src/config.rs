use std::path::{Path, PathBuf};
use std::time::Duration;

use crabbase_core::logging::FileLogSetup;
use crabbase_core::logging::PgLogSetup;
use crabbase_core::logging::WriterConfig;
use crabbase_core::utils::string_utils::is_valid_ident;
use serde::Deserialize;

fn deserialize_env_or_value<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;

    if let Some(var_name) = s.strip_prefix("$") {
        std::env::var(var_name)
            .map_err(|_| serde::de::Error::custom(format!("env variable `{var_name}` not set.")))
    } else {
        Ok(s)
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct FileConfig {
    pub database: Option<DatabaseSection>,
    pub server: Option<ServerSection>,
    pub admin: Option<AdminSection>,
    pub initial_users: Option<Vec<InitialUser>>,
    pub logging: Option<LoggingSection>,
    pub realtime: Option<RealtimeSection>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DatabaseSection {
    pub host: String,
    pub port: u16,
    pub user: String,

    #[serde(deserialize_with = "deserialize_env_or_value")]
    pub password: String, // env var name holding the password
    pub database: String,
    pub schema: String,
    pub max_connections: u32,
}

impl Default for DatabaseSection {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            port: 5432,
            user: "postgres".to_string(),
            password: "DATABASE_PASSWORD".to_string(),
            database: "crabbase".to_string(),
            schema: "crabbase".to_string(),
            max_connections: 10,
        }
    }
}

impl DatabaseSection {
    pub fn make_url(&self) -> String {
        format!(
            "postgres://{}:{}@{}:{}/{}",
            self.user, self.password, self.host, self.port, self.database
        )
    }
}

#[derive(Deserialize)]
#[serde(default)]
pub struct ServerSection {
    pub host: String,
    pub port: u16,
    pub cors_origins: Vec<String>,
    /// Maximum accepted request body, in MiB. Multipart file uploads are
    /// subject to this limit.
    pub max_request_body_mb: usize,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".to_string(),
            port: 8989,
            cors_origins: Vec::new(),
            max_request_body_mb: 100,
        }
    }
}

/// Validate and normalise `[server].cors_origins`.
///
/// A browser sends the origin as `scheme://host[:port]` with no trailing
/// slash, so a trailing slash is stripped rather than silently never matching.
/// `*` is accepted as an explicit "allow any origin".
fn parse_cors_origins(origins: &[String]) -> Result<Vec<String>, String> {
    let mut parsed = Vec::with_capacity(origins.len());

    for raw in origins {
        let origin = raw.trim().trim_end_matches('/');

        if origin.is_empty() {
            continue;
        }

        if origin == "*" {
            parsed.push(origin.to_string());
            continue;
        }

        let authority = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"));

        let Some(authority) = authority else {
            return Err(format!(
                "server.cors_origins entry `{raw}` must start with http:// or https://"
            ));
        };

        // A browser sends `scheme://host[:port]` only. A path or embedded
        // whitespace would never match, so reject it instead of silently
        // leaving a dead allowlist entry.
        if authority.is_empty()
            || authority.contains('/')
            || origin.chars().any(char::is_whitespace)
        {
            return Err(format!(
                "server.cors_origins entry `{raw}` must be an origin only, \
                 like https://app.example.com (no path or whitespace)"
            ));
        }

        axum::http::HeaderValue::from_str(origin).map_err(|_| {
            format!("server.cors_origins entry `{raw}` is not a valid HTTP header value")
        })?;

        parsed.push(origin.to_string());
    }

    Ok(parsed)
}

#[derive(Deserialize)]
#[serde(default)]
pub struct AdminSection {
    pub host: String,
    pub port: u16,
}

impl Default for AdminSection {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".to_string(),
            port: 8080,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct InitialUser {
    pub name: String,
    pub email: String,

    #[serde(deserialize_with = "deserialize_env_or_value")]
    pub password: String,
}

/// Opt-in JSON file logging. Off by default so container deployments use
/// stdout; when enabled, old daily files are deleted automatically.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FileLoggingSection {
    pub enabled: bool,
    pub dir: PathBuf,
    /// Newest daily files to keep. Older files are removed on rotation.
    pub max_files: usize,
}

impl Default for FileLoggingSection {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: PathBuf::from("logs"),
            max_files: 7,
        }
    }
}

impl FileLoggingSection {
    pub fn validate(&self) -> Result<(), String> {
        if self.enabled && self.max_files == 0 {
            return Err("logging.file.max_files must be greater than 0".into());
        }
        Ok(())
    }

    pub fn to_setup(&self) -> Option<FileLogSetup> {
        self.enabled.then(|| FileLogSetup {
            dir: self.dir.clone(),
            max_files: self.max_files,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct LoggingSection {
    pub file: FileLoggingSection,
    pub database: Option<LoggingDatabaseSection>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LoggingDatabaseSection {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(deserialize_with = "deserialize_env_or_value")]
    pub password: String,
    pub database: String,
    /// Schema holding `_logs` and its own `_sqlx_migrations` table. Works the
    /// same whether `host`/`database` point at the app database or a separate
    /// one — pointing them elsewhere just moves the log schema to that server.
    pub schema: String,
    pub batch_size: usize,
    pub flush_interval_ms: u64,
    pub queue_capacity: usize,
    pub pool_max_connections: u32,
    pub insert_timeout_ms: u64,
    pub synchronous_commit: bool,
    pub min_level: String,
}

impl Default for LoggingDatabaseSection {
    fn default() -> Self {
        Self {
            enabled: false,
            batch_size: 100,
            flush_interval_ms: 250,
            queue_capacity: 8_192,
            pool_max_connections: 2,
            insert_timeout_ms: 2_000,
            synchronous_commit: false,
            min_level: "warn".into(),
            host: String::default(),
            port: 5432,
            user: String::default(),
            password: String::default(),
            database: String::default(),
            schema: "logs".into(),
        }
    }
}

impl LoggingDatabaseSection {
    pub fn to_setup(&self) -> PgLogSetup {
        let database_url = format!(
            "postgres://{}:{}@{}:{}/{}",
            self.user, self.password, self.host, self.port, self.database
        );
        PgLogSetup {
            database_url: database_url.to_string(),
            schema: self.schema.clone(),
            writer: WriterConfig {
                batch_size: self.batch_size,
                flush_interval: Duration::from_millis(self.flush_interval_ms),
                queue_capacity: self.queue_capacity,
                pool_max_connections: self.pool_max_connections,
                insert_timeout: Duration::from_millis(self.insert_timeout_ms),
                sync_commit: self.synchronous_commit,
            },
            min_level: self.min_level.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.host.is_empty() {
            return Err("logging.database.host is required".into());
        }

        if self.port == 0 {
            return Err("logging.database.port is required".into());
        }

        if self.user.is_empty() {
            return Err("logging.database.user is required".into());
        }

        if self.password.is_empty() {
            return Err("logging.database.password is required".into());
        }

        if self.database.is_empty() {
            return Err("logging.database.database is required".into());
        }

        if !is_valid_ident(&self.schema) {
            return Err(format!(
                "logging.database.schema `{}` is not a valid Postgres identifier",
                self.schema
            ));
        }

        Ok(())
    }
}

/// Realtime / SSE settings. Defaults match `crabbase_realtime::RealtimeConfig`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RealtimeSection {
    pub enabled: bool,
    pub max_connections: usize,
    pub broadcast_capacity: usize,
    pub max_queue_depth: usize,
    pub heartbeat_secs: u64,
    pub retention_days: u32,
}

impl Default for RealtimeSection {
    fn default() -> Self {
        Self {
            enabled: true,
            max_connections: 10_000,
            broadcast_capacity: 1024,
            max_queue_depth: 256,
            heartbeat_secs: 15,
            retention_days: 3,
        }
    }
}

impl RealtimeSection {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_connections == 0 {
            return Err("realtime.max_connections must be greater than 0".into());
        }
        if self.broadcast_capacity == 0 {
            return Err("realtime.broadcast_capacity must be greater than 0".into());
        }
        if self.max_queue_depth == 0 {
            return Err("realtime.max_queue_depth must be greater than 0".into());
        }
        if self.heartbeat_secs == 0 {
            return Err("realtime.heartbeat_secs must be greater than 0".into());
        }
        if self.retention_days == 0 {
            return Err("realtime.retention_days must be greater than 0".into());
        }
        Ok(())
    }

    pub fn to_realtime_config(&self) -> crabbase_realtime::RealtimeConfig {
        crabbase_realtime::RealtimeConfig {
            heartbeat_secs: self.heartbeat_secs,
            max_queue_depth: self.max_queue_depth,
            max_connections: self.max_connections,
            broadcast_capacity: self.broadcast_capacity,
            retention_days: self.retention_days,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub database: DatabaseSection,
    pub server_bind_addr: String,
    pub max_db_conn: u32,
    pub admin_bind_addr: String,
    /// Maximum accepted request body in bytes, from
    /// `[server].max_request_body_mb`.
    pub max_request_body_bytes: usize,
    pub initial_users: Option<Vec<InitialUser>>,
    /// Allowed browser origins for CORS. Empty means any origin.
    pub cors_origins: Vec<String>,
    pub logging: LoggingSection,
    pub realtime: RealtimeSection,
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Config, Box<dyn std::error::Error>> {
        let file = match path {
            Some(p) => {
                let raw = std::fs::read_to_string(p)
                    .map_err(|e| format!("failed to read config {}: {e}", p.display()))?;

                toml::from_str::<FileConfig>(&raw)
                    .map_err(|e| format!("invalid config {}: {e}", p.display()))?
            }
            None => FileConfig::default(),
        };

        Self::from_file(file)
    }

    fn from_file(file_cfg: FileConfig) -> Result<Config, Box<dyn std::error::Error>> {
        let db = file_cfg.database.expect("Database is not configured");
        let server = file_cfg.server.expect("Server is details not configured");
        let admin = file_cfg.admin.expect("Admin details not configured");

        if !is_valid_ident(&db.schema) {
            return Err(format!(
                "Invalid configuration: database.schema `{}` is not a valid Postgres identifier",
                db.schema
            )
            .into());
        }

        let logging = file_cfg.logging.unwrap_or_default();
        logging
            .file
            .validate()
            .map_err(|e| format!("Invalid configuration: {e}"))?;

        let realtime = file_cfg.realtime.unwrap_or_default();
        realtime
            .validate()
            .map_err(|e| format!("Invalid configuration: {e}"))?;

        let cors_origins = parse_cors_origins(&server.cors_origins)
            .map_err(|e| format!("Invalid configuration: {e}"))?;

        if server.max_request_body_mb == 0 {
            return Err(
                "Invalid configuration: server.max_request_body_mb must be greater than 0".into(),
            );
        }

        let max_request_body_bytes = server
            .max_request_body_mb
            .checked_mul(1024 * 1024)
            .ok_or("Invalid configuration: server.max_request_body_mb is too large")?;

        if let Some(logging_db) = &logging.database
            && logging_db.enabled
        {
            logging_db
                .validate()
                .map_err(|e| format!("Invalid configuration: {e}"))?;
        }

        let cfg = Config {
            database_url: db.make_url(),
            database: db.clone(),
            server_bind_addr: format!("{}:{}", server.host, server.port),
            max_db_conn: db.max_connections,
            admin_bind_addr: format!("{}:{}", admin.host, admin.port),
            max_request_body_bytes,
            initial_users: file_cfg.initial_users,
            cors_origins,
            logging,
            realtime,
        };

        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, FileConfig, FileLoggingSection, parse_cors_origins};

    #[test]
    fn file_logging_defaults_to_disabled_with_bounded_retention() {
        let cfg: FileLoggingSection = toml::from_str("").unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.dir, std::path::PathBuf::from("logs"));
        assert_eq!(cfg.max_files, 7);
        assert!(cfg.to_setup().is_none());
    }

    #[test]
    fn file_logging_enabled_keeps_bounded_files() {
        let cfg: FileLoggingSection =
            toml::from_str("enabled = true\ndir = \"/var/log/crabbase\"\nmax_files = 14").unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.max_files, 14);
        let setup = cfg.to_setup().unwrap();
        assert_eq!(setup.max_files, 14);
        assert_eq!(setup.dir, std::path::PathBuf::from("/var/log/crabbase"));
    }

    #[test]
    fn file_logging_rejects_zero_retention_when_enabled() {
        let cfg: FileLoggingSection = toml::from_str("enabled = true\nmax_files = 0").unwrap();
        assert!(cfg.validate().is_err());
    }

    const BASE_CONFIG: &str = r#"
[database]
password = "secret"

[server]
host = "127.0.0.1"
{server_extra}

[admin]
host = "127.0.0.1"
port = 9898
"#;

    fn parse_config(server_extra: &str) -> Result<Config, Box<dyn std::error::Error>> {
        let raw = BASE_CONFIG.replace("{server_extra}", server_extra);
        let file: FileConfig = toml::from_str(&raw)?;
        Config::from_file(file)
    }

    #[test]
    fn request_body_limit_defaults_to_100_mib() {
        let cfg = parse_config("").unwrap();
        assert_eq!(cfg.max_request_body_bytes, 100 * 1024 * 1024);
    }

    #[test]
    fn request_body_limit_reads_mebibytes_from_config() {
        let cfg = parse_config("max_request_body_mb = 250").unwrap();
        assert_eq!(cfg.max_request_body_bytes, 250 * 1024 * 1024);
    }

    #[test]
    fn request_body_limit_rejects_zero() {
        assert!(parse_config("max_request_body_mb = 0").is_err());
    }

    #[test]
    fn accepts_origins_and_strips_trailing_slash() {
        let parsed = parse_cors_origins(&[
            "https://app.example.com/".to_string(),
            " http://localhost:3000 ".to_string(),
        ])
        .unwrap();

        assert_eq!(
            parsed,
            vec!["https://app.example.com", "http://localhost:3000"]
        );
    }

    #[test]
    fn accepts_wildcard_and_skips_empty_entries() {
        let parsed = parse_cors_origins(&["*".to_string(), String::new()]).unwrap();
        assert_eq!(parsed, vec!["*"]);
    }

    #[test]
    fn rejects_origins_without_a_scheme() {
        let err = parse_cors_origins(&["app.example.com".to_string()]).unwrap_err();
        assert!(err.contains("must start with http:// or https://"));
    }

    #[test]
    fn rejects_invalid_header_values() {
        assert!(parse_cors_origins(&["https://exa mple.com".to_string()]).is_err());
    }
}
