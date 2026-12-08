//! The floor of the v1.0 CRUD comparisons' latency figures (benchmarks/PREREGISTRATION-v1.0.md, X-1268): a responder
//! that does no work, so that what the load generator measures against it is the generator's own work for a request
//! and the loopback round trip, which both sides of every latency ratio carry.
//!
//!   APP__PORT=P crud-floor
//!
//! It listens on 127.0.0.1:P and answers every request of the CRUD routes at once, with the status the service's
//! answer has and a body of the same shape (a create gets 201 and a new ID, so the generator's deletes have their
//! targets): no database, no records, no metrics, no validation. It serves one connection at a time, on one thread,
//! which is all a latency phase (one client) asks: a kept-alive connection until the client closes it, or one
//! request when the request says `Connection: close`. It writes nothing on standard output or error, and SIGTERM ends
//! it. crud_bench.py runs it as one more unit of every latency phase, on the server's CPU set, and takes its median
//! from both sides' medians before a latency ratio is judged.
#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};

/// The items the template holds; a create's ID follows them.
const ITEMS: i64 = 1000;

/// A request's head: its method, its target, its body's length, whether it asks for the connection to close, and
/// where its body starts in the buffer.
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub method: String,
    pub path: String,
    pub length: usize,
    pub close: bool,
    pub end: usize,
}

/// The head of the request at the start of `buf`, once its blank line has arrived; None until then.
pub fn parse_head(buf: &[u8]) -> Result<Option<Head>, String> {
    let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&buf[..at]).map_err(|_| "a request head that is not UTF-8".to_string())?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, path) = match (first.next(), first.next()) {
        (Some(m), Some(p)) if !m.is_empty() && p.starts_with('/') => (m.to_string(), p.to_string()),
        _ => return Err(format!("a request line {:?}", text.lines().next().unwrap_or(""))),
    };
    let (mut length, mut close) = (0, false);
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(|| format!("a header {line:?}"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().map_err(|_| format!("a content length {value:?}"))?;
        } else if name.eq_ignore_ascii_case("connection") {
            close = value.split(',').any(|v| v.trim().eq_ignore_ascii_case("close"));
        }
    }
    Ok(Some(Head { method, path, length, close, end: at + 4 }))
}

/// The status and body the service would answer a request with, without doing any of its work. `next` is the last
/// ID a create gave.
pub fn answer(method: &str, path: &str, next: &mut i64) -> (u16, String) {
    let id = path.strip_prefix("/items/").and_then(|t| t.parse::<i64>().ok()).filter(|id| *id > 0);
    match (method, path, id) {
        ("GET", "/items", _) => (200, format!("{{\"count\":{ITEMS}}}")),
        ("POST", "/items", _) => {
            *next += 1;
            (201, format!("{{\"id\":{},\"name\":\"item-floor\",\"stock\":0}}", *next))
        }
        ("GET" | "PUT", _, Some(id)) => (200, format!("{{\"id\":{id},\"name\":\"item-{id}\",\"stock\":7919}}")),
        ("DELETE", _, Some(id)) => (200, format!("{{\"id\":{id}}}")),
        _ => (404, "{}".into()),
    }
}

