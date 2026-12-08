//! The HTTP client of `fortis.http.client` (Platform 4.6, 8.3; v0.3 R6, R13; X-932, X-940) on the Rust standard
//! library's sockets, with rustls's own blocking stream for `https` (only with the `http` feature, which every program
//! that imports `fortis.http` has), for the VM and native code. The interpreter's peer is
//! `interpreter/http_client.py`, the same algorithm: both write the same bytes and read a response by the same rules,
//! in the same order of checks, which `tests/cases/http/client.json` checks in both languages against one scripted
//! server. That module's docstring states the rules; each step below names the failure it gives.
//!
//! A call is one HTTP/1.1 exchange per request on a connection of its own (`Connection: close`), all of it within
//! the client's deadline, and the calling thread waits for it (the `block` effect). `request` is the one seam every
//! call goes through, so that a backend whose program thread must answer its own server's relayed requests while it
//! waits (native `start`, X-924) can wrap it.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::egress;

pub const BAD_REQUEST: &str = "http.bad_request";
pub const UNREACHABLE: &str = "network.unreachable";
pub const TIMEOUT_CODE: &str = "http.timeout";
pub const UNTRUSTED: &str = "http.untrusted_certificate";
pub const TLS: &str = "http.tls";
pub const TOO_LARGE: &str = "http.too_large";
pub const TOO_MANY_REDIRECTS: &str = "http.too_many_redirects";
pub const INSECURE_REDIRECT: &str = "http.insecure_redirect";
pub const BAD_RESPONSE: &str = "http.bad_response";
pub const BAD_BODY: &str = "http.bad_body";
pub const BAD_CERTIFICATE: &str = "http.bad_certificate";

/// Platform 8.3's defaults (X-940): the whole exchange, a body, redirects followed.
pub const DEFAULT_TIMEOUT_NS: i128 = 30_000_000_000;
pub const DEFAULT_MAX_BODY: u64 = 8 * 1024 * 1024;
pub const DEFAULT_MAX_REDIRECTS: u32 = 5;
/// A response's status line and header lines, in bytes, and its header lines.
pub const MAX_HEAD: usize = 64 * 1024;
pub const MAX_HEADERS: usize = 100;
const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];
const OWN_HEADERS: [&str; 4] = ["host", "content-length", "transfer-encoding", "connection"];
const CREDENTIAL_HEADERS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];

/// A response: its status, its headers in the order they came, and its body as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// A request the client refuses or cannot complete: the failure code and its payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub code: &'static str,
    pub payload: Vec<(&'static str, String)>,
}

fn refused(code: &'static str, payload: Vec<(&'static str, String)>) -> Refused {
    Refused { code, payload }
}

/// A client: where a path goes (a running server's client), whether its `Network` reaches loopback only (a test's),
/// its limits, the authorities it trusts beside the system's (PEM text), and the hosts its `Network` was narrowed to
/// (`allowHosts`; None for one that was not).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub base: Option<String>,
    pub loopback: bool,
    pub timeout_ns: i128,
    pub max_body: u64,
    pub max_redirects: u32,
    pub trust: Vec<String>,
    pub hosts: Option<egress::Hosts>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { base: None, loopback: false, timeout_ns: DEFAULT_TIMEOUT_NS, max_body: DEFAULT_MAX_BODY, max_redirects: DEFAULT_MAX_REDIRECTS, trust: Vec::new(), hosts: None }
    }
}

impl Settings {
    /// A running server's client (R13): paths go to that server, over loopback, with `https` when it serves TLS (X-942).
    pub fn server(port: u16, tls: bool) -> Settings {
        let scheme = if tls { "https" } else { "http" };
        Settings { base: Some(format!("{scheme}://127.0.0.1:{port}")), loopback: true, ..Settings::default() }
    }
}

/// A parsed absolute URL.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    /// `http` or `https`
    pub scheme: String,
    /// a name in lower case, an IPv4 address, or an IPv6 address without brackets
    pub host: String,
    pub port: u16,
    /// the path and query, starting with `/`
    pub target: String,
}

impl Url {
    fn origin(&self) -> (&str, &str, u16) {
        (&self.scheme, &self.host, self.port)
    }

    /// The `Host` header's value: the host, bracketed when IPv6, with the port unless it is the scheme's own.
    pub fn authority(&self) -> String {
        let h = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let default = if self.scheme == "https" { 443 } else { 80 };
        if self.port == default { h } else { format!("{h}:{}", self.port) }
    }

