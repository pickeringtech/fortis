//! The client of the HTTP boundary corpus, tests/cases/http/boundary.json (the release check's item 7; X-945), for the
//! Rust harnesses: the host's (fortis-runtime/tests/server.rs) and every backend's (fortisc/tests/http_backends.rs).
//! tests/python/http_kit/test_boundary_corpus.py is its Python peer and says what a row holds.
//!
//! Each connection of a row is opened in turn and sends its `send` parts: text (each character one byte),
//! `{"repeat": text, "times": n}`, `{"pause": ms}`, or `{"shutdown": true}`, which ends the client's side. It then
//! reads the responses its expectation lists (skipping interim 1xx ones) and, when `closed`, checks that the server
//! then closes the connection. A connection with `hold` waits, open, while the next one is served, then sends its
//! `then` parts. A row with `tls` is sent over HTTPS: its harness gives `converse_with` the TLS connections.
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use crate::Json;

/// A request ID the host drew, as the table writes it.
pub const GENERATED: &str = "<generated>";

/// The response headers a row's expectation names (lower case; null for one absent).
pub const HEADERS: [&str; 4] = ["content-type", "x-request-id", "allow", "www-authenticate"];

/// A connection the corpus writes to and reads from: a socket, or TLS over one.
pub trait Stream: Read + Write {
    /// End the client's side of the connection.
    fn shutdown_write(&mut self) -> std::io::Result<()>;
    fn set_read_timeout(&self, t: Option<Duration>) -> std::io::Result<()>;
}

impl Stream for TcpStream {
    fn shutdown_write(&mut self) -> std::io::Result<()> {
        self.shutdown(Shutdown::Write)
    }

    fn set_read_timeout(&self, t: Option<Duration>) -> std::io::Result<()> {
        TcpStream::set_read_timeout(self, t)
    }
}

/// A request ID of 32 lower-case hexadecimal digits: one the host drew.
pub fn fresh(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c as u32).expect("a part's characters are bytes, below U+0100")).collect()
}

fn send_parts(s: &mut dyn Stream, parts: Option<&Json>) {
    for p in parts.and_then(Json::as_arr).map(|v| v.as_slice()).unwrap_or(&[]) {
        // a server that has refused the request may close before every byte is written: what it answered is read next
        let _ = match p {
            Json::Str(t) => s.write_all(&bytes(t)),
            _ if p.get("repeat").is_some() => {
                let unit = bytes(p.get("repeat").and_then(Json::as_str).unwrap());
                s.write_all(&unit.repeat(p.get("times").and_then(Json::as_i64).unwrap() as usize))
            }
            _ if p.get("pause").is_some() => {
                std::thread::sleep(Duration::from_millis(p.get("pause").and_then(Json::as_i64).unwrap() as u64));
                Ok(())
            }
            _ if p.get("shutdown").is_some() => s.shutdown_write(),
            other => panic!("not a part: {other:?}"),
        };
    }
}

struct Reader {
    s: Box<dyn Stream>,
    buf: Vec<u8>,
    eof: bool,
}

impl Reader {
    fn more(&mut self) -> bool {
        let mut chunk = [0u8; 65536];
        match self.s.read(&mut chunk) {
            Ok(0) => {
                self.eof = true;
                false
            }
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                true
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => false,
            Err(_) => {
                self.eof = true;
                false
            }
        }
    }

    fn response(&mut self) -> Option<Json> {
        let end = loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            if !self.more() {
                return None;
            }
        };
        let head = String::from_utf8_lossy(&self.buf[..end]).to_string();
        self.buf.drain(..end + 4);
        let mut lines = head.split("\r\n");
        let status: i64 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
        let mut headers: Vec<(String, String)> = Vec::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        if (100..200).contains(&status) {
            return self.response();
        }
        let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
        let n: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        while self.buf.len() < n && self.more() {}
        let body: Vec<u8> = self.buf.drain(..n.min(self.buf.len())).collect();
        let mut body = String::from_utf8_lossy(&body).to_string();
        let rid = header("x-request-id");
        if let Some(r) = rid.as_deref().filter(|r| fresh(r)) {
            body = body.replace(r, GENERATED);
        }
        let shown = HEADERS.iter().map(|k| {
            let v = header(k).map(|v| if *k == "x-request-id" && fresh(&v) { GENERATED.to_string() } else { v });
            (k.to_string(), v.map_or(Json::Null, Json::Str))
        });
        Some(Json::obj([("status", Json::Int(status)), ("headers", Json::obj(shown)), ("body", Json::Str(body))]))
    }

    /// Whether the server closes the connection with nothing more to read (waiting at most five seconds).
    fn closed(&mut self) -> bool {
        let _ = self.s.set_read_timeout(Some(Duration::from_secs(5)));
        if self.buf.is_empty() && !self.eof {
            self.more();
        }
        self.eof && self.buf.is_empty()
    }
}

