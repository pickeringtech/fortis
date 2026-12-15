//! The HTTP boundary's limits (Platform 2.3, 4.2; v0.3 R5, the release check's item 7; PLAT-08-04; X-945): how much
//! of a request the host reads before it answers, and how long it waits. Both hosts judge a request's head with this
//! one function, `read`: the Tokio host (`server`, for the VM and native code) in front of hyper, so that hyper only
//! ever parses a head the boundary accepted, and the interpreter's (`interpreter/server.py`) through its Python peer,
//! `interpreter/boundary.py`. The case table `tests/cases/http/heads.json` drives both.
//!
//! - **The head.** A request line of at most `LINE` bytes, else a 414 problem `http.uri_too_long`; at most `FIELDS`
//!   header fields of at most `LINE` bytes each, and at most `HEAD` bytes in all, else a 431 problem
//!   `http.headers_too_large`. Every line ends in CRLF. The request line is `method SP target SP version`: the method a
//!   token, the target in origin form (or absolute form, `http://host/path`, whose path and query are the target), of
//!   the characters a URI's path and query hold unencoded, and the version `HTTP/1.1` or `HTTP/1.0`. A field is a token,
//!   a colon and a value of visible ASCII, spaces and tabs. Anything else, a folded line included, is a 400 problem
//!   `http.bad_request`. Empty lines before the request line are ignored (RFC 9112 2.2).
//! - **The body.** Its length is the one `Content-Length` field, at most `BODY` bytes, else a 413 problem
//!   `http.too_large`; a second `Content-Length`, or one that is not digits, is a 400 problem. A request with
//!   `Transfer-Encoding` is refused, 411 `http.length_required`, so no request is framed two ways.
//! - **Time.** A connection waits `IDLE_TIMEOUT` for a request's first byte and is then closed without an answer; the
//!   head must arrive within `HEAD_TIMEOUT` of its first byte and the body within `BODY_TIMEOUT` of the head, else a
//!   408 problem `http.timeout`; a response that makes no progress for `WRITE_TIMEOUT` closes the connection.
//!
//! `read` is monotone: once it decides a prefix of the bytes, more bytes never change the decision, so a host may ask
//! it after any read from the socket. Every refusal closes the connection.

use std::time::Duration;

use crate::dispatch::Response;

/// The longest request line or header field line, without its CRLF.
pub const LINE: usize = 8 * 1024;
/// The most header fields a request may have.
pub const FIELDS: usize = 100;
/// The longest head: the request line, the fields and the empty line, with their CRLFs.
pub const HEAD: usize = 64 * 1024;
/// The largest body (X-899).
pub const BODY: usize = 1 << 20;
/// How long the head may take to arrive, from its first byte.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the body may take to arrive, from the end of the head.
pub const BODY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection waits for a request's first byte, when it opens and after each response.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a response may make no progress before the connection is closed.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// After a refusal, how long the host reads and discards what the client still sends, so that closing the
/// connection does not reset it before the client has read the answer.
pub const LINGER: Duration = Duration::from_secs(2);

pub const BAD_REQUEST: &str = "http.bad_request";
pub const URI_TOO_LONG: &str = "http.uri_too_long";
pub const HEADERS_TOO_LARGE: &str = "http.headers_too_large";
pub const LENGTH_REQUIRED: &str = "http.length_required";
pub const TOO_LARGE: &str = "http.too_large";
pub const BAD_BODY: &str = "http.bad_body";
pub const TIMEOUT: &str = "http.timeout";

/// An upload route's body limit when neither the route nor the server sets one (Platform 4.2, Uploads; X-1408).
pub const UPLOAD_BODY: usize = 8 * 1024 * 1024;
/// The least memory the host holds for upload bodies at once.
pub const UPLOAD_MEMORY: usize = 64 * 1024 * 1024;
/// The bytes that earn an upload body one more second to arrive.
pub const UPLOAD_PACE: usize = 64 * 1024;

/// The method an access record names when the request line was not read whole and valid.
pub const NO_METHOD: &str = "-";