    pub fn text(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), self.target)
    }
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// A visible ASCII character: what a request target may hold (RFC 9112 3.2).
fn plain(c: char) -> bool {
    ('!'..='~').contains(&c)
}

/// Names that are tokens, and values of visible ASCII, spaces and tabs (RFC 9110 5.5, without obs-text).
pub fn valid_headers(headers: &[(String, String)]) -> bool {
    headers.iter().all(|(k, v)| token(k) && v.chars().all(|c| (' '..='~').contains(&c) || c == '\t'))
}

/// A method that is an HTTP token, a path that starts with `/` and holds only visible ASCII, and valid headers.
pub fn valid(method: &str, path: &str, headers: &[(String, String)]) -> bool {
    token(method) && path.starts_with('/') && path.chars().all(plain) && valid_headers(headers)
}

/// The value of the first header named `name`, compared without regard to ASCII case.
pub fn header<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The host of an authority: a bracketed IPv6 address, or an IPv4 address or DNS name (letters, digits, `.` and
/// `-`, starting and ending with a letter or digit, no empty label), in lower case.
fn host_of(text: &str) -> Option<String> {
    if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return inner.parse::<Ipv6Addr>().ok().map(|a| a.to_string());
    }
    let b = text.as_bytes();
    let edge = |c: u8| c.is_ascii_alphanumeric();
    let ok = !b.is_empty() && edge(b[0]) && edge(b[b.len() - 1]) && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-') && !text.contains("..");
    ok.then(|| text.to_ascii_lowercase())
}

/// An absolute `http` or `https` URL, or with `base` a reference resolved against it (RFC 3986 5.2, without dot
/// segments removed): `//host/...`, `/path`, `?query` or a relative path. A fragment is dropped.
fn failure_origin(text: &str, base: Option<&Url>) -> String {
    let url = if let Some((scheme, rest)) = text.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
        parse_url_inner(&format!("{scheme}://{authority}"), None).ok()
    } else if text.starts_with('/') { base.cloned() } else { None };
    url.map(|u| {
        let host = if u.host.contains(':') { format!("[{}]", u.host) } else { u.host };
        format!("{}://{host}:{}", u.scheme, u.port)
    }).unwrap_or_default()
}
pub fn parse_url(text: &str, base: Option<&Url>) -> Result<Url, Refused> {
    parse_url_inner(text, base).map_err(|_| refused(BAD_REQUEST, vec![("target", failure_origin(text, base))]))
}

fn parse_url_inner(text: &str, base: Option<&Url>) -> Result<Url, Refused> {
    let bad = || refused(BAD_REQUEST, vec![("target", String::new())]);
    if text.is_empty() || !text.chars().all(plain) {
        return Err(bad());
    }
    let text = text.split('#').next().unwrap_or("");
    let scheme_end = {
        let b = text.as_bytes();
        let mut i = 0;
        if !b.is_empty() && b[0].is_ascii_alphabetic() {
            i = 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b"+.-".contains(&b[i])) {
                i += 1;
            }
        }
        (i > 0 && i < b.len() && b[i] == b':').then_some(i)
    };
    let (scheme, rest) = match (scheme_end, base) {
        (Some(i), _) => {
            let scheme = text[..i].to_ascii_lowercase();
            let rest = &text[i + 1..];
            if !(scheme == "http" || scheme == "https") || !rest.starts_with("//") {
                return Err(bad());
            }
            (scheme, rest)
        }
        (None, Some(b)) => (b.scheme.clone(), text),
        (None, None) => return Err(bad()),
    };
    if let Some(after) = rest.strip_prefix("//") {
        let cut = [after.find('/'), after.find('?')].into_iter().flatten().min().unwrap_or(after.len());
        let (authority, path) = after.split_at(cut);
        if authority.contains('@') {
            return Err(bad());
        }
        let (host_text, port_text) = if authority.starts_with('[') {
            match authority.find(']') {
                Some(j) => {
                    let tail = &authority[j + 1..];
                    match tail.strip_prefix(':') {
                        Some(p) => (&authority[..=j], Some(p)),
                        None if tail.is_empty() => (authority, None),
                        None => return Err(bad()),
                    }
                }
                None => return Err(bad()),
            }
        } else {
            match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        let host = host_of(host_text).ok_or_else(bad)?;
        let port = match port_text {
            None => if scheme == "https" { 443 } else { 80 },
            Some(p) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|c| c.is_ascii_digit()) => {
                let n: u32 = p.parse().map_err(|_| bad())?;
                if !(1..=65535).contains(&n) {
                    return Err(bad());
                }
                n as u16
            }
            Some(_) => return Err(bad()),
        };
        let target = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        return Ok(Url { scheme, host, port, target });
    }
    let base = base.ok_or_else(bad)?;
    if rest.starts_with('/') {
        return Ok(Url { target: rest.to_string(), ..base.clone() });
    }
    let base_path = base.target.split('?').next().unwrap_or("");
    if rest.is_empty() || rest.starts_with('?') {
        return Ok(Url { target: format!("{base_path}{rest}"), ..base.clone() });
    }
    let directory = base_path.rsplit_once('/').map_or("", |(d, _)| d);
    Ok(Url { target: format!("{directory}/{rest}"), ..base.clone() })
}

