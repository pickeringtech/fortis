//! Request ceilings, bounded token buckets and trusted peers (Platform 4.1; X-1041 to X-1043).
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub requests: u32,
    pub per_ns: u64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub body_bytes: Option<usize>,
    pub timeout_ns: Option<u64>,
    pub rate: Option<Rate>,
    /// an upload form's largest file (Platform 4.2, Uploads; X-1408)
    pub file_bytes: Option<usize>,
}
impl Limits {
    pub fn valid(&self) -> bool {
        self.timeout_ns.is_none_or(|n| n > 0)
            && self.rate.is_none_or(|r| r.requests > 0 && r.per_ns > 0)
    }
    pub fn effective(&self, server: &Self) -> (Self, Vec<Rate>) {
        fn smaller<T: Ord + Copy>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        }
        (
            Self {
                body_bytes: smaller(self.body_bytes, server.body_bytes),
                timeout_ns: smaller(self.timeout_ns, server.timeout_ns),
                rate: None,
                file_bytes: smaller(self.file_bytes, server.file_bytes),
            },
            self.rate.into_iter().chain(server.rate).collect(),
        )
    }
}

#[derive(Debug)]
pub struct Buckets {
    capacity: usize,
    tick: u64,
    lru: BTreeMap<u64, String>,
    keys: HashMap<String, (u64, Vec<(u128, u64)>)>,
}
impl Default for Buckets {
    fn default() -> Self {
        Self::new(10000)
    }
}
impl Buckets {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            tick: 0,
            lru: BTreeMap::new(),
            keys: HashMap::new(),
        }
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn take(&mut self, key: &str, rates: &[Rate], now: u64) -> u64 {
        self.tick += 1;
        let old = self.keys.remove(key);
        if let Some((tick, _)) = &old { self.lru.remove(tick); }
        let mut values = Vec::new();
        let mut retry = 0;
        for (i, r) in rates.iter().enumerate() {
            let cap = r.requests as u128 * r.per_ns as u128;
            let (tokens, then) = old.as_ref().map(|v| v.1[i]).unwrap_or((cap, now));
            let tokens = cap.min(tokens + now.saturating_sub(then) as u128 * r.requests as u128);
            if tokens < r.per_ns as u128 {
                retry = retry.max(
                    (r.per_ns as u128 - tokens).div_ceil(r.requests as u128 * 1_000_000_000) as u64,
                );
            }
            values.push((tokens, now));
        }
        if retry == 0 {
            for (v, r) in values.iter_mut().zip(rates) {
                v.0 -= r.per_ns as u128;
            }
        }
        if self.keys.len() >= self.capacity {
            if let Some((_, k)) = self.lru.pop_first() { self.keys.remove(&k); }
        }
        self.lru.insert(self.tick, key.into());
        self.keys.insert(key.into(), (self.tick, values));
        retry
    }
}