/// How long a host waits (see the module's comment); a test may shorten them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeouts {
    pub idle: Duration,
    pub head: Duration,
    pub body: Duration,
    pub write: Duration,
}

impl Default for Timeouts {
    fn default() -> Timeouts {
        Timeouts { idle: IDLE_TIMEOUT, head: HEAD_TIMEOUT, body: BODY_TIMEOUT, write: WRITE_TIMEOUT }
    }
}

/// The bounds `read` applies; a test may lower them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub line: usize,
    pub fields: usize,
    pub head: usize,
    pub body: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { line: LINE, fields: FIELDS, head: HEAD, body: BODY }
    }
}

/// A head the boundary accepts.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub method: String,
    /// the origin-form target, the path and the query string, whichever form the request wrote
    pub target: String,
    pub http10: bool,
    pub headers: Vec<(String, String)>,
    /// the body's length
    pub length: usize,
    /// the connection closes after the response (`Connection: close`, or HTTP/1.0 without `keep-alive`)
    pub close: bool,
    /// `Expect: 100-continue`
    pub expect_continue: bool,
}

/// A head the boundary refuses: the problem's status and code, and what the access record names.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    /// the request's method once its request line was read whole and valid, else `NO_METHOD`
    pub method: String,
    /// the request's target, with its method
    pub target: Option<String>,
    /// the head's fields when all were read, so the request ID the request brings is kept
    pub headers: Option<Vec<(String, String)>>,
}

impl Refusal {
    pub fn new(status: u16, code: &'static str) -> Refusal {
        Refusal { status, code, method: NO_METHOD.to_string(), target: None, headers: None }
    }

    fn with(status: u16, code: &'static str, line: &Option<(String, String, bool)>) -> Refusal {
        let mut r = Refusal::new(status, code);
        if let Some((m, t, _)) = line {
            r.method = m.clone();
            r.target = Some(t.clone());
        }
        r
    }
}

/// What the bytes buffered so far for the next request hold.
#[derive(Clone, Debug, PartialEq)]
pub enum Read {
    /// not yet a whole head, and nothing refused
    More,
    /// a head the boundary accepts, and how many bytes it took
    Head(Head, usize),
    Refused(Refusal),
}

/// RFC 9110's `tchar`.
pub fn tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// A byte a target's path holds unencoded (the bytes hyper's `http` crate accepts there, ASCII only).
fn path_byte(b: u8) -> bool {
    matches!(b, 0x21 | 0x22 | 0x24..=0x3b | 0x3d | 0x40..=0x5f | 0x61..=0x7e)
}

/// A byte a target's query holds unencoded (as `http` accepts there, ASCII only).
fn query_byte(b: u8) -> bool {
    matches!(b, 0x21 | 0x24..=0x3b | 0x3d | 0x3f..=0x7e)
}

fn origin_form(t: &[u8]) -> bool {
    if t.first() != Some(&b'/') {
        return false;
    }
    match t.iter().position(|&b| b == b'?') {
        Some(q) => t[..q].iter().all(|&b| path_byte(b)) && t[q + 1..].iter().all(|&b| query_byte(b)),
        None => t.iter().all(|&b| path_byte(b)),
    }
}

/// The origin-form target a request line's target names, or None for a target the boundary refuses.
fn target(t: &[u8]) -> Option<String> {
    if origin_form(t) {
        return String::from_utf8(t.to_vec()).ok();
    }
    let lower = t.to_ascii_lowercase();
    let rest = if lower.starts_with(b"http://") {
        &t[7..]
    } else if lower.starts_with(b"https://") {
        &t[8..]
    } else {
        return None;
    };
    let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let (host, port) = match authority.iter().position(|&b| b == b':') {
        Some(c) => (&authority[..c], Some(&authority[c + 1..])),
        None => (authority, None),
    };
    let host_ok = !host.is_empty() && host.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let port_ok = port.map_or(true, |p| (1..=5).contains(&p.len()) && p.iter().all(u8::is_ascii_digit));
    if !host_ok || !port_ok {
        return None;
    }
    if path.is_empty() {
        return Some("/".to_string());
    }
    origin_form(path).then(|| String::from_utf8(path.to_vec()).ok()).flatten()
}

