use std::sync::Arc;

use axum::Router;
use crabbase_db::repositories::{collections::CollectionRepository, records::RecordsRepository};
use sqlx::PgPool;

pub mod auth;
pub mod hub;
pub mod maintenance;
pub mod outbox;
pub mod reader;
pub mod sse;

#[derive(Clone)]
pub struct RealtimeState {
    pub db: PgPool,
    pub hub: Arc<hub::Hub>,
    pub config: RealtimeConfig,
}

#[derive(Debug, Clone)]
pub struct RealtimeConfig {
    pub heartbeat_secs: u64,
    pub max_queue_depth: usize,
    pub max_connections: usize,
    pub broadcast_capacity: usize,
    pub retention_days: u32,
}

impl Default for RealtimeConfig {
    fn default() -> Self {
        Self {
            heartbeat_secs: 15,
            max_queue_depth: 256,
            max_connections: 10_000,
            broadcast_capacity: 1024,
            retention_days: 3,
        }
    }
}

impl RealtimeConfig {
    pub fn hub_config(&self) -> hub::HubConfig {
        hub::HubConfig {
            max_connections: self.max_connections,
            max_queue_depth: self.max_queue_depth,
            broadcast_capacity: self.broadcast_capacity,
            ..hub::HubConfig::default()
        }
    }
}

impl RealtimeState {
    // Same repos the REST handlers use.
    pub fn collection_repo(&self) -> CollectionRepository {
        CollectionRepository::new(self.db.clone())
    }

    pub fn records_repo(&self) -> RecordsRepository {
        RecordsRepository::new(self.db.clone())
    }
}

/// Fully-stated router (`Router<()>`), mounted at the root next to the
/// existing `/api` nest in `crates/api/src/lib.rs`. Path includes `/api`
/// because the existing `get_app_routes` builds its own `/api` router with
/// `AppState` and cannot merge a router carrying a different state type.
pub fn routes(state: RealtimeState) -> Router {
    Router::new()
        .route("/api/realtime", axum::routing::get(sse::handler))
        .route("/api/realtime/stats", axum::routing::get(sse::stats))
        .with_state(state)
}
