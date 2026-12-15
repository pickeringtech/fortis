//! The HTTP host on Tokio and hyper (Platform 2.3; v0.3 R1, R3; X-886, X-899), over real loopback sockets, with a
//! backend whose handlers answer `/hello` at once and `/slow/{ms}` after sleeping. Run with the HTTP stack:
//! `cargo test -p fortis-runtime --features http --test server`. `tests/python/http_kit/test_server.py` checks the
//! interpreter's server the same ways.
#![cfg(feature = "http")]
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fortis_runtime::dispatch::*;
use fortis_runtime::json;
use fortis_runtime::metrics::Registry;
use fortis_runtime::server::*;

fn route(method: &str, template: &str, segments: Vec<Segment>, kind: Kind, params: Vec<Param>) -> Route {
    Route { method: method.into(), template: template.into(), segments, kind, params, status: 200, responses: vec![], failures: vec![], auth: false, limits: Default::default(), page: false, upload: false, scopes: vec![] }
}

fn routes() -> Vec<Route> {
    let ms = Param { name: "ms".into(), place: Place::Path, scalar: Scalar::Int, optional: false, whole: false, lenient: false };
    vec![
        route("GET", "/hello", vec![Segment::Literal("hello".into())], Kind::Handler, vec![]),
        route("GET", "/slow/{ms}", vec![Segment::Literal("slow".into()), Segment::Param("ms".into(), Domain::Int(Some(0), Some(60_000)))], Kind::Handler, vec![ms]),
        route("POST", "/echo", vec![Segment::Literal("echo".into())], Kind::Handler, vec![]),
        route("GET", "/ready", vec![Segment::Literal("ready".into())], Kind::Ready, vec![]),
        route("GET", "/large", vec![Segment::Literal("large".into())], Kind::Handler, vec![]),
    ]
}

/// The length of `/large`'s answer: far more than a loopback connection's buffers hold on any host, so a client that stops
/// reading holds most of it unsent.
const LARGE: usize = 48 << 20;

struct Fake {
    records: Mutex<Vec<String>>,
}

struct FakeHandlers;

impl Handlers for FakeHandlers {
    type Value = u64;
    type Identity = ();
    fn authenticate(&mut self, _credentials: &[(String, String)]) -> Result<(), String> {
        Err("auth.missing".into())
    }
    fn decode(&mut self, _route: usize, _param: usize, json: &str, _lenient: bool) -> Result<u64, json::Invalid> {
        json.parse().map_err(|_| json::Invalid { code: "codec.invalid", detail: "not a number".into() })
    }
    fn granted(&mut self, _route: usize, _who: &()) -> bool {
        false
    }
    fn call(&mut self, route: usize, args: Vec<Arg<u64, ()>>, _request_id: &str, _template: &str) -> Result<Body, Failed> {
        if route == 4 {
            return Ok(Body { variant: None, json: Some(format!("\"{}\"", "a".repeat(LARGE - 2))), ..Body::default() });
        }
        if route == 1 {
            if let Some(Arg::Value(ms)) = args.into_iter().next() {
                std::thread::sleep(Duration::from_millis(ms));
            }
            return Ok(Body { variant: None, json: Some("\"slept\"".into()), ..Body::default() });
        }
        Ok(Body { variant: None, json: Some("\"hi\"".into()), ..Body::default() })
    }
    fn ready(&mut self) -> bool {
        true
    }
    fn now_ns(&mut self) -> i128 {
        0
    }
    /// A run of a job (X-1410): `"slow:MS"` sleeps, `"fail"` fails, anything else succeeds.
    fn run_job(&mut self, _job: usize, run: &fortis_runtime::jobs::Run) -> (Option<String>, bool) {
        match run.payload.as_deref() {
            Some(p) if p.starts_with("slow:") => {
                std::thread::sleep(Duration::from_millis(p[5..].parse().unwrap_or(0)));
                (None, false)
            }
            Some("fail") => (Some("mail.refused".into()), false),
            _ => (None, false),
        }
    }
}

impl Backend for Fake {
    type H = FakeHandlers;
    fn handlers(&self) -> FakeHandlers {
        FakeHandlers
    }
    fn record(&self, json: &str, _text: &str) {
        self.records.lock().unwrap().push(json.to_string());
    }
}

