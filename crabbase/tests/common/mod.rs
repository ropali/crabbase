//! Shared test harness for the full-stack e2e tests.

#![allow(dead_code)]

pub mod http;
pub mod server;
pub mod sse;

use std::time::{Duration, Instant};

/// Poll until `condition` becomes true or `timeout` expires.
pub fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
