//! Platform 2.2, 4.6 (D-1062, X-1420): looking a host up and connecting to it, fortis-runtime's connect.rs and the
//! address rules of egress.rs, through their seams, against tests/cases/http/resolved_hosts.json and connect.json, the
//! tables tests/python/http_kit/test_connect.py reads too (its docstring says what a row holds). No test reaches the
//! network: the resolver is the table's, and the real connections are to loopback listeners on ports the system picks.
use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fortis_runtime::connect::{self, Connector, Failed, Resolver, Slots, Started};
use fortis_runtime::egress::{Hosts, Scope, Scopes};
use fortis_testkit::Json;

fn texts(j: &Json) -> Vec<String> {
    j.as_arr().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect()
}

fn addr(text: &str, port: u16) -> SocketAddr {
    SocketAddr::new(text.parse::<IpAddr>().unwrap(), port)
}

fn narrowed(input: &Json) -> Option<Hosts> {
    let mut hosts = None;
    for list in input.get("lists")?.as_arr().unwrap() {
        hosts = Some(Hosts::narrow(hosts.as_ref(), &texts(list)).unwrap());
    }
    hosts
}

fn shown(addresses: &[SocketAddr]) -> Json {
    Json::Arr(addresses.iter().map(|a| Json::str(&connect::text_of(a))).collect())
}