fn settings(workers: usize, capacity: usize, deadline_ms: u64) -> Settings {
    let mut s = Settings::new(0, Duration::from_millis(deadline_ms));
    s.address = IpAddr::V4(Ipv4Addr::LOCALHOST);
    s.workers = workers;
    s.capacity = capacity;
    s.signals = false;
    s
}

fn started(s: Settings) -> (Running, Arc<Fake>) {
    let fake = Arc::new(Fake { records: Mutex::new(vec![]) });
    (start(routes(), Arc::new(Registry::new()), fake.clone(), s).expect("the host binds a loopback port"), fake)
}

/// One request on its own connection: the status, the headers (lower-case names) and the body.
fn send(addr: SocketAddr, method: &str, target: &str, body: &str) -> (u16, Vec<(String, String)>, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    write!(s, "{method} {target} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).collect();
    (status, headers, body.to_string())
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

#[test]
fn shared_bodyless_responses_on_raw_sockets() {
    use fortis_diag::Json;
    for row in fortis_testkit::read_cases("http/bodyless.json") {
        let method = row.input.get("method").unwrap().as_str().unwrap();
        let status = row.input.get("status").unwrap().as_i64().unwrap() as u16;
        let mut r = route(method, "/hello", vec![Segment::Literal("hello".into())], Kind::Handler, vec![]);
        r.status = status;
        let fake = Arc::new(Fake { records: Mutex::new(vec![]) });
        let server = start(vec![r], Arc::new(Registry::new()), fake, settings(1, 8, 1000)).unwrap();
        let (status, headers, body) = send(server.address(), method, "/hello", "");
        assert_eq!(server.stop().unwrap(), Stopped::Clean);
        let headers = headers.into_iter().filter(|(k, _)| k != "date" && k != "x-request-id")
            .map(|(k, v)| (k, Json::str(v))).collect();
        let actual = Json::obj([("status", Json::Int(status.into())), ("headers", Json::Obj(headers)), ("body", Json::str(body))]);
        assert_eq!(actual, row.expect, "{}", row.name);
    }
}

#[test]
fn a_request_is_answered_through_the_dispatcher_on_a_port_the_system_chose() {
    let (server, fake) = started(settings(2, 8, 1000));
    assert_ne!(server.port(), 0);
    let (status, headers, body) = send(server.address(), "GET", "/hello", "");
    assert_eq!((status, body.as_str()), (200, "\"hi\""));
    assert_eq!(header(&headers, "content-type"), Some("application/json"));
    let rid = header(&headers, "x-request-id").unwrap().to_string();
    assert_eq!(rid.len(), 32, "a fresh 128-bit request ID");
    let (status, _, body) = send(server.address(), "GET", "/nothing", "");
    assert_eq!(status, 404);
    assert!(body.contains("\"code\":\"http.not_found\""), "{body}");
    assert_eq!(server.stop().unwrap(), Stopped::Clean);
    let records = fake.records.lock().unwrap();
    assert_eq!(records.iter().filter(|r| r.contains("\"kind\":\"access\"")).count(), 2, "{records:?}");
    assert!(records[0].contains(&rid) && records[0].contains("\"route\":\"/hello\""), "{records:?}");
}

/// X-961, D-1163: the host holds at most `max_connections` open; one more is closed as soon as it is accepted, with no
/// answer and no record, and once one closes a new connection is served.
#[test]
fn past_its_connection_cap_a_connection_is_closed_unanswered() {
    let mut s = settings(2, 8, 1000);
    s.max_connections = 3;
    let (server, fake) = started(s);
    let addr = server.address();
    let mut held: Vec<TcpStream> = (0..3).map(|_| TcpStream::connect(addr).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut extra = TcpStream::connect(addr).unwrap();
    extra.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = write!(extra, "GET /hello HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    let mut reply = Vec::new();
    let _ = extra.read_to_end(&mut reply);
    assert!(reply.is_empty(), "past the cap, no answer: {}", String::from_utf8_lossy(&reply));
    drop(held.pop());
    let end = Instant::now() + Duration::from_secs(10);
    let mut status = 0;
    while status != 200 && Instant::now() < end {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = write!(c, "GET /hello HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        status = if out.starts_with("HTTP/1.1 200") { 200 } else { 0 };
        if status != 200 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    assert_eq!(status, 200, "served once a connection closes");
    drop(held);
    let _ = server.stop();
    let records = fake.records.lock().unwrap();
    assert_eq!(records.iter().filter(|r| r.contains("\"kind\":\"access\"")).count(), 1, "the refused one is unrecorded: {records:?}");
}

/// D-1164: the status line carries the request's version (hyper's), which the interpreter's host now writes too.
#[test]
fn an_http10_request_is_answered_in_http10() {
    let (server, _) = started(settings(2, 8, 1000));
    for version in ["HTTP/1.0", "HTTP/1.1"] {
        let mut s = TcpStream::connect(server.address()).unwrap();
        write!(s, "GET /hello {version}\r\nHost: t\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with(&format!("{version} 200 ")), "{out}");
    }
}

#[test]
fn the_request_id_a_client_sends_is_kept() {
    let (server, _) = started(settings(2, 8, 1000));
    let mut s = TcpStream::connect(server.address()).unwrap();
    write!(s, "GET /hello HTTP/1.1\r\nHost: t\r\nX-Request-Id: abc-123\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.to_ascii_lowercase().contains("x-request-id: abc-123"), "{out}");
}

#[test]
fn ready_answers_while_serving() {
    let (server, _) = started(settings(2, 8, 1000));
    let (status, _, body) = send(server.address(), "GET", "/ready", "");
    assert_eq!((status, body.as_str()), (200, "\"ready\""));
}

#[test]
fn a_stop_ends_intake_and_waits_for_the_request_in_flight() {
    let (server, fake) = started(settings(2, 8, 5000));
    let addr = server.address();
    let slow = std::thread::spawn(move || send(addr, "GET", "/slow/400", ""));
    std::thread::sleep(Duration::from_millis(150));
    let t0 = Instant::now();
    assert_eq!(server.stop().unwrap(), Stopped::Clean);
    assert!(t0.elapsed() >= Duration::from_millis(150), "the stop waited for the request");
    let (status, _, body) = slow.join().unwrap();
    assert_eq!((status, body.as_str()), (200, "\"slept\""));
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err(), "intake has stopped");
    assert!(!fake.records.lock().unwrap().iter().any(|r| r.contains("still running")));
}

#[test]
fn at_the_deadline_a_request_still_running_is_reported_once() {
    let (server, fake) = started(settings(2, 8, 150));
    let addr = server.address();
    let _slow = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        let _ = write!(s, "GET /slow/1500 HTTP/1.1\r\nHost: t\r\nX-Request-Id: late-1\r\n\r\n");
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
    });
    std::thread::sleep(Duration::from_millis(150));
    let t0 = Instant::now();
    let stopped = server.stop().unwrap();
    assert!(t0.elapsed() < Duration::from_millis(1200), "the stop did not wait past the deadline");
    assert_eq!(stopped, Stopped::Deadline(vec![("late-1".into(), "/slow/{ms}".into())]));
    let records = fake.records.lock().unwrap();
    let reports: Vec<&String> = records.iter().filter(|r| r.contains("request still running at the shutdown deadline")).collect();
    assert_eq!(reports.len(), 1, "{records:?}");
    assert!(reports[0].contains("\"request\":\"late-1\"") && reports[0].contains("\"route\":\"/slow/{ms}\""), "{reports:?}");
}

/// D-2402: an answer still being sent at the shutdown deadline is a request still in flight, as the interpreter's host has
/// it: the stop reports it and fails, and never ends clean with the answer cut short. The client reads the head and a little
/// of the body, then nothing more.
#[test]
fn at_the_deadline_an_answer_still_being_sent_is_reported() {
    let (server, fake) = started(settings(2, 8, 500));
    let addr = server.address();
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "GET /large HTTP/1.1\r\nHost: t\r\nX-Request-Id: slow-reader\r\n\r\n").unwrap();
    let mut first = vec![0u8; 64 * 1024];
    s.read_exact(&mut first).unwrap();
    assert!(first.starts_with(b"HTTP/1.1 200"), "{:?}", String::from_utf8_lossy(&first[..64]));
    let t0 = Instant::now();
    let stopped = server.stop().unwrap();
    assert!(t0.elapsed() >= Duration::from_millis(500), "the stop did not wait for the answer being sent");
    assert!(t0.elapsed() < Duration::from_secs(20), "the stop waited far past the deadline");
    assert_eq!(stopped, Stopped::Deadline(vec![("slow-reader".into(), "/large".into())]));
    let records = fake.records.lock().unwrap();
    let reports: Vec<&String> = records.iter().filter(|r| r.contains("request still running at the shutdown deadline")).collect();
    assert_eq!(reports.len(), 1, "{records:?}");
    assert!(reports[0].contains("\"request\":\"slow-reader\"") && reports[0].contains("\"route\":\"/large\""), "{reports:?}");
    drop(s);
}

/// D-2402: an answer the client has read whole no longer holds its request in flight, though its connection stays open:
/// a stop then ends clean at once, without waiting for the deadline. The client reads the head and a little, waits while
/// the stop begins, then reads the rest, and keeps the connection.
#[test]
fn an_answer_sent_whole_ends_its_request_on_a_kept_connection() {
    let (server, fake) = started(settings(2, 8, 30_000));
    let addr = server.address();
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "GET /large HTTP/1.1\r\nHost: t\r\nX-Request-Id: whole\r\n\r\n").unwrap();
    let mut got = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let n = s.read(&mut chunk).unwrap();
    got.extend_from_slice(&chunk[..n]);
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let length = loop {
            if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
                let length: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().trim().parse().unwrap();
                break end + 4 + length;
            }
            let n = s.read(&mut chunk).unwrap();
            got.extend_from_slice(&chunk[..n]);
        };
        while got.len() < length {
            let n = s.read(&mut chunk).unwrap();
            assert!(n > 0, "the answer ended short: {} of {length} bytes", got.len());
            got.extend_from_slice(&chunk[..n]);
        }
        (got.len() - (length - LARGE), s)
    });
    std::thread::sleep(Duration::from_millis(100));
    let t0 = Instant::now();
    let stopped = server.stop().unwrap();
    assert_eq!(stopped, Stopped::Clean);
    assert!(t0.elapsed() < Duration::from_secs(20), "the stop waited for the deadline though the answer was sent");
    let (body, _kept) = reader.join().unwrap();
    assert_eq!(body, LARGE);
    assert!(!fake.records.lock().unwrap().iter().any(|r| r.contains("still running")));
}

