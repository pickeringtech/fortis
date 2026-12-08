//! The host's lifecycle (Platform 2.3; v0.3 R1, R3; X-886, X-899): which requests the bounded pool of request tasks
//! admits, the phase `/ready` reads, and what the shutdown deadline reports. It is pure, so the interpreter's peer
//! (`interpreter/lifecycle.py`) and this one agree on the case table `tests/cases/http/lifecycle.json`. The servers
//! drive it: the Tokio one (`server`, for the VM and native code) and the interpreter's on Python's standard library.
//!
//! - **Starting, Serving, Stopping.** The host binds its port and begins serving; a stop (SIGTERM, SIGINT, or a
//!   running server's `stop`) moves it to stopping once, and `/ready` answers 503 from then on (the dispatcher reads
//!   the phase).
//! - **Admission.** A request is admitted only while serving, and only while fewer than `capacity` are in flight:
//!   the pool's workers plus its bounded queue. Past it the request is answered at once with a 503 problem,
//!   `http.overloaded`; one that arrives while stopping gets `http.stopping`.
//! - **The deadline.** After a stop, the requests in flight run to completion (a request task is synchronous code,
//!   which is never cancelled: LR 12.4). Those still running at the shutdown deadline are reported once each, by
//!   request ID and route, and the host exits 1; with none, it exits 0.

use crate::dispatch::{Phase, Response};

/// The fewest request workers a host runs (X-886): the machine's available parallelism, but never fewer than this.
pub const MIN_WORKERS: usize = 4;

/// How many admitted requests may wait for a worker, per worker (X-899): the pool's bounded queue.
pub const QUEUE_PER_WORKER: usize = 16;

/// The failure code of a request refused because the pool and its queue are full.
pub const OVERLOADED: &str = "http.overloaded";

/// The failure code of a request that arrives once the host is stopping.
pub const STOPPING: &str = "http.stopping";

/// The failure of a `serve` whose shutdown deadline passed with requests still running (R3).
pub const DEADLINE: &str = "runtime.shutdown_deadline";

/// The failure of a `serve` or `start` whose port cannot be bound (in use, or not the host's to bind): a startup
/// failure, reported once at the entry boundary (Platform 2.3).
pub const PORT_UNAVAILABLE: &str = "runtime.port_unavailable";

/// The message of the record that names a request still running at the shutdown deadline.
pub const STILL_RUNNING: &str = "request still running at the shutdown deadline";

/// The pool's workers for a machine with `available` parallelism (X-886).
pub fn workers(available: usize) -> usize {
    available.max(MIN_WORKERS)
}

/// How many requests may be in flight at once: the workers and their queue.
pub fn capacity(workers: usize) -> usize {
    workers + workers * QUEUE_PER_WORKER
}

/// The fewest connections a host holds open at once, whatever its capacity (X-961).
pub const MIN_CONNECTIONS: usize = 256;

/// How many connections a host holds open at once (X-961, D-1163): twice the requests it may have in flight, so a
/// burst past its capacity is still answered 503 `http.overloaded`, and never fewer than `MIN_CONNECTIONS`. One more is
/// closed as soon as it is accepted, unanswered and unrecorded, before the host spends a task or a buffer on it.
pub fn max_connections(capacity: usize) -> usize {
    capacity.saturating_mul(2).max(MIN_CONNECTIONS)
}

#[derive(Debug)]
pub struct Lifecycle {
    phase: Phase,
    capacity: usize,
    next: u64,
    /// the requests in flight, in arrival order: (ticket, request ID, route)
    in_flight: Vec<(u64, String, String)>,
}

impl Lifecycle {
    pub fn new(capacity: usize) -> Lifecycle {
        Lifecycle { phase: Phase::Starting, capacity, next: 0, in_flight: Vec::new() }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The port is bound: requests are admitted from now on. A host already stopping stays stopping.
    pub fn begin(&mut self) {
        if self.phase == Phase::Starting {
            self.phase = Phase::Serving;
        }
    }

    /// Admit a request: its ticket, or the failure code of the 503 problem that answers it instead.
    pub fn admit(&mut self, request_id: &str, route: &str) -> Result<u64, &'static str> {
        match self.phase {
            Phase::Serving if self.in_flight.len() < self.capacity => {
                self.next += 1;
                self.in_flight.push((self.next, request_id.to_string(), route.to_string()));
                Ok(self.next)
            }
            Phase::Serving => Err(OVERLOADED),
            Phase::Starting | Phase::Stopping => Err(STOPPING),
        }
    }

    /// An admitted request has been answered.
    pub fn finish(&mut self, ticket: u64) {
        self.in_flight.retain(|(t, _, _)| *t != ticket);
    }

    /// Stop: intake ends and `/ready` answers 503. True only for the call that stopped it.
    pub fn stop(&mut self) -> bool {
        let first = self.phase != Phase::Stopping;
        self.phase = Phase::Stopping;
        first
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// The requests still running, in arrival order, by request ID and route: at the deadline, the host reports each.
    pub fn unfinished(&self) -> Vec<(String, String)> {
        self.in_flight.iter().map(|(_, id, route)| (id.clone(), route.clone())).collect()
    }

    /// The process's exit code once the deadline is reached or nothing is in flight: 1 when a request is still
    /// running, else 0.
    pub fn exit_code(&self) -> i32 {
        if self.in_flight.is_empty() {
            0
        } else {
            1
        }
    }
}

/// The 503 problem that answers a request the host does not admit (`code` is OVERLOADED or STOPPING).
pub fn unavailable(code: &str, request_id: &str) -> Response {
    Response {
        status: 503,
        headers: vec![("Content-Type".to_string(), "application/problem+json".to_string()), ("X-Request-Id".to_string(), request_id.to_string())],
        body: crate::json::problem(503, code, request_id, None),
    }
}

/// The failure a stop that reached its deadline ends the process with (X-960); interpreter/lifecycle.py's
/// `stop_deadline_line` is the same line.
pub fn stop_deadline_line(requests: usize) -> String {
    format!("{{\"code\": \"{DEADLINE}\", \"kind\": \"runtime-failure\", \"payload\": {{\"requests\": {requests}}}, \"reported_by\": \"host\", \"rule\": \"LANG-12-04\"}}")
}

/// A stop of a server `start` started reached its deadline with `requests` still running (Platform 2.3; X-960): the
/// host has written their records. A handler cannot be cancelled (LR 12.4) and a destroyed server has no outcome to
/// fail with; the state cannot be destroyed under the handler, the program cannot go on beside it (one evaluation at a
/// time, X-954), and natively it may be running on the program's own thread. So the process ends here, with exit 1, on
/// every backend, and with no wait for the handler. What the caller holds of the output is written first.
pub fn end_at_stop_deadline(requests: usize) -> ! {
    crate::output::line(crate::output::Stream::Stderr, &stop_deadline_line(requests));
    crate::output::flush();
    std::process::exit(1)
}

/// The record that names a request still running at the shutdown deadline.
pub fn still_running(request_id: &str, route: &str) -> (String, String) {
    crate::records::request_log("error", STILL_RUNNING, "host", &[], request_id, route)
}

/// The address a host listens on (X-950): loopback for a test's `Network` (`loopback`), whatever the call names;
/// otherwise the call's `address`, an IPv4 or IPv6 literal (no zone), or None for anything else, which the host
/// reports as `runtime.port_unavailable`. interpreter/intrinsics.py's `listen_address` is the same rule.
pub fn listen_address(loopback: bool, address: &str) -> Option<std::net::IpAddr> {
    if loopback {
        return Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    }
    address.parse::<std::net::IpAddr>().ok()
}
