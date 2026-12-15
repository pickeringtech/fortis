//! Looking a host up and connecting to it: the one connect function of the HTTP client, the mailer and
//! `network.resolve` (Platform 2.2, 4.6; D-1062, X-1420, for review), for the VM and native code, on the standard
//! library alone. `interpreter/connect.py` is the same algorithm and its docstring states it;
//! `tests/cases/http/connect.json` and `resolved_hosts.json` check both through the seams here: the resolver
//! (`lookup_with`), the connector (`Connector`, on a clock of its own) and the record of first answers.
//!
//! A lookup runs on a helper thread that the call waits for only until its deadline, so a lookup that hangs never
//! holds the call; the helper is detached and drops its answer when it comes. At most `MAX_LOOKUPS` run at once.
//! Connecting races the addresses (happy eyeballs, RFC 8305 section 4): one thread per attempt, each bounded by the
//! deadline, the first connection made used and the others closed as they finish. An attempt's thread outlives a race
//! it lost until its own connection is made or fails, so at most `MAX_CONNECTING` run at once in the process (`ATTEMPTS`,
//! D-3131); one more waits for a slot within its call's deadline, as a lookup waits for a helper.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::egress::{self, Hosts, Scope, Scopes};

pub const MAX_LOOKUPS: usize = 16;
/// Between the starts of two attempts, in nanoseconds.
pub const ATTEMPT_DELAY_NS: u64 = 250_000_000;
pub const MAX_ATTEMPTS: usize = 8;
/// Attempts' threads running at once in a process, those of races already decided included: 32 races of
/// `MAX_ATTEMPTS` (D-3131).
pub const MAX_CONNECTING: usize = 256;
/// `network.resolve`'s deadline, or the enclosing request's when that is sooner.
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);

/// Why no connection was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// the deadline passed
    Late,
    /// no address, or no connection to any
    Unreachable,
    /// the `Network`'s rules left no address of the name
    NotAllowed,
}

/// A resolver: the addresses of a host for a port, in the order it gives them.
pub type Resolver = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// `localhost` or a name ending in `.localhost`, in any case and with or without the dot that may end a name, as
/// `allowHosts` reads a name: loopback without a lookup (RFC 6761 6.3).
pub fn localhost(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    let h = lower.strip_suffix('.').unwrap_or(&lower);
    h == "localhost" || h.ends_with(".localhost")
}

/// The addresses `host` has without a lookup: an address, or 127.0.0.1 then ::1 for a `localhost` name.
pub fn literal(host: &str, port: u16) -> Option<Vec<SocketAddr>> {
    if localhost(host) {
        return Some(vec![SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port), SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port)]);
    }
    host.parse::<IpAddr>().ok().map(|a| vec![SocketAddr::new(a, port)])
}