#[test]
fn past_the_pool_and_its_queue_a_request_is_overloaded() {
    let (server, _) = started(settings(1, 1, 3000));
    let addr = server.address();
    let slow = std::thread::spawn(move || send(addr, "GET", "/slow/600", ""));
    std::thread::sleep(Duration::from_millis(200));
    let (status, headers, body) = send(addr, "GET", "/hello", "");
    assert_eq!(status, 503);
    assert_eq!(header(&headers, "content-type"), Some("application/problem+json"));
    assert!(body.contains("\"code\":\"http.overloaded\""), "{body}");
    assert_eq!(slow.join().unwrap().0, 200);
    // The worker and the connection give the slot back after the client has read its answer, not before it (D-2266):
    // until then a request is still past the pool and its queue, and is refused as overloaded, never otherwise; once
    // they have, it is admitted.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, headers, body) = send(addr, "GET", "/hello", "");
        if status == 200 {
            break;
        }
        assert!(status == 503 && header(&headers, "content-type") == Some("application/problem+json") && body.contains("\"code\":\"http.overloaded\""), "{status} {body}");
        assert!(Instant::now() < deadline, "not admitted again 10 s after the request in flight was answered");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_body_past_the_limit_is_413_and_one_not_utf8_is_400() {
    let mut s = settings(2, 8, 1000);
    s.limits.body = 8;
    let (server, _) = started(s);
    let (status, _, body) = send(server.address(), "POST", "/echo", "0123456789");
    assert_eq!(status, 413);
    assert!(body.contains("\"code\":\"http.too_large\""), "{body}");
    let mut c = TcpStream::connect(server.address()).unwrap();
    c.write_all(b"POST /echo HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 2\r\n\r\n\xff\xfe").unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).unwrap();
    let out = String::from_utf8_lossy(&out);
    assert!(out.starts_with("HTTP/1.1 400") && out.contains("http.bad_body"), "{out}");
}

