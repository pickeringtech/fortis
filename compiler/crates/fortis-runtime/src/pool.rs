//! The HTTP client's connections (Platform 4.6.1; X-1420, for review): one pool per process, in the runtime, for the
//! VM and native code. The interpreter writes the same request bytes and closes each connection after its response
//! (`interpreter/http_client.py`): it agrees in results, not in reuse.
//!
//! Requests share a connection when they go to the same scheme, host and port, from clients with the same trusted
//! authorities, the same `Network` rules and the same two pool settings (`Key`). A request takes the idle connection
//! used last, after a check that does not block (`Kept::healthy`), or opens one while fewer than the limit are open
//! to its key, or waits within its deadline for one to come back. A connection idle past its limit is closed and never
//! used; past `MAX_IDLE` idle connections in the process, the one idle longest is closed. The pool never sends two
//! requests at once on one connection and holds no response after a call returns.
//!
//! The pool is generic over its connections so that its unit tests can use connections of their own; client.rs keeps
//! the process's one, of its own connections, and tells the metric registry what happens to them.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::egress::Hosts;

/// At most this many connections open to one key at once, idle ones included, unless the client says otherwise.
pub const DEFAULT_MAX_CONNECTIONS: u32 = 64;
/// How long an idle connection is kept, unless the client says otherwise.
pub const DEFAULT_IDLE_TIMEOUT_NS: i128 = 30_000_000_000;
/// Idle connections in the whole process.
pub const MAX_IDLE: usize = 256;

/// Which requests share a connection.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub scheme: String,
    /// as the URL writes it, in lower case
    pub host: String,
    pub port: u16,
    /// the PEM texts the client trusts beside the system's
    pub trust: Vec<String>,
    /// the list its `Network` was narrowed to, or none
    pub hosts: Option<Hosts>,
    /// a test's `Network`, which reaches loopback only
    pub loopback: bool,
    pub max_connections: u32,
    pub idle_timeout_ns: i128,
}

/// What the pool needs of a connection.
pub trait Kept: Send {
    /// Whether the connection can carry another request: false when the server has closed it or sent bytes no
    /// request asked for. It must not block.
    fn healthy(&mut self) -> bool;
}

/// What happened to a connection, for the metric registry: the host is the key's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// a new connection, carrying a request
    Opened,
    /// an idle connection taken for a request, after its check found it healthy
    Reused,
    /// a connection given back, now idle
    Idled,
    /// a connection that carried a request, closed
    Closed,
    /// an idle connection, closed: past its limit, past the process's, or found unhealthy when taken
    ClosedIdle,
}

struct Idle<C> {
    conn: C,
    since: Instant,
    until: Instant,
}

struct Origin<C> {
    /// connections open or being opened, idle ones included
    open: usize,
    /// the idle ones, the one used last at the end
    idle: Vec<Idle<C>>,
}

impl<C> Default for Origin<C> {
    fn default() -> Origin<C> {
        Origin { open: 0, idle: Vec::new() }
    }
}

struct State<C> {
    origins: BTreeMap<Key, Origin<C>>,
    idle: usize,
}

/// What `take` gives.
pub enum Taken<C> {
    /// an idle connection, checked
    Idle(C),
    /// room for a new connection: the caller opens one, then says `opened`, or `unopened` when it could not
    Open,
}

/// A pool of connections.
pub struct Pool<C> {
    state: Mutex<State<C>>,
    returned: Condvar,
    notify: fn(&str, Event),
}