/// The system's resolver (`getaddrinfo` for a stream socket): each address once, in its order.
pub fn system(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in (host, port).to_socket_addrs()? {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    Ok(out)
}

/// The helpers a process's lookups share.
#[derive(Debug)]
pub struct Slots {
    free: Mutex<usize>,
    freed: Condvar,
}

impl Slots {
    pub const fn new(count: usize) -> Slots {
        Slots { free: Mutex::new(count), freed: Condvar::new() }
    }

    fn take(&self, deadline: Instant) -> bool {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *free > 0 {
                *free -= 1;
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            free = self.freed.wait_timeout(free, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn give(&self) {
        *self.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.freed.notify_one();
    }
}

pub static SLOTS: Slots = Slots::new(MAX_LOOKUPS);

/// The slots the process's connection attempts share (D-3131).
pub static ATTEMPTS: Slots = Slots::new(MAX_CONNECTING);

/// Gives its slot back when the helper ends, however it ends.
struct Held(&'static Slots);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.give();
    }
}

/// The addresses of `host` by the deadline, through the system's resolver.
pub fn lookup(host: &str, port: u16, deadline: Instant) -> Result<Vec<SocketAddr>, Failed> {
    lookup_with(host, port, deadline, None, &SLOTS)
}

/// `lookup` with its seams: the resolver (None: the system's) and the slots.
pub fn lookup_with(host: &str, port: u16, deadline: Instant, resolver: Option<Resolver>, slots: &'static Slots) -> Result<Vec<SocketAddr>, Failed> {
    if let Some(fixed) = literal(host, port) {
        return Ok(fixed);
    }
    if Instant::now() >= deadline {
        // past it, no helper is taken and nothing is asked
        return Err(Failed::Late);
    }
    if !slots.take(deadline) {
        return Err(Failed::Late);
    }
    let held = Held(slots);
    let (tx, rx) = mpsc::channel();
    let name = host.to_string();
    let helper = std::thread::Builder::new().name("fortis-lookup".into()).spawn(move || {
        let held = held;
        let found = match &resolver {
            Some(r) => r(&name, port),
            None => system(&name, port),
        };
        drop(held);
        let _ = tx.send(found.unwrap_or_default());
    });
    if helper.is_err() {
        return Err(Failed::Unreachable);
    }
    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(found) if !found.is_empty() => Ok(found),
        Ok(_) | Err(RecvTimeoutError::Disconnected) => Err(Failed::Unreachable),
        Err(RecvTimeoutError::Timeout) => Err(Failed::Late),
    }
}

/// Those of `addresses` the `Network`'s rules let a connection reach, in order: a test's `Network` keeps loopback
/// addresses only (`Unreachable` when none is), a narrowed one judges a listed name's (`NotAllowed` when none is left).
pub fn permitted(addresses: Vec<SocketAddr>, host: &str, hosts: Option<&Hosts>, loopback: bool, record: &Scopes) -> Result<Vec<SocketAddr>, Failed> {
    let mut addresses = addresses;
    if loopback {
        addresses.retain(|a| Scope::of(a.ip()) == Scope::Loopback);
        if addresses.is_empty() {
            return Err(Failed::Unreachable);
        }
    }
    let kept = record.kept(hosts, host, addresses);
    if kept.is_empty() { Err(Failed::NotAllowed) } else { Ok(kept) }
}

/// The first address, then the first of the other family, then the second of the first, and so on, at most
/// `MAX_ATTEMPTS` of them.
pub fn interleaved(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let Some(head) = addresses.first() else { return Vec::new() };
    let (first, other): (Vec<SocketAddr>, Vec<SocketAddr>) = addresses.iter().partition(|a| a.is_ipv4() == head.is_ipv4());
    let mut out = Vec::new();
    for i in 0..first.len().max(other.len()) {
        out.extend(first.get(i));
        out.extend(other.get(i));
    }
    out.truncate(MAX_ATTEMPTS);
    out
}

/// How an attempt began.
pub enum Started<C> {
    /// connected at once
    Connected(C),
    /// under way: it finishes through `wait`
    Pending,
    /// failed at once
    Failed,
}

/// The connector's seam: it starts attempts and says which have finished, on a clock of its own.
pub trait Connector {
    type Conn;
    /// Nanoseconds on the connector's clock.
    fn now(&self) -> u64;
    fn start(&mut self, index: usize, address: SocketAddr) -> Started<Self::Conn>;
    /// The attempts that finished within the timeout, each its index and its connection, or None when it failed.
    fn wait(&mut self, timeout_ns: u64) -> Vec<(usize, Option<Self::Conn>)>;
}

/// The first connection made to one of `addresses` (happy eyeballs), by the deadline on the connector's clock.
pub fn race<C: Connector>(addresses: &[SocketAddr], deadline_ns: u64, connector: &mut C) -> Result<C::Conn, Failed> {
    let order = interleaved(addresses);
    let (mut started, mut running) = (0usize, 0usize);
    let mut next_at = connector.now();
    loop {
        let now = connector.now();
        if started < order.len() && (running == 0 || now >= next_at) {
            if now >= deadline_ns {
                return Err(Failed::Late);
            }
            let got = connector.start(started, order[started]);
            started += 1;
            match got {
                Started::Connected(c) => return Ok(c),
                Started::Pending => {
                    running += 1;
                    next_at = now + ATTEMPT_DELAY_NS;
                }
                Started::Failed => next_at = now,
            }
            continue;
        }
        // the last attempt failed: as the deadline passed (a real attempt that times out fails), or before it
        if now >= deadline_ns {
            return Err(Failed::Late);
        }
        if running == 0 {
            return Err(Failed::Unreachable);
        }
        let left = deadline_ns - now;
        let timeout = if started == order.len() { left } else { left.min(next_at.saturating_sub(now)) };
        let mut won = None;
        for (_, conn) in connector.wait(timeout) {
            running -= 1;
            match conn {
                None => next_at = connector.now(),
                Some(c) if won.is_none() => won = Some(c),
                Some(_) => {}
            }
        }
        if let Some(c) = won {
            return Ok(c);
        }
    }
}

/// The connector of real connections: one thread per attempt, each bounded by the deadline and holding one of the
/// process's attempt slots while it runs. A thread that finishes after the race has ended finds no one listening, and
/// its connection is closed.
pub struct Threads {
    origin: Instant,
    deadline: Instant,
    slots: &'static Slots,
    sender: Sender<(usize, Option<TcpStream>)>,
    finished: Receiver<(usize, Option<TcpStream>)>,
}

impl Threads {
    pub fn new(deadline: Instant) -> Threads {
        Threads::with_slots(deadline, &ATTEMPTS)
    }

    /// `new` with its seam: the slots its attempts take.
    pub fn with_slots(deadline: Instant, slots: &'static Slots) -> Threads {
        let (sender, finished) = mpsc::channel();
        Threads { origin: Instant::now(), deadline, slots, sender, finished }
    }

    /// The deadline on this connector's clock.
    pub fn deadline_ns(&self) -> u64 {
        self.deadline.saturating_duration_since(self.origin).as_nanos().min(u64::MAX as u128) as u64
    }
}

impl Connector for Threads {
    type Conn = TcpStream;

    fn now(&self) -> u64 {
        self.origin.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    fn start(&mut self, index: usize, address: SocketAddr) -> Started<TcpStream> {
        // a slot first, within the deadline: past it the attempt fails, and the race is late
        if Instant::now() >= self.deadline || !self.slots.take(self.deadline) {
            return Started::Failed;
        }
        let held = Held(self.slots);
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Started::Failed;
        }
        let sender = self.sender.clone();
        let spawned = std::thread::Builder::new().name("fortis-connect".into()).spawn(move || {
            let held = held;
            let made = TcpStream::connect_timeout(&address, left).ok();
            drop(held);
            let _ = sender.send((index, made));
        });
        if spawned.is_ok() { Started::Pending } else { Started::Failed }
    }

    fn wait(&mut self, timeout_ns: u64) -> Vec<(usize, Option<TcpStream>)> {
        let mut out = Vec::new();
        match self.finished.recv_timeout(Duration::from_nanos(timeout_ns)) {
            Ok(first) => out.push(first),
            Err(_) => return out,
        }
        out.extend(self.finished.try_iter());
        out
    }
}

/// A connection to `host` (a URL's host: a name in lower case or an address) by the deadline, within the `Network`'s
/// rules. The caller has judged the host's name already (its list, a test's loopback limit).
pub fn connect(host: &str, port: u16, deadline: Instant, hosts: Option<&Hosts>, loopback: bool) -> Result<TcpStream, Failed> {
    let addresses = permitted(lookup(host, port, deadline)?, host, hosts, loopback, egress::record())?;
    let mut threads = Threads::new(deadline);
    let deadline_ns = threads.deadline_ns();
    race(&addresses, deadline_ns, &mut threads)
}

/// An address as `network.resolve` gives it: without a zone, an IPv4-mapped IPv6 address ending in its IPv4 form.
pub fn text_of(address: &SocketAddr) -> String {
    address.ip().to_string()
}

/// `network.resolve(host)`: the first address the system's resolver gives for `host` that the `Network`'s rules permit,
/// as text, or the failure's code and host: `network.not_allowed` for a host outside the list or one whose every
/// address the rules refuse, `network.unreachable` for no address, a lookup past its deadline, or with a test's
/// `Network` a host that is not loopback (before any lookup).
pub fn resolve(hosts: Option<&Hosts>, loopback: bool, host: &str, timeout: Duration) -> Result<String, (&'static str, String)> {
    resolve_with(hosts, loopback, host, timeout, None, egress::record())
}

/// `resolve` with its seams: the resolver (None: the system's) and the record of first answers.
pub fn resolve_with(hosts: Option<&Hosts>, loopback: bool, host: &str, timeout: Duration, resolver: Option<Resolver>, record: &Scopes) -> Result<String, (&'static str, String)> {
    if !egress::permits(hosts, host) {
        return Err((egress::NOT_ALLOWED, egress::shown(host).to_string()));
    }
    let unreachable = || Err(("network.unreachable", host.to_string()));
    let (name, address) = match egress::Host::read(host) {
        None => return unreachable(),
        Some(egress::Host::Address(a)) => (a.to_string(), true),
        Some(egress::Host::Name(n)) => (n, false),
    };
    let loopback_address = address && name.parse::<IpAddr>().is_ok_and(|a| a.is_loopback());
    if (loopback && !(localhost(&name) || loopback_address)) || timeout.is_zero() {
        return unreachable();
    }
    let deadline = Instant::now() + timeout;
    let found = match lookup_with(&name, 0, deadline, resolver, &SLOTS) {
        Ok(found) => found,
        Err(_) => return unreachable(),
    };
    match permitted(found, host, hosts, loopback, record) {
        Ok(kept) => Ok(text_of(&kept[0])),
        Err(Failed::NotAllowed) => Err((egress::NOT_ALLOWED, host.to_string())),
        Err(_) => unreachable(),
    }
}