#[test]
fn a_running_server_stops_when_it_is_destroyed() {
    let (server, _) = started(settings(2, 8, 1000));
    let addr = server.address();
    drop(server);
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
}

/// Unix only: the test signals its own process. Windows's request, Ctrl-Break, reaches every process on the console,
/// so there the served programs of conformance/tools/service_check.py, each in its own process group, prove it on
/// every backend (X-1232), and src/server.rs checks that the host takes it.
#[cfg(unix)]
#[test]
fn sigterm_stops_serve_after_the_request_in_flight() {
    // a port the system says is free; `serve` binds it on every interface's loopback address
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut s = settings(2, 8, 5000);
    s.port = port;
    s.signals = true;
    let fake = Arc::new(Fake { records: Mutex::new(vec![]) });
    let f = fake.clone();
    let serving = std::thread::spawn(move || serve(routes(), Arc::new(Registry::new()), f, s));
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let t0 = Instant::now();
    while TcpStream::connect(addr).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(10), "serve never bound its port");
        std::thread::sleep(Duration::from_millis(20));
    }
    let slow = std::thread::spawn(move || send(addr, "GET", "/slow/300", ""));
    std::thread::sleep(Duration::from_millis(100));
    let kill = std::process::Command::new("kill").args(["-TERM", &std::process::id().to_string()]).status().unwrap();
    assert!(kill.success());
    assert_eq!(serving.join().unwrap().unwrap(), Stopped::Clean);
    assert_eq!(slow.join().unwrap().0, 200, "the request in flight was answered");
}