impl<C: Kept> Pool<C> {
    /// A pool that tells `notify` what happens to its connections.
    pub fn new(notify: fn(&str, Event)) -> Pool<C> {
        Pool { state: Mutex::new(State { origins: BTreeMap::new(), idle: 0 }), returned: Condvar::new(), notify }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State<C>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Closes the idle connections past their limits, everywhere; returns them to be dropped outside the lock.
    fn expire(&self, s: &mut State<C>, now: Instant) -> Vec<(String, C)> {
        let mut gone = Vec::new();
        for (key, origin) in s.origins.iter_mut() {
            let mut i = 0;
            while i < origin.idle.len() {
                if origin.idle[i].until <= now {
                    let idle = origin.idle.remove(i);
                    origin.open -= 1;
                    gone.push((key.host.clone(), idle.conn));
                } else {
                    i += 1;
                }
            }
        }
        s.idle -= gone.len();
        gone
    }

    fn closed_idle(&self, gone: Vec<(String, C)>) {
        for (host, conn) in gone {
            drop(conn);
            (self.notify)(&host, Event::ClosedIdle);
        }
    }

    /// A connection for a request to `key`, by the deadline: an idle one that is healthy, or room to open one (`fresh`:
    /// never an idle one, closing the one idle longest when the limit is reached). None when the deadline passes first.
    pub fn take(&self, key: &Key, deadline: Instant, fresh: bool) -> Option<Taken<C>> {
        let mut s = self.lock();
        loop {
            let gone = self.expire(&mut s, Instant::now());
            if !gone.is_empty() {
                drop(s);
                self.closed_idle(gone);
                self.returned.notify_all();
                s = self.lock();
                continue;
            }
            let limit = key.max_connections.max(1) as usize;
            let origin = s.origins.entry(key.clone()).or_default();
            if !fresh {
                if let Some(idle) = origin.idle.pop() {
                    s.idle -= 1;
                    drop(s);
                    let mut conn = idle.conn;
                    if conn.healthy() {
                        (self.notify)(&key.host, Event::Reused);
                        return Some(Taken::Idle(conn));
                    }
                    // one the server closed while it was idle is closed as idle, never counted as reused (D-3132)
                    drop(conn);
                    (self.notify)(&key.host, Event::ClosedIdle);
                    self.release(key);
                    s = self.lock();
                    continue;
                }
            } else if origin.open >= limit && !origin.idle.is_empty() {
                let oldest = origin.idle.remove(0);
                origin.open -= 1;
                s.idle -= 1;
                drop(s);
                self.closed_idle(vec![(key.host.clone(), oldest.conn)]);
                s = self.lock();
                continue;
            }
            let origin = s.origins.entry(key.clone()).or_default();
            if origin.open < limit {
                origin.open += 1;
                return Some(Taken::Open);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            s = self.returned.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// The connection `take` made room for is open and carries a request.
    pub fn opened(&self, key: &Key) {
        (self.notify)(&key.host, Event::Opened);
    }

    /// The connection `take` made room for could not be opened.
    pub fn unopened(&self, key: &Key) {
        self.release(key);
    }

    /// A connection that carried a request is closed, not given back.
    pub fn closed(&self, key: &Key) {
        (self.notify)(&key.host, Event::Closed);
        self.release(key);
    }

    fn release(&self, key: &Key) {
        let mut s = self.lock();
        if let Some(origin) = s.origins.get_mut(key) {
            origin.open = origin.open.saturating_sub(1);
            if origin.open == 0 && origin.idle.is_empty() {
                s.origins.remove(key);
            }
        }
        drop(s);
        self.returned.notify_all();
    }

    /// A connection that carried a request, given back to be used again within `limit` (the key's idle timeout, or the
    /// server's own when lower). A limit of zero or less closes it.
    pub fn give_back(&self, key: &Key, conn: C, limit: Duration) {
        if limit.is_zero() {
            drop(conn);
            return self.closed(key);
        }
        let now = Instant::now();
        let mut s = self.lock();
        let Some(origin) = s.origins.get_mut(key) else {
            drop(s);
            drop(conn);
            return (self.notify)(&key.host, Event::Closed);
        };
        origin.idle.push(Idle { conn, since: now, until: now.checked_add(limit).unwrap_or(now) });
        s.idle += 1;
        (self.notify)(&key.host, Event::Idled);
        let mut gone = self.expire(&mut s, now);
        while s.idle > MAX_IDLE {
            let oldest = s.origins.iter().filter_map(|(k, o)| o.idle.first().map(|i| (i.since, k.clone()))).min();
            let Some((_, k)) = oldest else { break };
            let origin = s.origins.get_mut(&k).expect("an origin with an idle connection");
            let idle = origin.idle.remove(0);
            origin.open -= 1;
            s.idle -= 1;
            gone.push((k.host.clone(), idle.conn));
        }
        s.origins.retain(|_, o| o.open > 0 || !o.idle.is_empty());
        drop(s);
        self.closed_idle(gone);
        self.returned.notify_all();
    }

    /// Connections open to `key` and idle ones among them: for tests.
    pub fn counts(&self, key: &Key) -> (usize, usize) {
        let s = self.lock();
        s.origins.get(key).map_or((0, 0), |o| (o.open, o.idle.len()))
    }

    /// Idle connections in the process: for tests.
    pub fn idle(&self) -> usize {
        self.lock().idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Fake {
        alive: Arc<AtomicBool>,
        closed: Arc<AtomicUsize>,
    }

    impl Kept for Fake {
        fn healthy(&mut self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn quiet(_: &str, _: Event) {}

    fn key(host: &str, max: u32) -> Key {
        Key { scheme: "http".into(), host: host.into(), port: 80, trust: Vec::new(), hosts: None, loopback: false, max_connections: max, idle_timeout_ns: DEFAULT_IDLE_TIMEOUT_NS }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    fn fake(closed: &Arc<AtomicUsize>) -> (Fake, Arc<AtomicBool>) {
        let alive = Arc::new(AtomicBool::new(true));
        (Fake { alive: alive.clone(), closed: closed.clone() }, alive)
    }

    #[test]
    fn a_connection_given_back_is_taken_again() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 64);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        pool.give_back(&k, fake(&closed).0, Duration::from_secs(30));
        assert_eq!(pool.counts(&k), (1, 1));
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Idle(_))));
        assert_eq!(closed.load(Ordering::SeqCst), 1); // the taken one was dropped by the match
    }

    #[test]
    fn an_unhealthy_connection_is_closed_and_room_made() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 1);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        let (conn, alive) = fake(&closed);
        pool.give_back(&k, conn, Duration::from_secs(30));
        alive.store(false, Ordering::SeqCst);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        assert_eq!(pool.counts(&k), (1, 0));
    }

    /// What `seen` was told, for the hosts of the tests that read it.
    static SEEN: Mutex<Vec<(String, Event)>> = Mutex::new(Vec::new());

    fn seen(host: &str, event: Event) {
        SEEN.lock().unwrap().push((host.to_string(), event));
    }

    fn events(host: &str) -> Vec<Event> {
        SEEN.lock().unwrap().iter().filter(|(h, _)| h == host).map(|(_, e)| *e).collect()
    }

    /// D-3132 (the owner's deep review of 1.1.0, P1-5 item 4): an idle connection found unhealthy when taken is closed
    /// as idle and never counted as reused; a healthy one is reused.
    #[test]
    fn only_a_healthy_connection_is_counted_as_reused() {
        let pool: Pool<Fake> = Pool::new(seen);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("d3132.example", 64);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        pool.opened(&k);
        let (conn, alive) = fake(&closed);
        pool.give_back(&k, conn, Duration::from_secs(30));
        alive.store(false, Ordering::SeqCst);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        assert_eq!(events("d3132.example"), [Event::Opened, Event::Idled, Event::ClosedIdle]);
        pool.opened(&k);
        pool.give_back(&k, fake(&closed).0, Duration::from_secs(30));
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Idle(_))));
        assert_eq!(events("d3132.example"), [Event::Opened, Event::Idled, Event::ClosedIdle, Event::Opened, Event::Idled, Event::Reused]);
    }

    #[test]
    fn the_limit_makes_a_request_wait_until_its_deadline() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let k = key("a.example", 2);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        let began = Instant::now();
        assert!(pool.take(&k, Instant::now() + Duration::from_millis(200), false).is_none());
        assert!(began.elapsed() >= Duration::from_millis(200));
        pool.unopened(&k);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
    }

    #[test]
    fn a_waiting_request_takes_the_connection_given_back() {
        let pool: Arc<Pool<Fake>> = Arc::new(Pool::new(quiet));
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 1);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        let (p, k2) = (pool.clone(), k.clone());
        let waiter = std::thread::spawn(move || matches!(p.take(&k2, soon(), false), Some(Taken::Idle(_))));
        std::thread::sleep(Duration::from_millis(50));
        pool.give_back(&k, fake(&closed).0, Duration::from_secs(30));
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn an_expired_connection_is_never_used() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 64);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        pool.give_back(&k, fake(&closed).0, Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(1000));
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        assert_eq!(closed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_zero_limit_keeps_nothing() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 64);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        pool.give_back(&k, fake(&closed).0, Duration::ZERO);
        assert_eq!((closed.load(Ordering::SeqCst), pool.counts(&k)), (1, (0, 0)));
    }

    #[test]
    fn a_fresh_request_takes_no_idle_connection() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let k = key("a.example", 1);
        assert!(matches!(pool.take(&k, soon(), false), Some(Taken::Open)));
        pool.give_back(&k, fake(&closed).0, Duration::from_secs(30));
        assert!(matches!(pool.take(&k, soon(), true), Some(Taken::Open)));
        assert_eq!((closed.load(Ordering::SeqCst), pool.counts(&k)), (1, (1, 0)));
    }

    #[test]
    fn past_the_process_limit_the_longest_idle_is_closed() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let keys: Vec<Key> = (0..MAX_IDLE + 3).map(|i| key(&format!("h{i}.example"), 64)).collect();
        for k in &keys {
            assert!(matches!(pool.take(k, soon(), false), Some(Taken::Open)));
            pool.give_back(k, fake(&closed).0, Duration::from_secs(30));
        }
        assert_eq!(pool.idle(), MAX_IDLE);
        assert_eq!(closed.load(Ordering::SeqCst), 3);
        assert_eq!(pool.counts(&keys[0]), (0, 0));
        assert_eq!(pool.counts(&keys[MAX_IDLE + 2]), (1, 1));
    }

    #[test]
    fn keys_do_not_share() {
        let pool: Pool<Fake> = Pool::new(quiet);
        let closed = Arc::new(AtomicUsize::new(0));
        let a = key("a.example", 64);
        let mut narrowed = a.clone();
        narrowed.hosts = Some(Hosts::narrow(None, &["a.example"]).unwrap());
        assert!(matches!(pool.take(&a, soon(), false), Some(Taken::Open)));
        pool.give_back(&a, fake(&closed).0, Duration::from_secs(30));
        assert!(matches!(pool.take(&narrowed, soon(), false), Some(Taken::Open)));
        assert_eq!(pool.counts(&a), (1, 1));
    }
}