/// Whether a host is loopback: `localhost`, 127.0.0.0/8 or `::1`. An IPv4-mapped IPv6 address is the IPv4 address it
/// maps, so `::ffff:127.0.0.1` is loopback and `::ffff:10.0.0.1` is not, as on the interpreter (D-1166;
/// tests/cases/http/loopback_hosts.json).
pub fn loopback_host(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|a| a.to_canonical().is_loopback())
}

/// The request as sent: the request line, `Host`, the caller's headers in order, `Content-Length` when there is a
/// body or the method is not GET, HEAD or DELETE, and `Connection: close`.
pub fn request_bytes(method: &str, url: &Url, headers: &[(String, String)], body: &[u8]) -> Vec<u8> {
    let mut head = format!("{method} {} HTTP/1.1\r\nHost: {}\r\n", url.target, url.authority());
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() || !matches!(method, "GET" | "HEAD" | "DELETE") {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

/// Why an exchange stopped short, before the failure is named.
enum Stop {
    Refused(Refused),
    /// the deadline passed
    Late,
    /// a response that is not HTTP/1.1 within the client's limits
    Bad,
}

impl From<Refused> for Stop {
    fn from(r: Refused) -> Stop {
        Stop::Refused(r)
    }
}

struct Deadline(Instant);

impl Deadline {
    fn new(ns: i128) -> Deadline {
        let ns = ns.clamp(0, u64::MAX as i128) as u64;
        Deadline(Instant::now().checked_add(Duration::from_nanos(ns)).unwrap_or_else(|| Instant::now() + Duration::from_secs(u32::MAX as u64)))
    }

    fn left(&self) -> Result<Duration, Stop> {
        let left = self.0.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(Stop::Late) } else { Ok(left) }
    }
}

fn timed_out(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

/// A connection: plain, or TLS over it.
enum Conn {
    Plain(TcpStream),
    #[cfg(feature = "http")]
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Conn {
    fn socket(&self) -> &TcpStream {
        match self {
            Conn::Plain(s) => s,
            #[cfg(feature = "http")]
            Conn::Tls(t) => &t.sock,
        }
    }

    fn timeout(&self, d: &Deadline) -> Result<(), Stop> {
        let left = d.left()?;
        let _ = self.socket().set_read_timeout(Some(left));
        let _ = self.socket().set_write_timeout(Some(left));
        Ok(())
    }

    fn write_all(&mut self, b: &[u8]) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.write_all(b).and_then(|()| s.flush()),
            #[cfg(feature = "http")]
            Conn::Tls(t) => t.write_all(b).and_then(|()| t.flush()),
        }
    }

    /// Some bytes, or none at the end of the connection; a TLS connection that ends without its closing alert ends
    /// as a plain one does.
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            #[cfg(feature = "http")]
            Conn::Tls(t) => match t.read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                Err(e) if !timed_out(&e) && e.kind() != std::io::ErrorKind::Interrupted => Ok(0),
                r => r,
            },
        }
    }
}

/// Reads a response within the deadline.
struct Reader<'c> {
    conn: &'c mut Conn,
    deadline: &'c Deadline,
    buf: Vec<u8>,
    eof: bool,
}