#[test]
fn a_port_in_use_is_an_error_at_start() {
    let (server, _) = started(settings(2, 8, 1000));
    let mut s = settings(2, 8, 1000);
    s.port = server.port();
    assert!(start(routes(), Arc::new(Registry::new()), Arc::new(Fake { records: Mutex::new(vec![]) }), s).is_err());
}

/// The boundary corpus's rows for the host alone (tests/cases/http/boundary.json; X-945): those with `settings`, whose
/// slow clients the default timeouts would take 30 seconds to refuse, run against this host with the fake backend's
/// routes and the row's timeouts. tests/python/http_kit/test_boundary_corpus.py runs them against the interpreter's.
#[test]
fn the_host_holds_the_boundary_corpus_rows_for_slow_clients() {
    use fortis_testkit::{corpus, Json};
    let mut ran = 0;
    for row in fortis_testkit::read_cases("http/boundary.json") {
        let Some(t) = row.input.get("settings") else { continue };
        let ms = |k: &str| Duration::from_millis(t.get(k).and_then(Json::as_i64).unwrap() as u64);
        let mut s = settings(2, 8, 2000);
        s.timeouts = fortis_runtime::boundary::Timeouts { idle: ms("idleMs"), head: ms("headMs"), body: ms("bodyMs"), write: ms("writeMs") };
        let (server, fake) = started(s);
        let seen = corpus::converse(server.port(), row.input.get("connections").unwrap(), row.expect.get("connections").unwrap());
        server.stop().unwrap();
        let records: Vec<Json> = fake.records.lock().unwrap().iter().map(|r| Json::parse(r).unwrap()).collect();
        corpus::check(&row.name, &row.input, &row.expect, &seen, &records);
        ran += 1;
    }
    assert!(ran > 0, "the corpus has rows for the host");
}

#[test]
fn a_refused_head_is_answered_after_the_request_before_it_and_recorded_last() {
    let (server, fake) = started(settings(2, 8, 1000));
    let mut c = TcpStream::connect(server.address()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(b"GET /slow/200 HTTP/1.1\r\nHost: t\r\nX-Request-Id: p1\r\n\r\nGET /hello HTTP/1.1\r\nHost : t\r\n\r\n").unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).unwrap();
    let out = String::from_utf8_lossy(&out);
    let first = out.find("\"slept\"").expect("the first request is answered");
    let second = out.find("HTTP/1.1 400 Bad Request").expect("the second is refused");
    assert!(first < second && out.contains("http.bad_request") && out.contains("Connection: close"), "{out}");
    server.stop().unwrap();
    let records = fake.records.lock().unwrap();
    let access: Vec<&String> = records.iter().filter(|r| r.contains("\"kind\":\"access\"")).collect();
    assert_eq!(access.len(), 2, "{records:?}");
    assert!(access[0].contains("\"request\":\"p1\"") && access[1].contains("\"status\":400") && access[1].contains("\"method\":\"GET\""), "{access:?}");
}