fn obj(pairs: Vec<(&str, Json)>) -> Json {
    Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn failure(code: &str) -> Json {
    obj(vec![("failure", Json::str(code))])
}

#[test]
fn every_resolved_hosts_row() {
    let mut wrong = Vec::new();
    for row in fortis_testkit::read_cases("http/resolved_hosts.json") {
        let got = if let Some(a) = row.input.get("scope").and_then(Json::as_str) {
            Json::str(Scope::of(a.parse().unwrap()).name())
        } else {
            let hosts = narrowed(&row.input);
            let loopback = row.input.get("loopback").and_then(Json::as_bool).unwrap_or(false);
            let record = Scopes::new();
            Json::Arr(row.input.get("answers").unwrap().as_arr().unwrap().iter().map(|answer| {
                let host = answer.get("host").and_then(Json::as_str).unwrap();
                let addresses = texts(answer.get("addresses").unwrap()).iter().map(|a| addr(a, 443)).collect();
                match connect::permitted(addresses, host, hosts.as_ref(), loopback, &record) {
                    Ok(kept) => shown(&kept),
                    Err(Failed::NotAllowed) => failure("network.not_allowed"),
                    Err(_) => failure("network.unreachable"),
                }
            }).collect())
        };
        if got.to_line() != row.expect.to_line() {
            wrong.push(format!("{}:\n  got  {}\n  want {}", row.name, got.to_line(), row.expect.to_line()));
        }
    }
    assert!(wrong.is_empty(), "{} rows differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// The seam's resolver: the row's answer, failing for `fails`; with no answer, it must not be asked.
fn table_resolver(answer: Option<&Json>, asked: Arc<Mutex<Vec<String>>>) -> Resolver {
    let answer = answer.cloned();
    Arc::new(move |host: &str, port: u16| -> io::Result<Vec<SocketAddr>> {
        asked.lock().unwrap().push(host.to_string());
        match &answer {
            None => panic!("{host} was looked up"),
            Some(Json::Str(s)) if s.as_str() == "fails" => Err(io::Error::other("no such host")),
            Some(list) => Ok(texts(list).iter().map(|a| addr(a, port)).collect()),
        }
    })
}

/// The seam's connector: each address's attempt finishes `afterMs` after it starts, as planned, on a clock that moves
/// only when the race waits.
struct Scripted {
    plan: Vec<(String, u64, String)>,
    t: u64,
    running: Vec<(usize, Option<u64>, bool, String)>,
    started: Vec<Json>,
}

impl Connector for Scripted {
    type Conn = String;

    fn now(&self) -> u64 {
        self.t
    }

    fn start(&mut self, index: usize, address: SocketAddr) -> Started<String> {
        let text = connect::text_of(&address);
        let (_, after, result) = self.plan.iter().find(|(a, _, _)| *a == text).unwrap().clone();
        self.started.push(Json::Arr(vec![Json::str(&text), Json::Int((self.t / 1_000_000) as i64)]));
        let at = (result != "silent").then_some(self.t + after);
        self.running.push((index, at, result == "connected", text));
        Started::Pending
    }

    fn wait(&mut self, timeout_ns: u64) -> Vec<(usize, Option<String>)> {
        let until = self.t + timeout_ns;
        match self.running.iter().filter_map(|r| r.1).min() {
            Some(at) if at <= until => {
                self.t = at;
                let mut out = Vec::new();
                self.running.sort_by_key(|r| r.0);
                self.running.retain(|(i, when, ok, text)| {
                    if *when == Some(at) {
                        out.push((*i, ok.then(|| text.clone())));
                        false
                    } else {
                        true
                    }
                });
                out
            }
            _ => {
                self.t = until;
                Vec::new()
            }
        }
    }
}

fn check_connect(input: &Json) -> Json {
    let ms = |k: &str| input.get(k).and_then(Json::as_i64).unwrap() as u64 * 1_000_000;
    if let Some(host) = input.get("lookup").and_then(Json::as_str) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let resolver = table_resolver(input.get("answer"), asked.clone());
        let slots: &'static Slots = Box::leak(Box::new(Slots::new(connect::MAX_LOOKUPS)));
        let got = match connect::lookup_with(host, 443, Instant::now() + Duration::from_secs(30), Some(resolver), slots) {
            Ok(found) => obj(vec![("addresses", shown(&found))]),
            Err(_) => failure("unreachable"),
        };
        let want: Vec<String> = input.get("answer").map(|_| host.to_string()).into_iter().collect();
        assert_eq!(*asked.lock().unwrap(), want, "{host}: who was asked");
        got
    } else if let Some(list) = input.get("interleave") {
        let addresses: Vec<SocketAddr> = texts(list).iter().map(|a| addr(a, 443)).collect();
        shown(&connect::interleaved(&addresses))
    } else if let Some(attempts) = input.get("race").and_then(Json::as_arr) {
        let plan: Vec<(String, u64, String)> = attempts.iter().map(|a| (
            a.get("address").and_then(Json::as_str).unwrap().to_string(),
            a.get("afterMs").and_then(Json::as_i64).unwrap() as u64 * 1_000_000,
            a.get("result").and_then(Json::as_str).unwrap().to_string(),
        )).collect();
        let addresses: Vec<SocketAddr> = plan.iter().map(|(a, _, _)| addr(a, 443)).collect();
        let mut scripted = Scripted { plan, t: 0, running: Vec::new(), started: Vec::new() };
        let outcome = match connect::race(&addresses, ms("deadlineMs"), &mut scripted) {
            Ok(won) => ("connected", Json::str(&won)),
            Err(Failed::Late) => ("failure", Json::str("late")),
            Err(_) => ("failure", Json::str("unreachable")),
        };
        obj(vec![("started", Json::Arr(scripted.started)), outcome])
    } else {
        let host = input.get("resolve").and_then(Json::as_str).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let resolver = table_resolver(input.get("answer"), asked.clone());
        let loopback = input.get("loopback").and_then(Json::as_bool).unwrap_or(false);
        let timeout = Duration::from_millis(input.get("timeoutMs").and_then(Json::as_i64).unwrap_or(10_000) as u64);
        let got = match connect::resolve_with(narrowed(input).as_ref(), loopback, host, timeout, Some(resolver), &Scopes::new()) {
            Ok(a) => obj(vec![("address", Json::str(&a))]),
            Err((code, host)) => obj(vec![("failure", Json::str(code)), ("host", Json::str(&host))]),
        };
        if input.get("answer").is_none() {
            assert!(asked.lock().unwrap().is_empty(), "{host} was looked up");
        }
        got
    }
}

#[test]
fn every_connect_row() {
    let mut wrong = Vec::new();
    for row in fortis_testkit::read_cases("http/connect.json") {
        let got = check_connect(&row.input);
        if got.to_line() != row.expect.to_line() {
            wrong.push(format!("{}:\n  got  {}\n  want {}", row.name, got.to_line(), row.expect.to_line()));
        }
    }
    assert!(wrong.is_empty(), "{} rows differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// A resolver that answers only when released, and its release.
fn held() -> (Resolver, Arc<(Mutex<bool>, std::sync::Condvar)>, Arc<Mutex<usize>>) {
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let entered = Arc::new(Mutex::new(0usize));
    let (g, e) = (gate.clone(), entered.clone());
    let resolver: Resolver = Arc::new(move |_host: &str, port: u16| {
        *e.lock().unwrap() += 1;
        let (open, opened) = &*g;
        let mut free = open.lock().unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        while !*free && Instant::now() < until {
            free = opened.wait_timeout(free, Duration::from_millis(100)).unwrap().0;
        }
        Ok(vec![addr("203.0.113.10", port)])
    });
    (resolver, gate, entered)
}

fn release(gate: &Arc<(Mutex<bool>, std::sync::Condvar)>) {
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
}

/// No test asserts that something happens within a time: a bound is the deadline plus two seconds.
#[test]
fn a_lookup_past_its_deadline_is_late() {
    let (resolver, gate, _) = held();
    let slots: &'static Slots = Box::leak(Box::new(Slots::new(16)));
    let began = Instant::now();
    let got = connect::lookup_with("api.example.com", 443, began + Duration::from_millis(300), Some(resolver), slots);
    assert_eq!(got, Err(Failed::Late));
    assert!(began.elapsed() < Duration::from_millis(2300), "{:?}", began.elapsed());
    release(&gate);
}

/// A lookup whose deadline has passed takes no helper and asks no resolver (Antigravity's review of NET, 4).
#[test]
fn a_lookup_past_its_deadline_before_it_starts_asks_no_one() {
    let slots: &'static Slots = Box::leak(Box::new(Slots::new(1)));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let got = connect::lookup_with("expired.example", 443, Instant::now() - Duration::from_millis(1), Some(table_resolver(None, asked.clone())), slots);
    assert_eq!(got, Err(Failed::Late));
    assert!(asked.lock().unwrap().is_empty());
    let answer = Json::Arr(vec![Json::str("203.0.113.10")]);
    let next = connect::lookup_with("next.example", 443, Instant::now() + Duration::from_secs(20), Some(table_resolver(Some(&answer), asked)), slots);
    assert_eq!(next, Ok(vec![addr("203.0.113.10", 443)]));
}

#[test]
fn the_seventeenth_lookup_waits_for_a_helper() {
    let (resolver, gate, entered) = held();
    let slots: &'static Slots = Box::leak(Box::new(Slots::new(connect::MAX_LOOKUPS)));
    let helpers: Vec<_> = (0..connect::MAX_LOOKUPS).map(|_| {
        let r = resolver.clone();
        std::thread::spawn(move || connect::lookup_with("api.example.com", 443, Instant::now() + Duration::from_secs(30), Some(r), slots))
    }).collect();
    let until = Instant::now() + Duration::from_secs(20);
    while *entered.lock().unwrap() < connect::MAX_LOOKUPS && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(*entered.lock().unwrap(), connect::MAX_LOOKUPS);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let late = connect::lookup_with("other.example", 443, Instant::now() + Duration::from_millis(300), Some(table_resolver(None, asked.clone())), slots);
    assert_eq!(late, Err(Failed::Late));
    assert!(asked.lock().unwrap().is_empty());
    release(&gate);
    for h in helpers {
        assert!(h.join().unwrap().is_ok());
    }
    let after = connect::lookup_with("api.example.com", 443, Instant::now() + Duration::from_secs(20), Some(table_resolver(Some(&Json::Arr(vec![Json::str("203.0.113.10")])), asked)), slots);
    assert_eq!(after, Ok(vec![addr("203.0.113.10", 443)]));
}

#[test]
fn a_connection_to_a_listener_on_loopback() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let s = connect::connect("127.0.0.1", port, Instant::now() + Duration::from_secs(20), None, false).unwrap();
    assert_eq!(s.peer_addr().unwrap().port(), port);
    let by_name = connect::connect("localhost", port, Instant::now() + Duration::from_secs(20), None, true).unwrap();
    assert_eq!(by_name.peer_addr().unwrap(), addr("127.0.0.1", port));
}

#[test]
fn every_address_refused_is_unreachable() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert_eq!(connect::connect("127.0.0.1", port, Instant::now() + Duration::from_secs(20), None, false).unwrap_err(), Failed::Unreachable);
}

/// A listener on `address`'s family whose queue of connections is full, with the connections that fill it: on Linux a
/// new connection's first packet is dropped, so it stands for an address that does not answer. None when the queue
/// never fills.
#[cfg(target_os = "linux")]
fn silent(address: &str) -> Option<(TcpListener, u16, Vec<std::net::TcpStream>)> {
    let listener = TcpListener::bind(format!("{address}:0")).ok()?;
    let port = listener.local_addr().unwrap().port();
    let host = address.trim_start_matches('[').trim_end_matches(']');
    let mut queued = Vec::new();
    loop {
        match std::net::TcpStream::connect_timeout(&addr(host, port), Duration::from_millis(200)) {
            Ok(s) => queued.push(s),
            Err(_) => return Some((listener, port, queued)),
        }
        if queued.len() > 4096 {
            return None;
        }
    }
}

/// An attempt that times out at the deadline makes the call late, not unreachable, though it was the last attempt
/// running (Antigravity's review of NET, 2: natively the first of five calls failed `network.unreachable`). Whether the
/// attempt's thread or the race's own wait ends first is the scheduler's choice, so this checks the real connector's
/// wiring; connect.json's row `the_last_attempt_failing_at_the_deadline_is_late` holds the order of the checks.
#[cfg(target_os = "linux")]
#[test]
fn a_silent_last_address_is_late() {
    let Some((_listener, port, queued)) = silent("127.0.0.1") else {
        eprintln!("skipped: the listener's queue never filled");
        return;
    };
    for _ in 0..3 {
        let mut threads = connect::Threads::new(Instant::now() + Duration::from_millis(300));
        let deadline = threads.deadline_ns();
        assert_eq!(connect::race(&[addr("127.0.0.1", port)], deadline, &mut threads).unwrap_err(), Failed::Late);
    }
    drop(queued);
}

/// The real race, a check of the seam's wiring: an IPv6 loopback listener whose queue of connections is full drops a
/// new connection's first packet on Linux, so it stands for an address that does not answer, beside a working IPv4
/// listener. The second attempt starts a quarter second later and wins. Linux only: another system may refuse at
/// once, which the table covers; skipped where the machine has no IPv6 loopback.
#[cfg(target_os = "linux")]
#[test]
fn a_silent_address_gives_way_to_the_next_family() {
    let Ok(silent) = TcpListener::bind("[::1]:0") else {
        eprintln!("skipped: this machine has no IPv6 loopback");
        return;
    };
    let silent_port = silent.local_addr().unwrap().port();
    // fill the listener's queue: connections it never accepts, until one is not answered
    let mut queued = Vec::new();
    let full = loop {
        match std::net::TcpStream::connect_timeout(&addr("::1", silent_port), Duration::from_millis(200)) {
            Ok(s) => queued.push(s),
            Err(_) => break true,
        }
        if queued.len() > 4096 {
            break false;
        }
    };
    if !full {
        eprintln!("skipped: the listener's queue never filled");
        return;
    }
    let working = TcpListener::bind("127.0.0.1:0").unwrap();
    let working_port = working.local_addr().unwrap().port();
    let mut threads = connect::Threads::new(Instant::now() + Duration::from_secs(20));
    let deadline = threads.deadline_ns();
    let began = Instant::now();
    let s = connect::race(&[addr("::1", silent_port), SocketAddr::new("127.0.0.1".parse().unwrap(), working_port)], deadline, &mut threads).unwrap();
    assert!(began.elapsed() >= Duration::from_millis(250), "{:?}", began.elapsed());
    assert_eq!(s.peer_addr().unwrap().port(), working_port);
    drop(queued);
}

/// D-3131 (the owner's deep review of 1.1.0, P1-5 item 4): an attempt's thread holds one of the process's attempt
/// slots until its own connection is made or fails, a lost race's included, so the threads are bounded. With one slot,
/// a silent first address holds it to the deadline and the working second address never starts: the race is late;
/// with two, the second starts a quarter second later and wins; and the silent attempt's slot comes back when its
/// thread ends, for the next race to take. Linux only, as `silent` is.
#[cfg(target_os = "linux")]
#[test]
fn attempts_share_the_process_slots() {
    let Some((_listener, silent_port, queued)) = silent("127.0.0.1") else {
        eprintln!("skipped: the listener's queue never filled");
        return;
    };
    let working = TcpListener::bind("127.0.0.1:0").unwrap();
    let working_port = working.local_addr().unwrap().port();
    let both = [addr("127.0.0.1", silent_port), addr("127.0.0.1", working_port)];
    let one: &'static Slots = Box::leak(Box::new(Slots::new(1)));
    let mut threads = connect::Threads::with_slots(Instant::now() + Duration::from_millis(600), one);
    let deadline = threads.deadline_ns();
    assert_eq!(connect::race(&both, deadline, &mut threads).unwrap_err(), Failed::Late);
    let two: &'static Slots = Box::leak(Box::new(Slots::new(2)));
    let mut threads = connect::Threads::with_slots(Instant::now() + Duration::from_secs(5), two);
    let deadline = threads.deadline_ns();
    assert_eq!(connect::race(&both, deadline, &mut threads).unwrap().peer_addr().unwrap().port(), working_port);
    let mut threads = connect::Threads::with_slots(Instant::now() + Duration::from_secs(20), one);
    let deadline = threads.deadline_ns();
    assert_eq!(connect::race(&both[1..], deadline, &mut threads).unwrap().peer_addr().unwrap().port(), working_port);
    drop(queued);
}
