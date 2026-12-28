//! Outbox event types and write-path sink.
//!
//! The implementation lives in `crabbase_core::outbox` because the database
//! repository (`crabbase_db`) must emit events too, while `crabbase_realtime`
//! depends on `crabbase_db` for collection/auth lookups. Re-exported here so
//! callers keep using `crabbase_realtime::outbox::*`.
pub use crabbase_core::outbox::*;
