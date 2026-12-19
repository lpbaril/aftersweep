//! The time the age rules are measured against (task folders idle 7 days, main checkouts idle 30
//! days). Injected, so tests use a fixed time instead of changing files' times.

use std::time::SystemTime;

/// Where "now" comes from.
pub trait Clock {
    fn now(&self) -> SystemTime;
}

/// The system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Always the same time.
#[derive(Debug, Clone, Copy)]
pub struct FixedClock(pub SystemTime);

impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        self.0
    }
}