impl Reader<'_> {
    fn more(&mut self) -> Result<bool, Stop> {
        if self.eof {
            return Ok(false);
        }
        self.conn.timeout(self.deadline)?;
        let mut chunk = [0u8; 65536];
        loop {
            match self.conn.read(&mut chunk) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    return Ok(true);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if timed_out(&e) => return Err(Stop::Late),
                Err(_) => return Err(Stop::Bad),
            }
        }
    }

    /// One line without its CRLF (a bare LF also ends it), within `limit` bytes.
    fn line(&mut self, limit: usize) -> Result<Vec<u8>, Stop> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let mut out: Vec<u8> = self.buf.drain(..=i).collect();
                out.pop();
                if out.len() > limit {
                    return Err(Stop::Bad);
                }
                if out.last() == Some(&b'\r') {
                    out.pop();
                }
                return Ok(out);
            }
            if self.buf.len() > limit || !self.more()? {
                return Err(Stop::Bad);
            }
        }
    }

    fn exactly(&mut self, n: usize) -> Result<Vec<u8>, Stop> {
        while self.buf.len() < n {
            if !self.more()? {
                return Err(Stop::Bad);
            }
        }
        Ok(self.buf.drain(..n).collect())
    }

    fn rest(&mut self, limit: u64) -> Result<Vec<u8>, Stop> {
        let too_large = || Stop::Refused(refused(TOO_LARGE, vec![("limit", limit.to_string())]));
        while self.more()? {
            if self.buf.len() as u64 > limit {
                return Err(too_large());
            }
        }
        if self.buf.len() as u64 > limit {
            return Err(too_large());
        }
        Ok(std::mem::take(&mut self.buf))
    }
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// The status and headers of the final (non-1xx) response.
fn head(r: &mut Reader) -> Result<(u16, Vec<(String, String)>), Stop> {
    loop {
        let mut used = 0usize;
        let line = r.line(MAX_HEAD)?;
        used += line.len() + 2;
        let status = status_of(&line).ok_or(Stop::Bad)?;
        let mut headers = Vec::new();
        loop {
            let line = r.line(MAX_HEAD.saturating_sub(used))?;
            used += line.len() + 2;
            if used > MAX_HEAD {
                return Err(Stop::Bad);
            }
            if line.is_empty() {
                break;
            }
            let colon = line.iter().position(|&b| b == b':');
            let Some(colon) = colon else { return Err(Stop::Bad) };
            if headers.len() == MAX_HEADERS {
                return Err(Stop::Bad);
            }
            let name = latin1(&line[..colon]);
            if !token(&name) {
                return Err(Stop::Bad);
            }
            let value = latin1(&line[colon + 1..]);
            headers.push((name, value.trim_matches([' ', '\t']).to_string()));
        }
        if status >= 200 {
            return Ok((status, headers));
        }
    }
}

/// `HTTP/1.0` or `HTTP/1.1`, a space, three digits from 100 to 599, and an optional space and reason.
fn status_of(line: &[u8]) -> Option<u16> {
    let rest = line.strip_prefix(b"HTTP/1.0 ").or_else(|| line.strip_prefix(b"HTTP/1.1 "))?;
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) || (rest.len() > 3 && rest[3] != b' ') {
        return None;
    }
    let status: u16 = std::str::from_utf8(&rest[..3]).ok()?.parse().ok()?;
    (100..=599).contains(&status).then_some(status)
}

fn read_body(r: &mut Reader, method: &str, status: u16, headers: &[(String, String)], limit: u64) -> Result<Vec<u8>, Stop> {
    let too_large = || Stop::Refused(refused(TOO_LARGE, vec![("limit", limit.to_string())]));
    if method == "HEAD" || status == 204 || status == 304 {
        return Ok(Vec::new());
    }
    let te: Vec<&str> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding")).map(|(_, v)| v.as_str()).collect();
    let mut lengths: Vec<&str> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.as_str()).collect();
    lengths.sort_unstable();
    lengths.dedup();
    if !te.is_empty() {
        if te.len() != 1 || !te[0].eq_ignore_ascii_case("chunked") || !lengths.is_empty() {
            return Err(Stop::Bad);
        }
        let mut out = Vec::new();
        loop {
            let line = r.line(1024)?;
            let size_text = latin1(line.split(|&b| b == b';').next().unwrap_or(&[]));
            let size_text = size_text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
            if size_text.is_empty() || size_text.len() > 16 || !size_text.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Stop::Bad);
            }
            let size = u64::from_str_radix(size_text, 16).map_err(|_| Stop::Bad)?;
            if size == 0 {
                while !r.line(MAX_HEAD)?.is_empty() {}
                return Ok(out);
            }
            // a size near 2^64 must not wrap the sum past the limit (release builds have no overflow checks)
            if (out.len() as u64).checked_add(size).map_or(true, |total| total > limit) {
                return Err(too_large());
            }
            out.extend(r.exactly(size as usize)?);
            if r.exactly(2)? != b"\r\n" {
                return Err(Stop::Bad);
            }
        }
    }
    if !lengths.is_empty() {
        let n = lengths[0];
        if lengths.len() != 1 || n.is_empty() || n.len() > 18 || !n.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Stop::Bad);
        }
        let n: u64 = n.parse().map_err(|_| Stop::Bad)?;
        if n > limit {
            return Err(too_large());
        }
        return r.exactly(n as usize);
    }
    r.rest(limit)
}

