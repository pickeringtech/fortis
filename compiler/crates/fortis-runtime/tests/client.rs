//! Platform 4.6, 8.3 (v0.3 R6; X-940): fortis-runtime's HTTP client against tests/cases/http/client.json and the
//! scripted server (tests/python/http_kit/scripted_server.py, started here as a process of its own), the same table
//! interpreter/http_client.py passes (tests/python/http_kit/test_client.py says what a row holds). So the VM and
//! native code send the same bytes as the interpreter and read every response alike.
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use fortis_diag::Json;
use fortis_runtime::client::{self, Settings};
use fortis_runtime::egress::Hosts;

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
}

impl Drop for Scripted {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn s<'a>(j: &'a Json, k: &str) -> &'a str {
    j.get(k).and_then(Json::as_str).unwrap_or("")
}

fn fill(text: &str, server: &Scripted, closed: u16) -> String {
    let mut t = text.to_string();
    for name in ["http", "https", "wrongName", "untrusted"] {
        let scheme = if name == "http" { "http" } else { "https" };
        t = t.replace(&format!("{{{name}}}"), &format!("{scheme}://127.0.0.1:{}", server.port(name)));
    }
    t.replace("{httpsLocalhost}", &format!("https://localhost:{}", server.port("https")))
        .replace("{httpLocalhost}", &format!("http://localhost:{}", server.port("http")))
        .replace("{other}", &format!("http://127.0.0.1:{}", server.port("other")))
        .replace("{otherLocalhost}", &format!("http://localhost:{}", server.port("other")))
        .replace("{httpPort}", &server.port("http").to_string())
        .replace("{httpsPort}", &server.port("https").to_string())
        .replace("{wrongNamePort}", &server.port("wrongName").to_string())
        .replace("{untrustedPort}", &server.port("untrusted").to_string())
        .replace("{otherPort}", &server.port("other").to_string())
        .replace("{closed}", &closed.to_string())
}

fn authority() -> String {
    std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap()
}

fn failure(code: &str) -> Json {
    let mut o = std::collections::BTreeMap::new();
    o.insert("failure".to_string(), Json::str(code));
    Json::Obj(o.into_iter().collect())
}

/// The row's call, in the expectation's form.
fn call(input: &Json, server: &Scripted) -> Json {
    match outcome(input, server) {
        Ok(r) => {
            let mut o = Vec::new();
            o.push(("status".to_string(), Json::Int(r.status as i64)));
            o.push(("headers".to_string(), Json::Arr(r.headers.iter().map(|(k, v)| Json::Arr(vec![Json::str(k), Json::str(v)])).collect())));
            o.push(("body".to_string(), Json::str(&r.body)));
            Json::Obj(o.into_iter().collect())
        }
        Err(r) => failure(r.code),
    }
}

fn outcome(input: &Json, server: &Scripted) -> Result<client::Response, client::Refused> {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let none = Json::Obj(Default::default());
    let c = input.get("client").unwrap_or(&none);
    let int = |k: &str| c.get(k).and_then(Json::as_i64);
    let mut settings = Settings {
        base: c.get("base").is_some().then(|| format!("http://127.0.0.1:{}", server.port("http"))),
        loopback: c.get("loopback").and_then(Json::as_bool).unwrap_or(false),
        timeout_ns: int("timeoutMs").map_or(client::DEFAULT_TIMEOUT_NS, |ms| ms as i128 * 1_000_000),
        max_body: int("maxBody").map_or(client::DEFAULT_MAX_BODY, |n| n as u64),
        max_redirects: int("maxRedirects").map_or(client::DEFAULT_MAX_REDIRECTS, |n| n as u32),
        trust: Vec::new(),
        hosts: None,
        max_connections: int("maxConnections").map_or(fortis_runtime::pool::DEFAULT_MAX_CONNECTIONS, |n| n as u32),
        idle_timeout_ns: int("idleTimeoutMs").map_or(fortis_runtime::pool::DEFAULT_IDLE_TIMEOUT_NS, |ms| ms as i128 * 1_000_000),
    };
    for list in c.get("hosts").and_then(Json::as_arr).into_iter().flatten() {
        let texts: Vec<&str> = list.as_arr().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        settings.hosts = Some(Hosts::narrow(settings.hosts.as_ref(), &texts).unwrap());
    }
    let mut pems = Vec::new();
    if c.get("trust").and_then(Json::as_bool) == Some(true) {
        pems.push(authority());
    }
    if let Some(t) = c.get("trustText").and_then(Json::as_str) {
        pems.push(t.to_string());
    }
    for pem in pems {
        client::check_trust(&pem)?;
        settings.trust.push(pem);
    }
    let headers: Vec<(String, String)> = input
        .get("headers")
        .and_then(Json::as_arr)
        .map(|hs| hs.iter().map(|h| (h.as_arr().unwrap()[0].as_str().unwrap().to_string(), h.as_arr().unwrap()[1].as_str().unwrap().to_string())).collect())
        .unwrap_or_default();
    client::request(&settings, s(input, "method"), &fill(s(input, "target"), server, closed), &headers, s(input, "body"))
}