#[test]
fn a_request_whose_body_is_still_arriving_at_a_stop_is_in_flight_and_answered() {
    // the release check's item 2 at the host: the head and half the body, then the stop, then the rest (R3)
    let (server, fake) = started(settings(2, 8, 5000));
    let addr = server.address();
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(b"POST /echo HTTP/1.1\r\nHost: t\r\nX-Request-Id: held-1\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let stopping = std::thread::spawn(move || server.stop());
    std::thread::sleep(Duration::from_millis(300));
    assert!(!stopping.is_finished(), "the stop waits for the request in flight");
    c.write_all(b"}").unwrap();
    let mut out = String::new();
    c.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    assert_eq!(stopping.join().unwrap().unwrap(), Stopped::Clean);
    assert!(fake.records.lock().unwrap().iter().any(|r| r.contains("\"request\":\"held-1\"") && r.contains("\"status\":200")));
}

#[test]
fn body_wait_releases_workers() {
    let (server, _) = started(settings(2, 16, 1000));
    let mut held = Vec::new();
    for _ in 0..3 {
        let mut socket=TcpStream::connect(server.address()).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        socket.write_all(b"POST /echo HTTP/1.1\r\nHost: test\r\nContent-Length: 7\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n").unwrap();
        let mut interim=[0;25];
        socket.read_exact(&mut interim).unwrap();
        assert_eq!(&interim,b"HTTP/1.1 100 Continue\r\n\r\n");
        held.push(socket);
    }
    let mut socket=TcpStream::connect(server.address()).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    socket.write_all(b"GET /hello HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer=String::new(); socket.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"),"{answer}");
    drop(held);
    assert_eq!(server.stop().unwrap(),Stopped::Clean);
}

#[test]
fn shared_handler_deadline_records() {
    for row in fortis_testkit::read_cases("http/deadline_records.json") {
        let mut routes = routes();
        routes[1].limits.timeout_ns = Some(row.input.get("timeout_ns").unwrap().as_i64().unwrap() as u64);
        let fake = Arc::new(Fake { records: Mutex::new(vec![]) });
        let running = start(routes, Arc::new(Registry::new()), fake.clone(), settings(2, 8, 2000)).unwrap();
        let response = send(running.address(), "GET", row.input.get("target").unwrap().as_str().unwrap(), "");
        assert_eq!(response.0 as i64, row.expect.get("status").unwrap().as_i64().unwrap(), "{}", row.name);
        running.stop().unwrap();
        let records = fake.records.lock().unwrap();
        let warnings = records.iter().filter(|r| r.contains("handler finished after request deadline")).count();
        assert_eq!(warnings as i64, row.expect.get("warnings").unwrap().as_i64().unwrap(), "{}: {records:?}", row.name);
        assert!(records.iter().any(|r| r.contains("\"timeout\":true") || r.contains("\"timeout\": true")), "{records:?}");
    }
}

/// A served host's jobs (Platform 5.5; X-1410): a runner that is not a test's.
fn served_jobs(s: &mut Settings, attempts: u32) -> Arc<fortis_runtime::jobs::Runner> {
    let spec = fortis_runtime::jobs::Spec { attempts, backoff_ns: 3_600_000_000_000, max_backoff_ns: 3_600_000_000_000, ..fortis_runtime::jobs::Spec::job("m.Shop.send") };
    let runner = Arc::new(fortis_runtime::jobs::Runner::new(vec![spec], fortis_runtime::jobs::wall_ns(), false, fortis_runtime::jobs::fresh_ids()));
    s.jobs = Some(runner.clone());
    runner
}