/// Refuses a host the client's `Network` does not reach: one outside the list it was narrowed to (`allowHosts`,
/// X-1359), or with a test's `Network` any but loopback. `url.host` is what the connection is made to, and this is
/// where every connection starts, a redirect's too, so nothing is looked up or connected to before it.
fn check_host(url: &Url, settings: &Settings) -> Result<(), Stop> {
    let refuse = |code| Err(Stop::Refused(refused(code, vec![("host", url.authority())])));
    if !egress::permits(settings.hosts.as_ref(), &url.host) {
        return refuse(egress::NOT_ALLOWED);
    }
    if settings.loopback && !loopback_host(&url.host) {
        return refuse(UNREACHABLE);
    }
    Ok(())
}

fn connect(url: &Url, settings: &Settings, d: &Deadline) -> Result<TcpStream, Stop> {
    check_host(url, settings)?;
    let unreachable = || Stop::Refused(refused(UNREACHABLE, vec![("host", url.authority())]));
    let host = if url.host == "localhost" { "localhost".to_string() } else { url.host.clone() };
    let addrs: Vec<SocketAddr> = match (host.as_str(), url.port).to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(_) => return Err(unreachable()),
    };
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, d.left()?) {
            Ok(s) => return Ok(s),
            Err(e) if timed_out(&e) => return Err(Stop::Late),
            Err(_) => continue,
        }
    }
    Err(unreachable())
}

#[cfg(feature = "http")]
mod tls {
    use super::*;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, ServerName};
    use std::sync::{Arc, OnceLock};

    /// The system's certificate authorities, read once: the file `SSL_CERT_FILE` names, else the first bundle found
    /// where Linux distributions and macOS keep one.
    fn system() -> &'static Vec<CertificateDer<'static>> {
        static ROOTS: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();
        ROOTS.get_or_init(|| {
            let mut files: Vec<String> = std::env::var("SSL_CERT_FILE").into_iter().collect();
            files.extend(["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/ca-bundle.pem", "/etc/ssl/cert.pem", "/usr/local/etc/openssl/cert.pem"].map(String::from));
            for f in files {
                if let Ok(bytes) = std::fs::read(&f) {
                    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&bytes).filter_map(Result::ok).collect();
                    if !certs.is_empty() {
                        return certs;
                    }
                }
            }
            Vec::new()
        })
    }

    /// The certificates of PEM text, each of which parses as an authority; none, or one that does not, is
    /// `http.bad_certificate`.
    pub fn authorities(pem: &str) -> Result<Vec<CertificateDer<'static>>, Refused> {
        let bad = || refused(BAD_CERTIFICATE, vec![]);
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<Result<_, _>>().map_err(|_| bad())?;
        if certs.is_empty() {
            return Err(bad());
        }
        let mut store = rustls::RootCertStore::empty();
        for c in &certs {
            store.add(c.clone()).map_err(|_| bad())?;
        }
        Ok(certs)
    }

    fn config(trust: &[String]) -> Result<Arc<rustls::ClientConfig>, Stop> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(system().iter().cloned());
        for pem in trust {
            for c in authorities(pem)? {
                roots.add(c).map_err(|_| Stop::Refused(refused(BAD_CERTIFICATE, vec![])))?;
            }
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Stop::Refused(refused(TLS, vec![])))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    }

    /// TLS over `sock`, the certificate verified for the URL's host.
    pub fn wrap(sock: TcpStream, url: &Url, settings: &Settings, d: &Deadline) -> Result<Conn, Stop> {
        let host = || vec![("host", url.authority())];
        let name = match url.host.parse::<IpAddr>() {
            Ok(ip) => ServerName::IpAddress(ip.into()),
            Err(_) => ServerName::try_from(url.host.clone()).map_err(|_| Stop::Refused(refused(TLS, host())))?,
        };
        let conn = rustls::ClientConnection::new(config(&settings.trust)?, name).map_err(|_| Stop::Refused(refused(TLS, host())))?;
        let mut stream = rustls::StreamOwned::new(conn, sock);
        while stream.conn.is_handshaking() {
            let left = d.left()?;
            let _ = stream.sock.set_read_timeout(Some(left));
            let _ = stream.sock.set_write_timeout(Some(left));
            match stream.conn.complete_io(&mut stream.sock) {
                Ok(_) => {}
                Err(e) if timed_out(&e) => return Err(Stop::Late),
                Err(e) => {
                    let untrusted = e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()).is_some_and(|r| matches!(r, rustls::Error::InvalidCertificate(_)));
                    return Err(Stop::Refused(refused(if untrusted { UNTRUSTED } else { TLS }, host())));
                }
            }
        }
        Ok(Conn::Tls(Box::new(stream)))
    }
}