#[test]
fn the_client_answers_the_table() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http/client.json")).unwrap()).unwrap();
    let server = Scripted::start();
    let mut wrong = Vec::new();
    for row in table.as_arr().unwrap() {
        let got = call(row.get("input").unwrap(), &server);
        let want = row.get("expect").unwrap();
        if got.to_line() != want.to_line() {
            wrong.push(format!("{}:\n  got  {}\n  want {}", s(row, "name"), got.to_line(), want.to_line()));
        }
    }
    assert!(wrong.is_empty(), "{} rows differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// D-1061, X-1359: the calls of a client whose `Network` was narrowed (tests/python/http_kit/test_client.py says what a
/// row expects). A host that is refused, a redirect's too, gets no connection.
#[test]
fn a_narrowed_client_answers_the_table() {
    let server = Scripted::start();
    let seen = || -> i64 {
        let target = format!("http://127.0.0.1:{}/seen-by-other", server.port("http"));
        client::request(&Settings::default(), "GET", &target, &[], "").unwrap().body.parse().unwrap()
    };
    let mut wrong = Vec::new();
    let rows = fortis_testkit::read_cases("http/client_hosts.json");
    assert!(rows.len() > 40);
    for row in rows {
        let before = seen();
        let got = outcome(&row.input, &server);
        let other = seen() - before;
        let want = |k: &str| row.expect.get(k).and_then(Json::as_str).map(|t| fill(t, &server, 0));
        let right = other == row.expect.get("other").and_then(Json::as_i64).unwrap() && match &got {
            Ok(r) => row.expect.get("status").and_then(Json::as_i64) == Some(r.status as i64) && want("body").is_none_or(|b| b == r.body),
            Err(r) => want("failure").as_deref() == Some(r.code) && match want("host") {
                Some(host) => r.payload == [("host", host)],
                None => r.payload.iter().all(|(k, _)| *k != "host"),
            },
        };
        if !right {
            wrong.push(format!("{}: {got:?}, with {other} connections to the other server", row.name));
        }
    }
    assert!(wrong.is_empty(), "{} rows differ:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn enclosing_request_deadline_caps_outgoing_calls() {
    use std::time::{Instant,Duration};
    use fortis_runtime::request_limits;
    let settings=Settings::default();
    {
        let _guard=request_limits::activate(Some(Instant::now()-Duration::from_secs(1)));
        assert_eq!(client::request(&settings,"GET","http://127.0.0.1:1/",&[],"").unwrap_err().code,"http.timeout");
    }
    let server=Scripted::start();
    let started=Instant::now();
    let _guard=request_limits::activate(Some(started+Duration::from_millis(100)));
    let target=format!("http://127.0.0.1:{}/slow",server.port("http"));
    assert_eq!(client::request(&settings,"GET",&target,&[],"").unwrap_err().code,"http.timeout");
    assert!(started.elapsed()<Duration::from_millis(1500));
}

#[test]
fn failure_targets_are_origins_only() {
    for row in fortis_testkit::read_cases("http/client_privacy.json") {
        let d = &row.input;
        let settings = Settings { base:d.get("base").and_then(|v| v.as_str()).map(str::to_string), ..Default::default() };
        let headers = d.get("headers").unwrap().as_arr().unwrap().iter().map(|v| { let v=v.as_arr().unwrap(); (v[0].as_str().unwrap().into(), v[1].as_str().unwrap().into()) }).collect::<Vec<_>>();
        let err = client::request(&settings,d.get("method").unwrap().as_str().unwrap(),d.get("target").unwrap().as_str().unwrap(),&headers, "").unwrap_err();
        assert_eq!(err.payload.iter().find(|(k,_)| *k=="target").unwrap().1, row.expect.as_str().unwrap(), "{}",row.name);
    }
}
