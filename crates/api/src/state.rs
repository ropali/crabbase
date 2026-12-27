use std::sync::Arc;

use crabbase_auth::{
    repositories::{auth::AuthRepository, otp::OtpRepository},
    service::AuthService,
};
use crabbase_files::service::FileUploadService;
use crabbase_realtime::{RealtimeConfig, hub, outbox};
use sqlx::{Pool, Postgres};

use crabbase_db::repositories::{
    auth::UserRepository, collections::CollectionRepository, files::FilesRepository,
    logs::LogsRepository, records::RecordsRepository, settings::SettingsRepository,
};
use crabbase_jobs::{BackupRepository, BackupService, CronRepository, JobRepository};

#[derive(Debug, Clone)]
pub struct AppState {
    pub db: Pool<Postgres>,
    /// Read pool for the audit log target. `None` when `[logging.database]` is
    /// disabled; the logs API then reports `enabled: false` instead of failing.
    pub logs: Option<Pool<Postgres>>,
    /// Maximum accepted request body in bytes. Enforced by the API router and
    /// echoed in the 413 message for oversized uploads.
    pub max_request_body_bytes: usize,

    pub hub: Arc<hub::Hub>,
    pub realtime: outbox::RealtimeSink,
    pub realtime_config: RealtimeConfig,
}

impl AppState {
    pub fn collection_repo(&self) -> CollectionRepository {
        CollectionRepository::new(self.db.clone()).with_realtime(self.realtime.clone())
    }

    pub fn records_repo(&self) -> RecordsRepository {
        RecordsRepository::new(self.db.clone())
            .with_realtime(self.realtime.clone())
            .with_file_deleter(std::sync::Arc::new(self.file_service()))
    }

    pub fn user_repo(&self) -> UserRepository {
        UserRepository::new(self.db.clone())
    }

    pub fn auth_repo(&self) -> AuthRepository {
        AuthRepository::new(self.db.clone())
    }

    pub fn settings_repo(&self) -> SettingsRepository {
        SettingsRepository::new(self.db.clone())
    }

    pub fn otp_repo(&self) -> OtpRepository {
        OtpRepository::new(self.db.clone())
    }

    pub fn files_repo(&self) -> FilesRepository {
        FilesRepository::new(self.db.clone())
    }

    pub fn auth_service(&self) -> AuthService {
        AuthService::new(
            self.user_repo(),
            self.auth_repo(),
            self.settings_repo(),
            self.otp_repo(),
        )
    }
    pub fn file_service(&self) -> FileUploadService {
        FileUploadService::new(self.settings_repo(), self.files_repo())
    }

    pub fn jobs_repo(&self) -> JobRepository {
        JobRepository::new(self.db.clone())
    }

    pub fn crons_repo(&self) -> CronRepository {
        CronRepository::new(self.db.clone())
    }

    pub fn backups_repo(&self) -> BackupRepository {
        BackupRepository::new(self.db.clone())
    }

    /// `None` when database logging is switched off or the log target could
    /// not be reached at startup.
    pub fn logs_repo(&self) -> Option<LogsRepository> {
        self.logs.clone().map(LogsRepository::new)
    }

    pub fn backup_service(&self) -> BackupService {
        BackupService::new(self.db.clone())
    }
}