/// PEM text holding at least one certificate, each of which parses (`client.trusting(...)`).
pub fn check_trust(pem: &str) -> Result<(), Refused> {
    #[cfg(feature = "http")]
    {
        tls::authorities(pem).map(|_| ())
    }
    #[cfg(not(feature = "http"))]
    {
        let _ = pem;
        Err(refused(TLS, vec![]))
    }
}

fn once(settings: &Settings, method: &str, url: &Url, headers: &[(String, String)], body: &[u8], d: &Deadline) -> Result<(u16, Vec<(String, String)>, Vec<u8>), Stop> {
    if crate::tracing::suppressed() { return once_untraced(settings, method, url, headers, body, d); }
    let begun = Instant::now();
    use crate::tracing::{self, Attribute as A};
    let named = if crate::metrics::method_label(method) == "other" { "_OTHER" } else { method };
    let mut span = tracing::start(named, 3, vec![
        ("http.request.method".into(), A::String(named.into())),
        ("server.address".into(), A::String(url.host.clone())),
        ("server.port".into(), A::Int(url.port as i64)),
        ("url.scheme".into(), A::String(url.scheme.clone())),
    ], None);
    let mut sent = headers.to_vec();
    if let Some(s) = &span {
        sent.retain(|(k,_)| !["traceparent","tracestate","baggage"].iter().any(|n| k.eq_ignore_ascii_case(n)));
        sent.extend(s.headers());
    }
    let result = once_untraced(settings, method, url, &sent, body, d);
    let status = match &result {
        Ok((status,_,_)) => {
            if let Some(s) = &mut span { s.attribute("http.response.status_code", A::Int(*status as i64)); }
            status.to_string()
        }
        Err(_) => "error".into(),
    };
    crate::metrics::registry().record_client(method, &url.host, &status, begun.elapsed().as_nanos() as i128);
    if let Some(s) = span { s.finish(); }
    result
}

fn once_untraced(settings: &Settings, method: &str, url: &Url, headers: &[(String, String)], body: &[u8], d: &Deadline) -> Result<(u16, Vec<(String, String)>, Vec<u8>), Stop> {
    let host = || vec![("host", url.authority())];
    let sock = connect(url, settings, d)?;
    let mut conn = if url.scheme == "https" {
        #[cfg(feature = "http")]
        {
            tls::wrap(sock, url, settings, d)?
        }
        #[cfg(not(feature = "http"))]
        {
            drop(sock);
            return Err(Stop::Refused(refused(TLS, host())));
        }
    } else {
        Conn::Plain(sock)
    };
    conn.timeout(d)?;
    match conn.write_all(&request_bytes(method, url, headers, body)) {
        Ok(()) => {}
        Err(e) if timed_out(&e) => return Err(Stop::Late),
        Err(_) => return Err(Stop::Refused(refused(UNREACHABLE, host()))),
    }
    let mut r = Reader { conn: &mut conn, deadline: d, buf: Vec::new(), eof: false };
    let (status, got) = head(&mut r)?;
    let data = read_body(&mut r, method, status, &got, settings.max_body)?;
    Ok((status, got, data))
}