/// A whole response: the status line, the headers the services send (the type, the length, a request ID), and the
/// body.
pub fn response(status: u16, body: &str, close: bool) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        _ => "Not Found",
    };
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\nx-request-id: 00000000000000000000000000000000\r\ncontent-length: {}\r\n",
        body.len()
    );
    if close {
        out.push_str("connection: close\r\n");
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

/// Answers one connection's requests in turn, until the client closes it or a request asks to close it.
pub fn serve(mut stream: TcpStream, next: &mut i64) -> io::Result<()> {
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    loop {
        let head = loop {
            if let Some(h) = parse_head(&buf).map_err(io::Error::other)? {
                break h;
            }
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        while buf.len() < head.end + head.length {
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let (status, body) = answer(&head.method, &head.path, next);
        stream.write_all(&response(status, &body, head.close))?;
        buf.drain(..head.end + head.length);
        if head.close {
            return Ok(());
        }
    }
}

fn main() {
    let port: u16 = match std::env::var("APP__PORT").ok().and_then(|p| p.parse().ok()) {
        Some(p) => p,
        None => {
            eprintln!("crud-floor: APP__PORT must be a port");
            std::process::exit(2);
        }
    };
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("crud-floor: cannot listen on 127.0.0.1:{port}: {e}");
            std::process::exit(1);
        }
    };
    let mut next = ITEMS;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if stream.set_nodelay(true).is_ok() {
            // a connection the client broke ends here; the next one is served
            let _ = serve(stream, &mut next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;

    #[test]
    fn a_head_is_parsed_once_its_blank_line_has_arrived() {
        assert_eq!(parse_head(b"GET /items HTTP/1.1\r\nhost: x\r\n"), Ok(None));
        let h = parse_head(b"PUT /items/3 HTTP/1.1\r\nContent-Length: 27\r\nconnection: Close\r\n\r\n{\"name\"").unwrap().unwrap();
        assert_eq!((h.method.as_str(), h.path.as_str(), h.length, h.close, h.end), ("PUT", "/items/3", 27, true, 64));
        let h = parse_head(b"GET /items HTTP/1.1\r\nconnection: keep-alive\r\n\r\n").unwrap().unwrap();
        assert_eq!((h.length, h.close), (0, false));
        assert!(parse_head(b"nonsense\r\n\r\n").is_err());
        assert!(parse_head(b"GET /items HTTP/1.1\r\ncontent-length: x\r\n\r\n").is_err());
    }

    #[test]
    fn every_route_gets_the_services_status_and_shape() {
        let mut next = ITEMS;
        assert_eq!(answer("GET", "/items", &mut next), (200, "{\"count\":1000}".into()));
        assert_eq!(answer("POST", "/items", &mut next), (201, "{\"id\":1001,\"name\":\"item-floor\",\"stock\":0}".into()));
        assert_eq!(answer("POST", "/items", &mut next).1, "{\"id\":1002,\"name\":\"item-floor\",\"stock\":0}");
        assert_eq!(answer("GET", "/items/7", &mut next), (200, "{\"id\":7,\"name\":\"item-7\",\"stock\":7919}".into()));
        assert_eq!(answer("PUT", "/items/7", &mut next).0, 200);
        assert_eq!(answer("DELETE", "/items/1001", &mut next), (200, "{\"id\":1001}".into()));
        assert_eq!(answer("GET", "/items/0", &mut next).0, 404);
        assert_eq!(answer("PATCH", "/items/1", &mut next).0, 404);
        let r = String::from_utf8(response(201, "{}", true)).unwrap();
        assert!(r.starts_with("HTTP/1.1 201 Created\r\n") && r.contains("content-length: 2\r\n") && r.ends_with("connection: close\r\n\r\n{}"));
    }

    /// The responder against a client on loopback: kept-alive requests, a body, then a request that closes.
    #[test]
    fn it_answers_a_kept_alive_connection_and_closes_when_asked() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut next = ITEMS;
            serve(stream, &mut next).unwrap();
            next
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"POST /items HTTP/1.1\r\ncontent-length: 24\r\n\r\n{\"name\":\"a\",\"stock\":1}  ").unwrap();
        c.write_all(b"GET /items/5 HTTP/1.1\r\n\r\nDELETE /items/1001 HTTP/1.1\r\nconnection: close\r\n\r\n").unwrap();
        let mut reader = io::BufReader::new(c);
        let mut statuses = Vec::new();
        let mut bodies = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            statuses.push(line.split(' ').nth(1).unwrap().to_string());
            let mut length = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h == "\r\n" {
                    break;
                }
                if let Some(v) = h.strip_prefix("content-length: ") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            bodies.push(String::from_utf8(body).unwrap());
        }
        assert_eq!(statuses, ["201", "200", "200"]);
        assert_eq!(bodies[2], "{\"id\":1001}");
        assert_eq!(server.join().unwrap(), 1001);
    }
}