fn request_line(line: &[u8]) -> Option<(String, String, bool)> {
    let parts: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
    if parts.len() != 3 || parts[0].is_empty() || !parts[0].iter().all(|&b| tchar(b)) {
        return None;
    }
    let http10 = match parts[2] {
        b"HTTP/1.1" => false,
        b"HTTP/1.0" => true,
        _ => return None,
    };
    Some((String::from_utf8(parts[0].to_vec()).ok()?, target(parts[1])?, http10))
}

fn field(line: &[u8]) -> Option<(String, String)> {
    let colon = line.iter().position(|&b| b == b':')?;
    let (name, value) = (&line[..colon], &line[colon + 1..]);
    if name.is_empty() || !name.iter().all(|&b| tchar(b)) {
        return None;
    }
    let ows = |b: &u8| *b == b' ' || *b == b'\t';
    let start = value.iter().position(|b| !ows(b)).unwrap_or(value.len());
    let end = value.iter().rposition(|b| !ows(b)).map_or(start, |e| e + 1);
    let value = &value[start..end];
    if !value.iter().all(|&b| b == b'\t' || (0x20..=0x7e).contains(&b)) {
        return None;
    }
    Some((String::from_utf8(name.to_vec()).ok()?, String::from_utf8(value.to_vec()).ok()?))
}

fn tokens(headers: &[(String, String)], name: &str) -> Vec<String> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .flat_map(|(_, v)| v.split(',').map(|t| t.trim().to_ascii_lowercase()))
        .filter(|t| !t.is_empty())
        .collect()
}

/// The whole head's framing and connection handling.
fn finish(method: String, target: String, http10: bool, headers: Vec<(String, String)>, consumed: usize, limits: &Limits) -> Read {
    let refuse = |status, code, headers: Vec<(String, String)>| {
        Read::Refused(Refusal { status, code, method: method.clone(), target: Some(target.clone()), headers: Some(headers) })
    };
    if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding")) {
        return refuse(411, LENGTH_REQUIRED, headers);
    }
    let length = {
        let lengths: Vec<&str> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.as_str()).collect();
        match lengths.as_slice() {
            [] => Ok(0),
            [v] if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
                let digits = v.trim_start_matches('0');
                match digits.parse::<usize>() {
                    Ok(n) if digits.len() <= 9 && n <= limits.body => Ok(n),
                    _ if digits.is_empty() => Ok(0),
                    _ => Err((413, TOO_LARGE)),
                }
            }
            _ => Err((400, BAD_REQUEST)),
        }
    };
    let length = match length {
        Ok(n) => n,
        Err((status, code)) => return refuse(status, code, headers),
    };
    let connection = tokens(&headers, "connection");
    let close = connection.iter().any(|t| t == "close") || (http10 && !connection.iter().any(|t| t == "keep-alive"));
    let expect_continue = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("expect") && v.eq_ignore_ascii_case("100-continue"));
    Read::Head(Head { method, target, http10, headers, length, close, expect_continue }, consumed)
}