/// Waits for a record holding every one of `parts`, within a deadline a loaded machine meets.
fn wait_for_record(fake: &Fake, parts: &[&str]) {
    let until = Instant::now() + Duration::from_secs(20);
    while !fake.records.lock().unwrap().iter().any(|r| parts.iter().all(|p| r.contains(p))) {
        assert!(Instant::now() < until, "no record with {parts:?}: {:?}", fake.records.lock().unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Platform 5.5 (X-1410): a served host runs what is enqueued on job workers of its own and writes each run's record; a
/// stop drops the run waiting to retry with one `job.dropped` record, and ends clean.
#[test]
fn a_served_host_runs_its_jobs_and_a_stop_drops_what_waits() {
    let mut s = settings(2, 8, 2000);
    let runner = served_jobs(&mut s, 2);
    let (server, fake) = started(s);
    runner.enqueue(0, Some("ok".into()), None).unwrap();
    runner.enqueue(0, Some("fail".into()), None).unwrap();
    wait_for_record(&fake, &["\"kind\":\"job\"", "\"outcome\":\"succeeded\""]);
    wait_for_record(&fake, &["\"outcome\":\"retrying\"", "\"retry\":\"3600\""]);
    assert_eq!(server.stop().unwrap(), Stopped::Clean);
    let records = fake.records.lock().unwrap();
    let dropped: Vec<&String> = records.iter().filter(|r| r.contains("job.dropped")).collect();
    assert_eq!(dropped.len(), 1, "{records:?}");
    assert!(dropped[0].contains("\"count\":\"1\"") && dropped[0].contains("\"job\":\"m.Shop.send\""), "{dropped:?}");
    assert_eq!(runner.enqueue(0, Some("late".into()), None), Err(fortis_runtime::jobs::STOPPING));
}

/// Platform 5.5 (X-1410): a run still running at the shutdown deadline is reported as a request is, by its job and run
/// ID, and the stop fails.
#[test]
fn at_the_deadline_a_run_still_running_is_reported_once() {
    let mut s = settings(2, 8, 150);
    let runner = served_jobs(&mut s, 1);
    let (server, fake) = started(s);
    runner.enqueue(0, Some("slow:1500".into()), None).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while runner.in_flight().is_empty() {
        assert!(Instant::now() < until, "the run never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    let id = runner.in_flight()[0].id.clone();
    let t0 = Instant::now();
    let stopped = server.stop().unwrap();
    assert!(t0.elapsed() < Duration::from_millis(1200), "the stop did not wait past the deadline");
    assert_eq!(stopped, Stopped::Deadline(vec![(id.clone(), "m.Shop.send".into())]));
    let records = fake.records.lock().unwrap();
    let reports: Vec<&String> = records.iter().filter(|r| r.contains("job still running at the shutdown deadline")).collect();
    assert_eq!(reports.len(), 1, "{records:?}");
    assert!(reports[0].contains(&format!("\"run\":\"{id}\"")), "{reports:?}");
}

/// Upload routes (Platform 4.2, Uploads; X-1408): `/up` and `/small` bind upload forms, of 40 MiB and 1 KiB; `/json`
/// does not. tests/python/http_kit/test_uploads.py checks the interpreter's host the same ways.
mod uploads {
    use super::*;
    const MIB: usize = 1 << 20;

    fn upload_routes() -> Vec<Route> {
        let mut up = route("POST", "/up", vec![Segment::Literal("up".into())], Kind::Handler, vec![]);
        up.upload = true;
        up.limits.body_bytes = Some(40 * MIB);
        let mut small = route("POST", "/small", vec![Segment::Literal("small".into())], Kind::Handler, vec![]);
        small.upload = true;
        small.limits.body_bytes = Some(1024);
        vec![up, small, route("POST", "/json", vec![Segment::Literal("json".into())], Kind::Handler, vec![])]
    }

    fn served(s: Settings) -> (Running, Arc<Fake>) {
        let fake = Arc::new(Fake { records: Mutex::new(vec![]) });
        (start(upload_routes(), Arc::new(Registry::new()), fake.clone(), s).expect("the host binds a loopback port"), fake)
    }

    fn connect(addr: SocketAddr, path: &str, length: usize, body: &[u8]) -> TcpStream {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(s, "POST {path} HTTP/1.1\r\nHost: t\r\nContent-Length: {length}\r\n\r\n").unwrap();
        s.write_all(body).unwrap();
        s
    }

    /// The status, the code of a problem (or the body), and whether the answer closes the connection.
    fn answer(s: &mut TcpStream) -> (u16, String, bool) {
        let mut data = Vec::new();
        let mut buf = [0u8; 65536];
        while !data.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = s.read(&mut buf).unwrap();
            if n == 0 { break; }
            data.extend_from_slice(&buf[..n]);
        }
        let at = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&data[..at]).to_string();
        let mut rest = data[at + 4..].to_vec();
        let length: usize = head.split("\r\n").find_map(|l| l.strip_prefix("content-length: ").or(l.strip_prefix("Content-Length: "))).unwrap().parse().unwrap();
        while rest.len() < length {
            let n = s.read(&mut buf).unwrap();
            if n == 0 { break; }
            rest.extend_from_slice(&buf[..n]);
        }
        let body = String::from_utf8_lossy(&rest[..length]).to_string();
        let code = fortis_diag::Json::parse(&body).ok().and_then(|j| j.get("code").and_then(|c| c.as_str()).map(str::to_string)).unwrap_or(body);
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, code, head.to_ascii_lowercase().contains("connection: close"))
    }

    #[test]
    fn only_an_upload_route_reads_a_body_past_one_mib() {
        let (server, fake) = served(settings(2, 8, 2000));
        assert_eq!(answer(&mut connect(server.address(), "/json", 2 * MIB, b"")), (413, "http.too_large".into(), true));
        assert_eq!(answer(&mut connect(server.address(), "/up", 2 * MIB, &vec![0xff; 2 * MIB])), (200, "\"hi\"".into(), false));
        assert_eq!(answer(&mut connect(server.address(), "/json", 2, b"{}")), (200, "\"hi\"".into(), false));
        assert_eq!(server.stop().unwrap(), Stopped::Clean);
        let routes: Vec<String> = fake.records.lock().unwrap().iter().filter(|r| r.contains("\"kind\":\"access\"")).map(|r| r.split("\"route\":\"").nth(1).unwrap().split('"').next().unwrap().to_string()).collect();
        assert_eq!(routes, ["/json", "/up", "/json"]);
    }

    #[test]
    fn an_upload_routes_own_limit_is_checked_before_its_body() {
        let (server, _) = served(settings(2, 8, 2000));
        assert_eq!(answer(&mut connect(server.address(), "/small", 2048, b"")), (413, "http.too_large".into(), true));
        assert_eq!(answer(&mut connect(server.address(), "/up", 40 * MIB + 1, b"")), (413, "http.too_large".into(), true));
        assert_eq!(server.stop().unwrap(), Stopped::Clean);
    }

    /// An answer that comes within `wait`, or None.
    fn answer_within(s: &mut TcpStream, wait: Duration) -> Option<(u16, String, bool)> {
        s.set_read_timeout(Some(wait)).unwrap();
        let mut first = [0u8; 1];
        match s.peek(&mut first) { Ok(n) if n > 0 => {}, _ => return None }
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        Some(answer(s))
    }

    #[test]
    fn the_host_bounds_upload_bodies_in_memory() {
        let (server, _) = served(settings(4, 16, 2000));
        let addr = server.address();
        // three heads of 40 MiB against a bound of 80 MiB: whichever comes last is refused before its body is read, and
        // the other two wait for theirs, in whatever order the host takes them
        let mut held: Vec<TcpStream> = (0..3).map(|_| connect(addr, "/up", 40 * MIB, b"")).collect();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut refused = None;
        while refused.is_none() && Instant::now() < deadline {
            for (i, s) in held.iter_mut().enumerate() {
                if let Some(got) = answer_within(s, Duration::from_millis(100)) { refused = Some((i, got)); break; }
            }
        }
        let (at, got) = refused.expect("one of three uploads is refused");
        assert_eq!(got, (503, "http.overloaded".into(), true));
        held.remove(at);
        for s in held.iter_mut() { assert_eq!(answer_within(s, Duration::from_millis(500)), None, "a held upload waits for its body"); }
        // once one of them goes, its bytes are free again
        drop(held.remove(0));
        let deadline = Instant::now() + Duration::from_secs(10);
        let third = loop {
            let got = answer(&mut connect(addr, "/up", 1, b"x"));
            if got.0 == 200 || Instant::now() > deadline { break got; }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(third, (200, "\"hi\"".into(), false));
        drop(held);
        let _ = server.stop();
    }

    #[test]
    fn an_upload_body_has_a_second_more_for_every_64_kib() {
        let mut s = settings(2, 8, 2000);
        s.timeouts.body = Duration::from_millis(200);
        let (server, _) = served(s);
        for (path, least, most) in [("/json", 150, 1500), ("/up", 2150, 6000)] {
            let started = Instant::now();
            assert_eq!(answer(&mut connect(server.address(), path, 2 * 65536, b"")), (408, "http.timeout".into(), true), "{path}");
            let took = started.elapsed().as_millis();
            assert!((least..=most).contains(&took), "{path}: {took} ms");
        }
        let _ = server.stop();
    }
}