/// Run a row's `connections` against `127.0.0.1:port`, reading what `expected` (the row's `expect.connections`)
/// lists for each: an object from each connection's name to its `responses` and whether it was `closed`.
pub fn converse(port: u16, connections: &Json, expected: &Json) -> Json {
    let connect = || Box::new(TcpStream::connect(("127.0.0.1", port)).expect("connect to the server")) as Box<dyn Stream>;
    converse_with(&connect, connections, expected)
}

/// `converse` over the connections `connect` opens (TLS ones, for a row with `tls`).
pub fn converse_with(connect: &dyn Fn() -> Box<dyn Stream>, connections: &Json, expected: &Json) -> Json {
    let mut seen = std::collections::BTreeMap::new();
    let finish = |c: &Json, s: Box<dyn Stream>, seen: &mut std::collections::BTreeMap<String, Json>| {
        let name = c.get("name").and_then(Json::as_str).unwrap();
        let want = expected.get(name).unwrap_or_else(|| panic!("no expectation for the connection {name}"));
        let n = want.get("responses").and_then(Json::as_arr).map_or(0, Vec::len);
        let mut reader = Reader { s, buf: Vec::new(), eof: false };
        let mut got = Vec::new();
        while got.len() < n {
            match reader.response() {
                Some(r) => got.push(r),
                None => break,
            }
        }
        let closed = want.get("closed").and_then(Json::as_bool) == Some(true) && reader.closed();
        seen.insert(name.to_string(), Json::obj([("responses", Json::Arr(got)), ("closed", Json::Bool(closed))]));
    };
    let mut held: Option<(&Json, Box<dyn Stream>)> = None;
    for c in connections.as_arr().unwrap() {
        let mut s = connect();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        send_parts(s.as_mut(), c.get("send"));
        if c.get("hold").and_then(Json::as_bool) == Some(true) {
            held = Some((c, s));
            continue;
        }
        finish(c, s, &mut seen);
        if let Some((hc, mut hs)) = held.take() {
            send_parts(hs.as_mut(), hc.get("then"));
            finish(hc, hs, &mut seen);
        }
    }
    Json::Obj(seen)
}

/// The access records among `records`, each `[request, method, route, status, failure]`, a drawn ID as `<generated>`.
pub fn access(records: &[Json]) -> Json {
    let text = |r: &Json, k: &str| r.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    Json::Arr(
        records
            .iter()
            .filter(|r| r.get("kind").and_then(Json::as_str) == Some("access"))
            .map(|r| {
                let id = text(r, "request");
                Json::Arr(vec![
                    Json::Str(if fresh(&id) { GENERATED.to_string() } else { id }),
                    Json::Str(text(r, "method")),
                    Json::Str(text(r, "route")),
                    r.get("status").cloned().unwrap_or(Json::Null),
                    r.get("failure").cloned().unwrap_or(Json::Null),
                ])
            })
            .collect(),
    )
}

/// Assert that what a server did on a row's connections, and the access records it wrote, are the row's.
pub fn check(tag: &str, input: &Json, expect: &Json, seen: &Json, records: &[Json]) {
    let want = expect.get("connections").unwrap();
    for c in input.get("connections").and_then(Json::as_arr).unwrap() {
        let name = c.get("name").and_then(Json::as_str).unwrap();
        assert_eq!(seen.get(name), want.get(name), "{tag}: the connection {name}");
    }
    assert_eq!(access(records), *expect.get("access").unwrap(), "{tag}: the access records");
}
