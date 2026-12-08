//! Observation activation timing (LR 13, Platform 6.1), independent of a program's Clock.
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub struct Clock {
    unix_ns: u128,
    monotonic: Instant,
}

impl Clock {
    pub fn start() -> Self {
        Self { unix_ns: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(), monotonic: Instant::now() }
    }

    pub fn finish(self) -> (u128, u128) {
        (self.unix_ns, self.monotonic.elapsed().as_nanos())
    }
}
