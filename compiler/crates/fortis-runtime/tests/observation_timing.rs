//! v0.5 R3: system time identifies an activation; monotonic time measures it.
use fortis_runtime::timing::Clock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[test]
fn activation_records_real_start_and_monotonic_duration() {
    let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let clock = Clock::start();
    std::thread::sleep(Duration::from_millis(1));
    let (start, duration) = clock.finish();
    let after = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    assert!(start >= before && start <= after);
    assert!(duration >= 1_000_000);
}
