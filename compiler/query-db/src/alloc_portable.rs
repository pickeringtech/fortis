//! The Linux size-class apparatus is unavailable on other hosts (X-1242).
//! Use Rust's system allocator there; zero counters are explicitly marked unavailable in daemon records.
pub use std::alloc::System as Classes;

pub struct Stats {
    pub live_bytes: i64,
    pub live_allocs: i64,
    pub in_use: i64,
    pub footprint: i64,
    pub mapped: i64,
}

pub fn stats() -> Stats {
    Stats { live_bytes: 0, live_allocs: 0, in_use: 0, footprint: 0, mapped: 0 }
}

pub fn leak_frees() { panic!("allocator fault injection requires Linux"); }
pub fn mix_system() { panic!("allocator fault injection requires Linux"); }
pub fn leak_uncounted(_size: usize) { panic!("allocator fault injection requires Linux"); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_counters_are_zero() {
        let s = stats();
        assert_eq!((s.live_bytes, s.live_allocs, s.in_use, s.footprint, s.mapped), (0, 0, 0, 0, 0));
    }
    #[test]
    fn unsupported_faults_refuse() {
        assert!(std::panic::catch_unwind(leak_frees).is_err());
        assert!(std::panic::catch_unwind(mix_system).is_err());
        assert!(std::panic::catch_unwind(|| leak_uncounted(1)).is_err());
    }
}
