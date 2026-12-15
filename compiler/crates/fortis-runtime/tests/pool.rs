//! Platform 4.6.1 (X-1420): the HTTP client's pool for the VM and native code, against tests/cases/http/pool.json
//! and the scripted server's keep-alive listeners (tests/python/http_kit/scripted_server.py, started here as a process
//! of its own for each row, so that no row meets another's connections); tests/python/http_kit/test_pool.py says what a
//! row holds. Reuse is counted, never timed: each row states the connections the server accepted.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

use fortis_diag::Json;
use fortis_runtime::client::{self, Settings};
use fortis_runtime::pool;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// The scripted server, which stops when its standard input closes.
struct Scripted {
    child: Child,
    stdin: Option<ChildStdin>,
    ports: Json,
}

impl Scripted {
    fn start() -> Scripted {
        let mut child = Command::new(fortis_testkit::process::python())
            .arg("-I")
            .arg(root().join("tests/python/http_kit/scripted_server.py"))
            .current_dir(root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the scripted server");
        let stdin = child.stdin.take();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Scripted { child, stdin, ports: Json::parse(line.trim()).expect("the scripted server's ports") }
    }

    fn port(&self, name: &str) -> i64 {
        self.ports.get(name).and_then(Json::as_i64).unwrap()
    }

    fn fill(&self, text: &str) -> String {
        text.replace("{keepTls}", &format!("https://127.0.0.1:{}", self.port("keepTls")))
            .replace("{keepLocalhost}", &format!("http://localhost:{}", self.port("keep")))
            .replace("{keep}", &format!("http://127.0.0.1:{}", self.port("keep")))
    }

    /// How many connections the keep-alive listeners took, asked with a client that keeps none.
    fn kept(&self) -> i64 {
        let ask = Settings { idle_timeout_ns: 0, ..Settings::default() };
        let target = format!("http://127.0.0.1:{}/keep-count", self.port("http"));
        client::request(&ask, "GET", &target, &[], "").unwrap().body.parse().unwrap()
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn authority() -> String {
    std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap()
}

fn settings(c: Option<&Json>) -> Settings {
    let int = |k: &str| c.and_then(|c| c.get(k)).and_then(Json::as_i64);
    Settings {
        idle_timeout_ns: int("idleTimeoutMs").map_or(pool::DEFAULT_IDLE_TIMEOUT_NS, |ms| ms as i128 * 1_000_000),
        max_connections: int("maxConnections").map_or(pool::DEFAULT_MAX_CONNECTIONS, |n| n as u32),
        trust: if c.and_then(|c| c.get("trust")) == Some(&Json::Bool(true)) { vec![authority()] } else { Vec::new() },
        ..Settings::default()
    }
}

/// The row's results and the connections its server accepted.
fn run(input: &Json) -> (Json, i64) {
    let server = Scripted::start();
    let settings = settings(input.get("client"));
    let mut results = Vec::new();
    for r in input.get("requests").and_then(Json::as_arr).unwrap() {
        if let Some(ms) = r.get("waitMs").and_then(Json::as_i64) {
            std::thread::sleep(Duration::from_millis(ms as u64));
        }
        let method = r.get("method").and_then(Json::as_str).unwrap();
        let body = if matches!(method, "POST" | "PUT") { "{}" } else { "" };
        let target = server.fill(r.get("target").and_then(Json::as_str).unwrap());
        results.push(match client::request(&settings, method, &target, &[], body) {
            Ok(r) => Json::Int(r.status as i64),
            Err(r) => Json::str(r.code),
        });
    }
    (Json::Arr(results), server.kept())
}

/// Every row in turn, then TLS resumption, in one test: the handshake counts are the process's.
#[test]
fn the_pool_answers_the_table_and_resumes_tls() {
    let mut wrong = Vec::new();
    for row in fortis_testkit::read_cases("http/pool.json") {
        let (results, connections) = run(&row.input);
        let want = (row.expect.get("results").unwrap().to_line(), row.expect.get("connections").and_then(Json::as_i64).unwrap());
        if (results.to_line(), connections) != want {
            wrong.push(format!("{}: {} with {connections} connections, not {} with {}", row.name, results.to_line(), want.0, want.1));
        }
    }
    assert!(wrong.is_empty(), "{} rows differ:\n{}", wrong.len(), wrong.join("\n"));

    // a client that keeps no connection still resumes its TLS session on the next one: the configuration, with its
    // session cache, is kept for the set of trusted authorities
    let server = Scripted::start();
    let fresh = Settings { idle_timeout_ns: 0, trust: vec![authority()], ..Settings::default() };
    let target = format!("https://127.0.0.1:{}/status/200", server.port("https"));
    let count = || (client::tls_handshakes(0), client::tls_handshakes(1));
    let (full, resumed) = count();
    for _ in 0..3 {
        assert_eq!(client::request(&fresh, "GET", &target, &[], "").unwrap().status, 200);
    }
    let (full_after, resumed_after) = count();
    assert!(full_after - full >= 1, "no full handshake");
    assert!(resumed_after - resumed >= 1, "no session was resumed: {} full, {} resumed", full_after - full, resumed_after - resumed);
}

/// Eight threads with at most two connections: every request answered, on at most two connections.
#[test]
fn a_bound_on_connections_holds_under_eight_threads() {
    let server = Scripted::start();
    let bounded = Settings { max_connections: 2, ..Settings::default() };
    let target = format!("http://127.0.0.1:{}/keep-slow", server.port("keep"));
    let threads: Vec<_> = (0..8).map(|_| {
        let (s, t) = (bounded.clone(), target.clone());
        std::thread::spawn(move || client::request(&s, "GET", &t, &[], "").map(|r| r.status))
    }).collect();
    let statuses: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(statuses, vec![Ok(200); 8]);
    assert!(server.kept() <= 2, "{} connections", server.kept());
}

/// A request that finds every connection busy waits only within its deadline, and then fails as a timeout. The
/// waiting request asks for a path that answers at once, on the `other` listener that counts its connections, so a
/// pool that opened a second connection would answer it and fail the test (Antigravity's review of NET, 5).
#[test]
fn a_wait_for_a_connection_ends_at_the_deadline() {
    let server = Scripted::start();
    let one = Settings { max_connections: 1, timeout_ns: 30_000_000_000, ..Settings::default() };
    let origin = format!("http://127.0.0.1:{}", server.port("other"));
    let seen = || {
        let ask = Settings { idle_timeout_ns: 0, ..Settings::default() };
        let target = format!("http://127.0.0.1:{}/seen-by-other", server.port("http"));
        client::request(&ask, "GET", &target, &[], "").unwrap().body.parse::<i64>().unwrap()
    };
    let busy = {
        let (s, t) = (one.clone(), format!("{origin}/slow"));
        std::thread::spawn(move || client::request(&s, "GET", &t, &[], "").map(|r| r.status))
    };
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while seen() < 1 && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen(), 1, "the busy request holds the one connection");
    let quick = Settings { timeout_ns: 200_000_000, ..one };
    let late = client::request(&quick, "GET", &format!("{origin}/status/200"), &[], "").unwrap_err();
    assert_eq!(late.code, client::TIMEOUT_CODE);
    assert_eq!(seen(), 1, "no second connection was opened");
    assert_eq!(busy.join().unwrap(), Ok(200));
}