/// One call: the response, or the failure (the order of checks is interpreter/http_client.py's).
pub fn request(settings: &Settings, method: &str, target: &str, headers: &[(String, String)], body: &str) -> Result<Response, Refused> {
    let base = match &settings.base {
        Some(b) => Some(parse_url(b, None)?),
        None => None,
    };
    let bad = || refused(BAD_REQUEST, vec![("method", method.to_string()), ("target", failure_origin(target, base.as_ref()))]);
    if !token(method) {
        return Err(bad());
    }
    let mut url = match &base {
        Some(b) if target.starts_with('/') => Url { target: target.to_string(), ..b.clone() },
        _ => parse_url(target, None).map_err(|_| bad())?,
    };
    if !url.target.chars().all(plain) || !valid_headers(headers) || headers.iter().any(|(k, _)| OWN_HEADERS.iter().any(|o| k.eq_ignore_ascii_case(o))) {
        return Err(bad());
    }
    let mut method = method.to_string();
    let mut data = body.as_bytes().to_vec();
    let mut headers = headers.to_vec();
    let left = crate::request_limits::remaining();
    if left.is_some_and(|d| d.is_zero()) { return Err(refused(TIMEOUT_CODE, vec![("host", url.authority())])) }
    let d = Deadline::new(left.map_or(settings.timeout_ns, |d| settings.timeout_ns.min(d.as_nanos() as i128)));
    let mut followed = 0u32;
    let named = |stop: Stop, url: &Url| match stop {
        Stop::Refused(r) => r,
        Stop::Late => refused(TIMEOUT_CODE, vec![("host", url.authority())]),
        Stop::Bad => refused(BAD_RESPONSE, vec![("host", url.authority())]),
    };
    let (status, got, raw) = loop {
        let (status, got, raw) = once(settings, &method, &url, &headers, &data, &d).map_err(|s| named(s, &url))?;
        let location = header(&got, "location").map(str::to_string);
        let Some(location) = location.filter(|_| REDIRECTS.contains(&status) && settings.max_redirects > 0) else {
            break (status, got, raw);
        };
        if followed == settings.max_redirects {
            return Err(refused(TOO_MANY_REDIRECTS, vec![("limit", settings.max_redirects.to_string())]));
        }
        followed += 1;
        let next = parse_url(&location, Some(&url)).map_err(|_| refused(BAD_RESPONSE, vec![("host", url.authority())]))?;
        if url.scheme == "https" && next.scheme == "http" {
            return Err(refused(INSECURE_REDIRECT, vec![("host", next.authority())]));
        }
        if status == 303 || (matches!(status, 301 | 302) && method == "POST") {
            if method != "HEAD" {
                method = "GET".to_string();
            }
            data.clear();
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        }
        if next.origin() != url.origin() {
            headers.retain(|(k, _)| !CREDENTIAL_HEADERS.iter().any(|c| k.eq_ignore_ascii_case(c)));
        }
        url = next;
    };
    let body = String::from_utf8(raw).map_err(|_| refused(BAD_BODY, vec![("host", url.authority())]))?;
    Ok(Response { status, headers: got, body })
}

/// One request to a running server on loopback (R13): `request` with that server as the base.
pub fn exchange(port: u16, method: &str, path: &str, headers: &[(String, String)], body: &str) -> Result<Response, Refused> {
    request(&Settings::server(port, false), method, path, headers, body)
}

/// A TLS connection to `127.0.0.1:port` whose handshake is done, verified against the authorities in `pem`: raw
/// bytes over HTTPS, for a test that writes what no client would (the boundary corpus over HTTPS, X-945).
#[cfg(feature = "http")]
pub struct TlsStream(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>);

#[cfg(feature = "http")]
pub fn tls_stream(port: u16, pem: &str) -> std::io::Result<TlsStream> {
    let failed = |what: &str| std::io::Error::other(format!("no TLS connection to port {port}: {what}"));
    let mut settings = Settings::server(port, true);
    settings.trust.push(pem.to_string());
    let url = parse_url(&format!("https://127.0.0.1:{port}/"), None).map_err(|r| failed(r.code))?;
    let d = Deadline::new(settings.timeout_ns);
    let sock = connect(&url, &settings, &d).map_err(|_| failed("connect"))?;
    match tls::wrap(sock, &url, &settings, &d) {
        Ok(Conn::Tls(s)) => Ok(TlsStream(s)),
        _ => Err(failed("handshake")),
    }
}

#[cfg(feature = "http")]
impl TlsStream {
    /// Ends the client's side: `close_notify`, then the socket's write half.
    pub fn shutdown_write(&mut self) -> std::io::Result<()> {
        self.0.conn.send_close_notify();
        self.0.flush()?;
        self.0.sock.shutdown(std::net::Shutdown::Write)
    }

    pub fn set_read_timeout(&self, t: Option<Duration>) -> std::io::Result<()> {
        self.0.sock.set_read_timeout(t)
    }
}