#[derive(Clone, Debug)]
pub struct Cidr {
    address: IpAddr,
    prefix: u32,
}
impl Cidr {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, p) = s.split_once('/')?;
        let address: IpAddr = a.parse().ok()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let prefix = p.parse().ok()?;
        if prefix > if address.is_ipv4() { 32 } else { 128 } {
            return None;
        }
        Some(Self { address, prefix })
    }
    pub fn contains(&self, a: IpAddr) -> bool {
        match (self.address, canonical(a)) {
            (IpAddr::V4(x), IpAddr::V4(y)) => {
                self.prefix == 0
                    || u32::from(x) >> (32 - self.prefix) == u32::from(y) >> (32 - self.prefix)
            }
            (IpAddr::V6(x), IpAddr::V6(y)) => {
                self.prefix == 0
                    || u128::from(x) >> (128 - self.prefix) == u128::from(y) >> (128 - self.prefix)
            }
            _ => false,
        }
    }
}
pub fn forwarded(
    peer: IpAddr,
    mut secure: bool,
    headers: &[(String, String)],
    blocks: &[Cidr],
) -> (IpAddr, bool, bool) {
    let peer = canonical(peer);
    let trusted = |a| blocks.iter().any(|b| b.contains(a));
    if !trusted(peer) {
        return (peer, secure, false);
    }
    let xff = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for"))
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let mut address = peer;
    let mut malformed = false;
    if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for")) {
        for hop in xff.rsplit(',') {
            let parsed = hop.trim().parse::<IpAddr>().ok()
                .or_else(|| hop.trim().parse::<std::net::SocketAddr>().ok().map(|a| a.ip()));
            let Some(hop) = parsed.map(canonical) else { malformed = true; break; };
            if !trusted(hop) { address = hop; break; }
        }
    }
    let proto: Vec<_> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-proto"))
        .collect();
    if proto.len() == 1 {
        match proto[0].1.as_str() {
            "https" => secure = true,
            "http" => secure = false,
            _ => {}
        }
    }
    (address, secure, malformed)
}
fn canonical(a: IpAddr) -> IpAddr {
    match a { IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a)), a => a }
}
pub fn address_key(a: &str) -> String {
    match a.parse::<IpAddr>().map(canonical) {
        Ok(IpAddr::V6(a)) => format!(
            "{}/64",
            std::net::Ipv6Addr::from(u128::from(a) & (u128::MAX << 64))
        ),
        Ok(a) => a.to_string(),
        _ => a.into(),
    }
}

thread_local! { static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) }; }
pub fn deadline() -> Option<Instant> {
    DEADLINE.with(Cell::get)
}
pub fn remaining() -> Option<Duration> {
    deadline().map(|d| d.saturating_duration_since(Instant::now()))
}
pub struct Guard(Option<Instant>);
pub fn activate(d: Option<Instant>) -> Guard {
    Guard(DEADLINE.with(|v| v.replace(d)))
}
impl Drop for Guard {
    fn drop(&mut self) {
        DEADLINE.with(|v| v.set(self.0));
    }
}

/// A served request uses monotonic time; ordinary executor runs retain their controlled clock.
#[derive(Clone, Copy, Debug)]
pub struct TaskClock {
    started: Instant,
    deadline: Option<Instant>,
}
impl TaskClock {
    pub fn new(deadline: Option<Instant>) -> Self { Self { started: Instant::now(), deadline } }
    pub fn deadline(self) -> Option<Instant> { self.deadline }
    pub fn expired(self) -> bool { self.deadline.is_some_and(|d| Instant::now() >= d) }
    pub fn elapsed(self) -> i64 { self.started.elapsed().as_nanos().min(i64::MAX as u128) as i64 }
    /// Wait only until the next sleeper or the request deadline, whichever comes first.
    pub fn wait_until(self, nanos: i64) -> i64 {
        let wake = self.started + Duration::from_nanos(nanos.max(0) as u64);
        let wake = self.deadline.map_or(wake, |d| d.min(wake));
        std::thread::sleep(wake.saturating_duration_since(Instant::now()));
        self.elapsed()
    }
}

#[cfg(test)]
mod task_clock_tests {
    use super::*;
    #[test]
    fn request_clock_wakes_at_the_deadline_and_stays_expired() {
        let deadline = Instant::now() + Duration::from_millis(2);
        let clock = TaskClock::new(Some(deadline));
        assert_eq!(clock.deadline(), Some(deadline));
        let elapsed = clock.wait_until(60_000_000_000);
        assert!(clock.expired());
        assert!(elapsed < 5_000_000_000);
        assert!(clock.elapsed() >= elapsed);
    }
    #[test]
    fn request_clock_without_a_deadline_waits_for_the_sleeper() {
        let clock = TaskClock::new(None);
        assert!(clock.wait_until(1_000_000) >= 1_000_000);
        assert!(!clock.expired());
    }
}