/// Judge the bytes buffered for the next request (see the module's comment). Each line is judged in order: its
/// length, then the head's length so far, then (for a field) the number of fields, then its syntax; a line not yet
/// whole is judged by its length and the head's alone, so the decision never depends on how the bytes arrived.
pub fn read(buf: &[u8], limits: &Limits) -> Read {
    let mut at = 0;
    while buf[at..].starts_with(b"\r\n") {
        at += 2;
    }
    let mut line: Option<(String, String, bool)> = None;
    let mut fields: Vec<(String, String)> = Vec::new();
    let too_long = |line: &Option<(String, String, bool)>| match line {
        None => Read::Refused(Refusal::new(414, URI_TOO_LONG)),
        Some(_) => Read::Refused(Refusal::with(431, HEADERS_TOO_LARGE, line)),
    };
    loop {
        let rest = &buf[at..];
        let Some(n) = rest.iter().position(|&b| b == b'\n') else {
            if rest.len() > limits.line + 1 {
                return too_long(&line);
            }
            if buf.len() > limits.head {
                return Read::Refused(Refusal::with(431, HEADERS_TOO_LARGE, &line));
            }
            return Read::More;
        };
        let raw = &rest[..n];
        if raw.len() > limits.line + 1 {
            return too_long(&line);
        }
        let end = at + n + 1;
        if end > limits.head {
            return Read::Refused(Refusal::with(431, HEADERS_TOO_LARGE, &line));
        }
        if line.is_some() && raw != b"\r" && fields.len() == limits.fields {
            return Read::Refused(Refusal::with(431, HEADERS_TOO_LARGE, &line));
        }
        let Some(content) = raw.strip_suffix(b"\r") else {
            return Read::Refused(Refusal::with(400, BAD_REQUEST, &line));
        };
        if content.contains(&b'\r') {
            return Read::Refused(Refusal::with(400, BAD_REQUEST, &line));
        }
        at = end;
        match &line {
            None => match request_line(content) {
                Some(l) => line = Some(l),
                None => return Read::Refused(Refusal::new(400, BAD_REQUEST)),
            },
            Some((method, target, http10)) => {
                if content.is_empty() {
                    return finish(method.clone(), target.clone(), *http10, fields, end, limits);
                }
                match field(content) {
                    Some(f) => fields.push(f),
                    None => return Read::Refused(Refusal::with(400, BAD_REQUEST, &line)),
                }
            }
        }
    }
}

/// How many bytes at the front of `buf` are empty lines before a request line, which a host discards as they come
/// (RFC 9112 2.2): they neither start a request nor count towards its head.
pub fn empty_lines(buf: &[u8]) -> usize {
    let mut at = 0;
    while buf[at..].starts_with(b"\r\n") {
        at += 2;
    }
    at
}

/// Whether a host should ask `read` again after `added` new bytes arrived at the end of `buf`: when a line has ended,
/// or the line not yet whole or the head has outgrown its bound. `read` is monotone, so asking at these points alone
/// finds every decision, without reading a slow client's head again for every byte.
pub fn worth_reading(buf: &[u8], added: usize, limits: &Limits) -> bool {
    let new = &buf[buf.len().saturating_sub(added)..];
    if new.contains(&b'\n') || buf.len() > limits.head {
        return true;
    }
    let tail = &buf[buf.len().saturating_sub(limits.line + 2)..];
    tail.len() > limits.line + 1 && !tail.contains(&b'\n')
}

/// The problem that answers a refusal, with `Connection: close`.
pub fn answer(r: &Refusal, request_id: &str) -> Response {
    Response {
        status: r.status,
        headers: vec![
            ("Content-Type".to_string(), "application/problem+json".to_string()),
            ("X-Request-Id".to_string(), request_id.to_string()),
            ("Connection".to_string(), "close".to_string()),
        ],
        body: crate::json::problem(r.status, r.code, request_id, None),
    }
}

/// A response as the bytes a host writes itself, after hyper has finished with the connection: the status line,
/// the headers, `Content-Length` and the body.
pub fn wire(r: &Response) -> Vec<u8> {
    let suppressed = bodyless(r.status);
    let mut out = format!("HTTP/1.1 {} {}\r\n", r.status, crate::json::title(r.status));
    for (k, v) in &r.headers {
        if suppressed && k.eq_ignore_ascii_case("content-length") { continue; }
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !suppressed { out.push_str(&format!("Content-Length: {}\r\n", r.body.len())); }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    if !suppressed { bytes.extend_from_slice(r.body.as_bytes()); }
    bytes
}

/// Statuses for which the host sends neither a body nor Content-Length (D-1295).
pub(crate) fn bodyless(status: u16) -> bool {
    (100..200).contains(&status) || matches!(status, 204 | 304)
}