#[cfg(feature = "http")]
impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(feature = "http")]
impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::Ipv4Addr;
    use std::net::TcpListener;

    /// A one-request server that answers with what it was sent: the request line, its headers and its body.
    fn echo_once() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut seen = String::new();
            let mut length = 0;
            loop {
                let mut l = String::new();
                r.read_line(&mut l).unwrap();
                if l == "\r\n" {
                    break;
                }
                if let Some(n) = l.strip_prefix("Content-Length: ") {
                    length = n.trim().parse().unwrap();
                }
                seen.push_str(&l);
            }
            let mut body = vec![0; length];
            r.read_exact(&mut body).unwrap();
            seen.push_str(&String::from_utf8(body).unwrap());
            let mut w = s;
            write!(w, "HTTP/1.1 203 Fine\r\nX-Echo: 1\r\nContent-Length: {}\r\n\r\n{}", seen.len(), seen).unwrap();
        });
        port
    }

    #[test]
    fn a_request_carries_its_method_path_headers_and_body() {
        let port = echo_once();
        let r = exchange(port, "PATCH", "/a/b?c=1", &[("X-One".into(), "1".into())], "{\"k\":\"ü\"}").unwrap();
        assert_eq!(r.status, 203);
        assert_eq!(header(&r.headers, "x-echo"), Some("1"));
        assert!(r.body.starts_with("PATCH /a/b?c=1 HTTP/1.1\r\n"), "{}", r.body);
        assert!(r.body.contains("X-One: 1\r\n") && r.body.contains("Content-Length: 10\r\n") && r.body.ends_with("{\"k\":\"ü\"}"), "{}", r.body);
    }

    #[test]
    fn a_malformed_request_is_refused_before_sending() {
        for (m, p, h) in [("GE T", "/", vec![]), ("", "/", vec![]), ("GET", "relative", vec![]), ("GET", "/a b", vec![]), ("GET", "/a\0", vec![]),
                          ("GET", "/", vec![("Bad Name".to_string(), "v".to_string())]), ("GET", "/", vec![("X".to_string(), "a\r\nb".to_string())])] {
            assert_eq!(exchange(1, m, p, &h, "").unwrap_err().code, BAD_REQUEST, "{m:?} {p:?} {h:?}");
        }
        assert!(valid("OPTIONS", "/x", &[("X-Tab".into(), "a\tb".into())]));
    }

    #[test]
    fn a_server_that_cannot_be_reached_is_unreachable() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        assert_eq!(exchange(port, "GET", "/", &[], "").unwrap_err().code, UNREACHABLE);
    }

    #[test]
    fn a_url_is_absolute_http_or_https() {
        let u = parse_url("HTTPS://Example.COM/a?b=1#frag", None).unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.port, u.target.as_str()), ("https", "example.com", 443, "/a?b=1"));
        assert_eq!(u.authority(), "example.com");
        assert_eq!(parse_url("http://[::1]:8080", None).unwrap().authority(), "[::1]:8080");
        assert_eq!(parse_url("http://h?q", None).unwrap().target, "/?q");
        for bad in ["", "/a", "a", "ftp://h/", "http:/h", "http://", "http://u@h/", "http://h:0/", "http://h:65536/", "http://h:x/", "http://a..b/", "http://-h/", "http://h /", "http://[zz]/", "http://h/\0"] {
            assert!(parse_url(bad, None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_reference_resolves_against_the_current_url() {
        let base = parse_url("http://h:81/a/b?c", None).unwrap();
        let r = |t: &str| parse_url(t, Some(&base)).unwrap().text();
        assert_eq!(r("/x"), "http://h:81/x");
        assert_eq!(r("x?y"), "http://h:81/a/x?y");
        assert_eq!(r("?z"), "http://h:81/a/b?z");
        assert_eq!(r("//g/p"), "http://g/p");
        assert_eq!(r("https://g:443/"), "https://g/");
    }

    #[test]
    fn only_loopback_hosts_are_loopback() {
        for h in ["localhost", "127.0.0.1", "127.9.9.9", "::1"] {
            assert!(loopback_host(h), "{h}");
        }
        for h in ["example.com", "10.0.0.1", "0.0.0.0", "localhost.example"] {
            assert!(!loopback_host(h), "{h}");
        }
    }

    #[test]
    fn the_request_bytes() {
        let url = parse_url("http://h:8/p?q", None).unwrap();
        assert_eq!(request_bytes("POST", &url, &[("X-A".into(), "1".into())], b"{}"), b"POST /p?q HTTP/1.1\r\nHost: h:8\r\nX-A: 1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        assert_eq!(request_bytes("GET", &parse_url("https://h/", None).unwrap(), &[], b""), b"GET / HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n");
    }

    #[test]
    fn a_status_line_is_http_1_with_three_digits() {
        assert_eq!(status_of(b"HTTP/1.1 200 OK"), Some(200));
        assert_eq!(status_of(b"HTTP/1.0 404"), Some(404));
        for bad in [&b"HTTP/2 200 OK"[..], b"HTTP/1.1 abc OK", b"HTTP/1.1 99 x", b"HTTP/1.1 600", b"HTTP/1.1 2000"] {
            assert_eq!(status_of(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
    }
}
