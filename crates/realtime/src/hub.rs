//! In-process broadcast hub shared by the CDC reader and every transport.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::broadcast;

use crate::outbox::ChangeEvent;

#[derive(Debug, Clone)]
pub struct HubConfig {
    pub max_connections: usize,
    pub max_subscriptions_per_connection: usize,
    pub max_queue_depth: usize,
    pub broadcast_capacity: usize,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            max_connections: 10_000,
            max_subscriptions_per_connection: 20,
            max_queue_depth: 256,
            broadcast_capacity: 1024,
        }
    }
}

#[derive(Debug)]
pub struct Hub {
    conn_count: AtomicU64,
    event_tx: broadcast::Sender<ChangeEvent>,
    pub config: HubConfig,
}

impl Hub {
    pub fn new(config: HubConfig) -> Arc<Self> {
        let (event_tx, _) = broadcast::channel(config.broadcast_capacity.max(1));
        Arc::new(Self {
            conn_count: AtomicU64::new(0),
            event_tx,
            config,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ChangeEvent> {
        self.event_tx.subscribe()
    }

    pub fn event_sender(&self) -> broadcast::Sender<ChangeEvent> {
        self.event_tx.clone()
    }

    /// Reserve a connection slot. Returns `Err("too_many_connections")` when
    /// the configured ceiling is reached.
    pub fn try_acquire_connection(&self) -> Result<(), String> {
        let n = self.conn_count.fetch_add(1, Ordering::Relaxed);
        if n as usize >= self.config.max_connections {
            self.conn_count.fetch_sub(1, Ordering::Relaxed);
            return Err("too_many_connections".to_string());
        }
        Ok(())
    }

    pub fn release_connection(&self) {
        let _ = self
            .conn_count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_sub(1))
            });
    }

    pub fn connection_count(&self) -> u64 {
        self.conn_count.load(Ordering::Relaxed)
    }
}
