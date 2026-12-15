//! PostgreSQL for `fortis.data` (Platform 5.2's PostgreSQL subsection; X-1407): a client of the frontend/backend
//! protocol 3.0 on the standard library's sockets, with rustls for TLS and ring for SCRAM-SHA-256, and the
//! connections a `Database` holds. `interpreter/postgres.py` is the same client: the tables of tests/cases/data
//! (`postgres_url.json`, `postgres_errors.json`, `postgres_values.json`, `postgres_wire.json`) hold both to one
//! behaviour, byte for byte where a failure's message is concerned.
//!
//! It speaks `SSLRequest`, the startup message, SCRAM-SHA-256, a cleartext password over TLS and `trust`;
//! `ParameterStatus` and `BackendKeyData`; the extended query protocol with text parameters and text results; the
//! simple query protocol for transaction control; `ErrorResponse` and `NoticeResponse`; `CancelRequest` and
//! `Terminate`. No binary format, no `COPY`, no notification and no pipelining beyond one round trip per statement.
//!
//! No server message text is passed on, since it can quote values and name users: a failure's kind and message come
//! from its SQLSTATE alone (`classify`). No part of the URL reaches a failure, a log, a trace or a display; a host
//! the `Network` does not reach is named in `network.not_allowed`, as the HTTP client names it.
#![forbid(unsafe_code)]

use super::{bad, busy, unavailable, DataError, ErrorKind, Result};
use crate::connect::{self as connecting, Failed};
use crate::egress;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The TCP connection, the TLS handshake and authentication, together (Platform 5.2; P-D10).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The wait for a free connection when `poolSize` are in use (P-D10).
pub const POOL_WAIT: Duration = Duration::from_secs(5);
/// The wait for the server's answer to a cancel request at a request's deadline, after which the connection closes.
pub const CANCEL_WAIT: Duration = Duration::from_secs(1);
/// The largest message the client reads; a larger length is a malformed message.
pub const MAX_MESSAGE: usize = 1 << 30;
/// The longest frontend message PostgreSQL reads, its length word included (its PQ_LARGE_MESSAGE_LIMIT), and the most
/// parameters a statement binds, which the protocol counts in 16 bits: past either a statement is refused before
/// anything is sent, never cut short (deep review P1-5).
pub const MAX_SENT: usize = (1 << 30) - 2;
pub const MAX_PARAMETERS: usize = 65_535;
/// The oldest server accepted (P-D13).
pub const OLDEST_SERVER: u32 = 14;
/// The iteration counts a SCRAM server first may name: RFC 7677's least, and a most whose derivation stays well inside
/// CONNECT_TIMEOUT, so a server cannot hold a core for minutes (deep review P0-2).
pub const ITERATIONS: std::ops::RangeInclusive<u32> = 4096..=600_000;
/// An idle connection is closed after this long, and checked with a `Sync` round trip before it is handed out after
/// IDLE_CHECK (design 1.4.6).
pub const IDLE_CLOSE: Duration = Duration::from_secs(60);
pub const IDLE_CHECK: Duration = Duration::from_secs(10);

const PROTOCOL: i32 = 196_608;
const SSL_REQUEST: i32 = 80_877_103;
const CANCEL_REQUEST: i32 = 80_877_102;

// The fixed messages, which the interpreter's client spells alike.
pub const UNAVAILABLE: &str = "database unavailable";
pub const BUSY: &str = "database is busy";
pub const DEADLINE: &str = "request deadline passed";
pub const NO_TLS: &str = "the server does not offer TLS";
pub const OLD_SERVER: &str = "PostgreSQL 14 or later is needed";
pub const ABORTED: &str = "transaction aborted by PostgreSQL";
pub const NO_CONNECTION: &str = "no free connection";
pub const LONG_NAME: &str = "name longer than PostgreSQL's 63 bytes";
pub const BAD_MESSAGE: &str = "invalid PostgreSQL message";
pub const BAD_CERTIFICATES: &str = "the certificates are not valid PEM certificates";
pub const UNTRUSTED: &str = "the server's certificate is not trusted";
pub const TLS_FAILED: &str = "the TLS handshake failed";
pub const NO_PASSWORD: &str = "the URL has no password";
pub const CLEARTEXT_WITHOUT_TLS: &str = "a cleartext password needs TLS";
pub const MD5: &str = "MD5 authentication is not supported";
pub const CHANNEL_BINDING: &str = "SCRAM with channel binding is not supported";
pub const GSSAPI: &str = "GSSAPI authentication is not supported";
pub const SSPI: &str = "SSPI authentication is not supported";
pub const KERBEROS: &str = "Kerberos authentication is not supported";
pub const OTHER_AUTHENTICATION: &str = "the server's authentication method is not supported";
pub const SCRAM_FAILED: &str = "the server failed SCRAM authentication";
pub const NUL_TEXT: &str = "invalid String value for PostgreSQL";
pub const TOO_LARGE: &str = "statement too large for PostgreSQL";
pub const TOO_MANY_PARAMETERS: &str = "a PostgreSQL statement binds at most 65535 parameters";

// ---- the URL (Platform 5.2; P-D3) ----------------------------------------------------------------------------------

pub const URL_SCHEME: &str = "the URL is not a PostgreSQL URL";
pub const URL_USER: &str = "the URL has no user";
pub const URL_HOST: &str = "the URL's host is not valid";
pub const URL_HOSTS: &str = "the URL names several hosts";
pub const URL_PORT: &str = "the URL's port is not valid";
pub const URL_INVALID: &str = "the URL is not valid";
pub const URL_SSLMODE: &str = "sslmode must be verify-full or disable";
pub const URL_PARAMETER: &str = "the URL has a parameter that is not supported";

/// What a URL names: who connects, to which server and database, and whether over TLS.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub user: String,
    pub password: Option<String>,
    /// as written, without an IPv6 address's brackets: what the connection is made to and the certificate names
    pub host: String,
    pub port: u16,
    pub database: String,
    pub tls: bool,
}

impl std::fmt::Debug for Target {
    /// Never the password, nor anything else of the URL (Platform 10.1).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Target(..)")
    }
}

fn percent_decode(text: &str) -> Result<String> {
    let invalid = || unavailable(URL_INVALID);
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3).ok_or_else(invalid)?;
            let digit = |c: u8| (c as char).to_digit(16).ok_or_else(invalid);
            out.push((digit(hex[0])? * 16 + digit(hex[1])?) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).map_err(|_| invalid())?;
    if text.contains('\0') { return Err(invalid()) }
    Ok(text)
}

/// `postgres://` or `postgresql://`, then `user[:password]@`, a host (a name, an IPv4 address or a bracketed IPv6
/// address), an optional `:port` (5432), an optional `/database` (the user's name), and an optional query of
/// `sslmode=verify-full` (the default) or `sslmode=disable`. User, password and database are percent-decoded; the
/// userinfo ends at the first `@` before any `/`, as libpq reads it. Every refusal is a fixed message that names a
/// parameter's key at most, never a value.
pub fn parse_url(text: &str) -> Result<Target> {
    let rest = text.strip_prefix("postgresql://").or_else(|| text.strip_prefix("postgres://")).ok_or_else(|| unavailable(URL_SCHEME))?;
    let at = rest.find(['@', '/']).filter(|&i| rest.as_bytes()[i] == b'@').ok_or_else(|| unavailable(URL_USER))?;
    let (userinfo, rest) = (&rest[..at], &rest[at + 1..]);
    let (user, password) = match userinfo.split_once(':') {
        Some((u, p)) => (percent_decode(u)?, Some(percent_decode(p)?)),
        None => (percent_decode(userinfo)?, None),
    };
    if user.is_empty() { return Err(unavailable(URL_USER)) }
    if rest.contains('#') { return Err(unavailable(URL_INVALID)) }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (hostport, rest) = rest.split_at(end);
    if hostport.contains(',') { return Err(unavailable(URL_HOSTS)) }
    let (host, port) = if let Some(inner) = hostport.strip_prefix('[') {
        let close = inner.find(']').ok_or_else(|| unavailable(URL_HOST))?;
        let after = &inner[close + 1..];
        let port = match after.strip_prefix(':') { Some(p) => Some(p), None if after.is_empty() => None, None => return Err(unavailable(URL_HOST)) };
        if !inner[..close].contains(':') { return Err(unavailable(URL_HOST)) }
        (&inner[..close], port)
    } else {
        match hostport.split_once(':') { Some((h, p)) => (h, Some(p)), None => (hostport, None) }
    };
    if host.is_empty() || egress::Host::read(host).is_none() || host.contains('%') { return Err(unavailable(URL_HOST)) }
    let port = match port {
        None => 5432,
        Some(p) => match p.parse::<u16>() { Ok(n) if n > 0 && p.bytes().all(|c| c.is_ascii_digit()) => n, _ => return Err(unavailable(URL_PORT)) },
    };
    let (path, query) = match rest.split_once('?') { Some((p, q)) => (p, Some(q)), None => (rest, None) };
    let database = match path.strip_prefix('/') { Some(d) => percent_decode(d)?, None if path.is_empty() => String::new(), None => return Err(unavailable(URL_INVALID)) };
    let database = if database.is_empty() { user.clone() } else { database };
    let mut tls = true;
    for pair in query.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(key)?;
        if key != "sslmode" {
            let named = !key.is_empty() && key.len() <= 63 && key.bytes().all(|c| c.is_ascii_lowercase() || c == b'_');
            return Err(unavailable(if named { format!("the URL's parameter {key} is not supported") } else { URL_PARAMETER.into() }));
        }
        tls = match percent_decode(value)?.as_str() {
            "verify-full" => true,
            "disable" => false,
            _ => return Err(unavailable(URL_SSLMODE)),
        };
    }
    Ok(Target { user, password, host: host.to_string(), port, database, tls })
}

// ---- failures (Platform 5.2; P-D9) ---------------------------------------------------------------------------------

/// The kit's failure for a SQLSTATE: its kind and fixed message (tests/cases/data/postgres_errors.json).
pub fn classify(sqlstate: &str) -> (ErrorKind, &'static str) {
    match sqlstate {
        "23505" | "23P01" => (ErrorKind::Conflict, "UNIQUE constraint failed"),
        "23503" => (ErrorKind::Conflict, "FOREIGN KEY constraint failed"),
        "23502" => (ErrorKind::BadRow, "NOT NULL constraint failed"),
        "23514" => (ErrorKind::BadRow, "CHECK constraint failed"),
        "40001" | "40P01" | "55P03" | "57014" | "53300" => (ErrorKind::Busy, BUSY),
        s if s.len() == 5 && s.starts_with("22") => (ErrorKind::BadRow, "value does not fit its column"),
        _ => (ErrorKind::Unavailable, UNAVAILABLE),
    }
}

/// An `ErrorResponse`'s failure. At or after the request's deadline every failure is `Busy`, as on SQLite.
fn server_error(sqlstate: &str) -> DataError {
    if deadline_passed() { return busy(DEADLINE) }
    let (kind, message) = classify(sqlstate);
    DataError { kind, detail: message.into(), column: String::new() }
}

fn deadline_passed() -> bool {
    crate::request_limits::remaining().is_some_and(|d| d.is_zero())
}

// ---- values (Platform 5.2's PostgreSQL column; P-D7) ---------------------------------------------------------------

/// The type a hint binds as: `int8`, `float8`, `bool`, `text`, or none (the server infers it).
pub fn hint_oid(hint: &str) -> u32 {
    match hint.trim_end_matches('?') { "Int" => 20, "Float" => 701, "Bool" => 16, "String" => 25, _ => 0 }
}

/// A canonical JSON value text as a parameter's text, or None for null: the SQLite binding's rules decide what is
/// accepted, so both engines refuse alike; then a Bool binds as `true` or `false`, negative zero as zero, an infinity
/// as PostgreSQL spells it, and a String holding U+0000, which PostgreSQL text cannot hold, is refused before it is
/// sent.
pub fn param_text(text: &str, hint: &str) -> Result<Option<String>> {
    use rusqlite::types::Value;
    let kind = hint.trim_end_matches('?');
    let bound = match super::bind(text, hint, "") {
        Err(e) if e.detail == "NaN is not a SQLite value" => return Err(bad("", "NaN is not a PostgreSQL value")),
        Err(e) if e.detail == "integer outside SQLite Int64 range" => return Err(bad("", "integer outside PostgreSQL Int64 range")),
        other => other?,
    };
    Ok(match bound {
        Value::Null => None,
        Value::Integer(n) if kind == "Bool" || (kind.is_empty() && matches!(text.trim(), "true" | "false")) => Some(if n == 0 { "false" } else { "true" }.into()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Real(f) if f == 0.0 => Some("0".into()),
        Value::Real(f) if f.is_infinite() => Some(if f > 0.0 { "Infinity" } else { "-Infinity" }.into()),
        Value::Real(f) => Some(format!("{f:e}")),
        Value::Text(s) if s.contains('\0') => return Err(bad("", NUL_TEXT)),
        Value::Text(s) => Some(s),
        Value::Blob(_) => return Err(bad("", "invalid scalar value")),
    })
}

/// A result cell, by its column's type and the hint, as canonical JSON value text, by SQLite's rules: an integer
/// column for `Int` (and `Float`, and `Bool` when 0 or 1), a floating column for `Float`, a boolean for `Bool`, a text
/// column for `String`; without a hint, what the column's type is. Anything else is `invalid PostgreSQL storage
/// value for TYPE`.
pub fn cell_text(value: Option<&[u8]>, oid: u32, hint: &str, name: &str) -> Result<String> {
    let kind = hint.trim_end_matches('?');
    let err = || bad(name, format!("invalid PostgreSQL storage value for {hint}"));
    let Some(raw) = value else {
        return if hint.is_empty() || hint.ends_with('?') { Ok("null".into()) } else { Err(err()) };
    };
    let text = std::str::from_utf8(raw).map_err(|_| err())?;
    let integer = matches!(oid, 20 | 21 | 23);
    let floating = matches!(oid, 700 | 701 | 1700);
    let textual = matches!(oid, 25 | 1043 | 1042 | 19 | 705 | 0);
    let int = || text.parse::<i64>().map_err(|_| err());
    match kind {
        "Int" if integer => Ok(int()?.to_string()),
        "Bool" if oid == 16 && (text == "t" || text == "f") => Ok(if text == "t" { "true" } else { "false" }.into()),
        "Bool" if integer => match int()? { 0 => Ok("false".into()), 1 => Ok("true".into()), _ => Err(err()) },
        "Float" if integer => Ok(super::float_text(int()? as f64)),
        "Float" if floating => float(text).map(super::float_text).ok_or_else(err),
        "String" if textual => Ok(super::quote(text)),
        "" if integer => Ok(int()?.to_string()),
        "" if oid == 16 => Ok(if text == "t" { "true" } else { "false" }.into()),
        "" if floating => float(text).map(super::float_text).ok_or_else(err),
        "" => Ok(super::quote(text)),
        _ => Err(err()),
    }
}

/// A floating column's text: a number, `Infinity` or `-Infinity`; NaN is no value.
fn float(text: &str) -> Option<f64> {
    match text {
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        t if t.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E')) => t.parse::<f64>().ok().filter(|f| !f.is_nan()),
        _ => None,
    }
}

// ---- TLS -----------------------------------------------------------------------------------------------------------

/// The authorities a connection trusts: the system's (the HTTPS client's loader), or the PEM text `certificates:`
/// gives instead.
pub fn tls_config(certificates: Option<&str>) -> Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    match certificates {
        Some(pem) => {
            let certs = crate::client::pem_authorities(pem).map_err(|_| unavailable(BAD_CERTIFICATES))?;
            for c in certs {
                roots.add(c).map_err(|_| unavailable(BAD_CERTIFICATES))?;
            }
        }
        None => { roots.add_parsable_certificates(crate::client::system_authorities().iter().cloned()); }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| unavailable(TLS_FAILED))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn socket(&self) -> &TcpStream {
        match self { Stream::Plain(s) => s, Stream::Tls(t) => &t.sock }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self { Stream::Plain(s) => s.read(buf), Stream::Tls(t) => t.read(buf) }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self { Stream::Plain(s) => s.write(buf), Stream::Tls(t) => t.write(buf) }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self { Stream::Plain(s) => s.flush(), Stream::Tls(t) => t.flush() }
    }
}

fn timed_out(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

// ---- messages ------------------------------------------------------------------------------------------------------

/// A frontend message: its type byte (none for the startup family) and its body, which its callers keep within
/// MAX_SENT: a statement's and its parameters' through `carrying`, the rest are a few bytes.
pub fn message(kind: Option<u8>, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.extend(kind);
    out.extend_from_slice(&((body.len() + 4) as i32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn cstring(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

/// The startup message: protocol 3.0, the user and database, and the session's fixed settings (Platform 5.2).
pub fn startup(target: &Target) -> Vec<u8> {
    let mut body = PROTOCOL.to_be_bytes().to_vec();
    for (k, v) in [("user", target.user.as_str()), ("database", target.database.as_str()), ("client_encoding", "UTF8"),
                   ("application_name", "fortis"), ("DateStyle", "ISO"), ("TimeZone", "UTC"), ("extra_float_digits", "3")] {
        cstring(&mut body, k);
        cstring(&mut body, v);
    }
    body.push(0);
    message(None, &body)
}

/// A frontend message that carries a statement or its parameters, or `TOO_LARGE` when it is longer than `most`.
fn carrying(kind: u8, body: &[u8], most: usize) -> Result<Vec<u8>> {
    if body.len() + 4 > most { return Err(unavailable(TOO_LARGE)) }
    Ok(message(Some(kind), body))
}

/// `Parse`, `Bind`, `Describe` (portal), `Execute` of one statement with text parameters, without `Sync`; refused
/// with `TOO_MANY_PARAMETERS` past MAX_PARAMETERS, and with `TOO_LARGE` when a message is longer than MAX_SENT.
pub fn extended(sql: &str, oids: &[u32], params: &[Option<String>]) -> Result<Vec<u8>> {
    extended_within(sql, oids, params, MAX_SENT)
}

fn extended_within(sql: &str, oids: &[u32], params: &[Option<String>], most: usize) -> Result<Vec<u8>> {
    let count = |n: usize| u16::try_from(n).map(u16::to_be_bytes).map_err(|_| unavailable(TOO_MANY_PARAMETERS));
    let (oid_count, param_count) = (count(oids.len())?, count(params.len())?);
    let mut out = Vec::new();
    let mut parse = vec![0u8];
    cstring(&mut parse, sql);
    parse.extend_from_slice(&oid_count);
    for oid in oids { parse.extend_from_slice(&oid.to_be_bytes()); }
    out.extend(carrying(b'P', &parse, most)?);
    let mut bind = vec![0u8, 0u8, 0, 0];
    bind.extend_from_slice(&param_count);
    for p in params {
        match p {
            None => bind.extend_from_slice(&(-1i32).to_be_bytes()),
            Some(t) => {
                let length = i32::try_from(t.len()).ok().filter(|_| t.len() <= most).ok_or_else(|| unavailable(TOO_LARGE))?;
                bind.extend_from_slice(&length.to_be_bytes());
                bind.extend_from_slice(t.as_bytes());
            }
        }
    }
    bind.extend_from_slice(&0i16.to_be_bytes());
    out.extend(carrying(b'B', &bind, most)?);
    out.extend(message(Some(b'D'), b"P\0"));
    out.extend(message(Some(b'E'), &[0, 0, 0, 0, 0]));
    Ok(out)
}

pub fn sync() -> Vec<u8> {
    message(Some(b'S'), &[])
}

pub fn simple(sql: &str) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    cstring(&mut body, sql);
    carrying(b'Q', &body, MAX_SENT)
}

/// A backend message's fields read from its body, with every read checked.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bad() -> DataError { unavailable(BAD_MESSAGE) }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n { return Err(Self::bad()) }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn i16(&mut self) -> Result<i16> { Ok(i16::from_be_bytes(self.take(2)?.try_into().map_err(|_| Self::bad())?)) }
    fn i32(&mut self) -> Result<i32> { Ok(i32::from_be_bytes(self.take(4)?.try_into().map_err(|_| Self::bad())?)) }
    fn cstr(&mut self) -> Result<&'a str> {
        let end = self.0.iter().position(|&b| b == 0).ok_or_else(Self::bad)?;
        let s = std::str::from_utf8(&self.0[..end]).map_err(|_| Self::bad())?;
        self.0 = &self.0[end + 1..];
        Ok(s)
    }
    fn done(&self) -> Result<()> { if self.0.is_empty() { Ok(()) } else { Err(Self::bad()) } }
}

/// An `ErrorResponse`'s SQLSTATE, the only field the client reads.
fn sqlstate(body: &[u8]) -> Result<String> {
    let mut f = Fields(body);
    let mut code = None;
    loop {
        let kind = f.take(1)?[0];
        if kind == 0 { break }
        let value = f.cstr()?;
        if kind == b'C' { code = Some(value.to_string()) }
    }
    f.done()?;
    code.ok_or_else(|| unavailable(BAD_MESSAGE))
}

// ---- base64 and SCRAM-SHA-256 (RFC 5802, RFC 7677) -----------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    if b.len() % 4 != 0 { return None }
    let mut out = Vec::new();
    for chunk in b.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 { return None }
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { B64.iter().position(|&x| x == c)? as u32 };
            n |= v << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    if base64(&out) != text { return None }
    Some(out)
}

/// One SCRAM-SHA-256 exchange from the client's side, without channel binding (`n,,`). PostgreSQL takes the user
/// from the startup message, so the client sends an empty name, as libpq does; the RFC's vector names its user.
/// The password is used as its UTF-8 bytes (no SASLprep: a password whose NFKC form differs from itself does not
/// authenticate; the interpreter's client does the same).
pub struct Scram {
    password: Vec<u8>,
    nonce: String,
    first_bare: String,
    server_signature: Option<Vec<u8>>,
}

impl Scram {
    pub fn new(user: &str, password: &str, nonce: &str) -> Scram {
        Scram { password: password.as_bytes().to_vec(), nonce: nonce.into(), first_bare: format!("n={user},r={nonce}"), server_signature: None }
    }

    /// A nonce of 18 random bytes, as base64 (24 printable characters with no comma).
    pub fn nonce() -> Result<String> {
        use ring::rand::SecureRandom;
        let mut raw = [0u8; 18];
        ring::rand::SystemRandom::new().fill(&mut raw).map_err(|_| unavailable(UNAVAILABLE))?;
        Ok(base64(&raw))
    }

    pub fn client_first(&self) -> String {
        format!("n,,{}", self.first_bare)
    }

    /// The client's final message for the server's first, or a failure for a server first that does not continue
    /// this client's nonce, or names no salt, or no iteration count in ITERATIONS.
    pub fn client_final(&mut self, server_first: &str) -> Result<String> {
        use ring::{digest, hmac, pbkdf2};
        let failed = || unavailable(SCRAM_FAILED);
        let mut parts = server_first.split(',');
        let nonce = parts.next().and_then(|p| p.strip_prefix("r=")).ok_or_else(failed)?;
        let salt = parts.next().and_then(|p| p.strip_prefix("s=")).and_then(unbase64).ok_or_else(failed)?;
        let iterations: u32 = parts.next().and_then(|p| p.strip_prefix("i=")).and_then(|i| i.parse().ok()).filter(|i| ITERATIONS.contains(i)).ok_or_else(failed)?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() || nonce.contains(',') || salt.is_empty() { return Err(failed()) }
        let mut salted = [0u8; 32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(iterations).ok_or_else(failed)?, &salt, &self.password, &mut salted);
        let key = hmac::Key::new(hmac::HMAC_SHA256, &salted);
        let client_key = hmac::sign(&key, b"Client Key");
        let stored_key = digest::digest(&digest::SHA256, client_key.as_ref());
        let without_proof = format!("c=biws,r={nonce}");
        let auth = format!("{},{server_first},{without_proof}", self.first_bare);
        let signature = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, stored_key.as_ref()), auth.as_bytes());
        let proof: Vec<u8> = client_key.as_ref().iter().zip(signature.as_ref()).map(|(a, b)| a ^ b).collect();
        let server_key = hmac::sign(&key, b"Server Key");
        self.server_signature = Some(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, server_key.as_ref()), auth.as_bytes()).as_ref().to_vec());
        Ok(format!("{without_proof},p={}", base64(&proof)))
    }

    /// Whether the server's final message proves it holds the password's verifier.
    pub fn verify(&self, server_final: &str) -> bool {
        let given = server_final.strip_prefix("v=").and_then(unbase64);
        match (given, &self.server_signature) {
            (Some(given), Some(expected)) => given.len() == expected.len() && given.iter().zip(expected).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0,
            _ => false,
        }
    }
}

// ---- a connection ----------------------------------------------------------------------------------------------------

/// What a statement gave back: its rows' column labels and type OIDs, its rows, and the count its command tag gives.
#[derive(Debug, Default)]
pub struct Answer {
    pub columns: Option<Vec<(String, u32)>>,
    pub rows: Vec<Vec<Option<Vec<u8>>>>,
    pub affected: u64,
    pub tag: String,
    /// every command tag, in order: a statement under a savepoint has three
    pub tags: Vec<String>,
}

/// One connection to the server: its stream, what a cancel request needs, and the transaction status its last
/// `ReadyForQuery` gave (`I` idle, `T` in a transaction, `E` in a failed one). A connection whose stream failed is
/// broken and is never used again.
pub struct Conn {
    stream: Stream,
    buffer: Vec<u8>,
    at: usize,
    address: SocketAddr,
    tls: Option<(Arc<rustls::ClientConfig>, String)>,
    key: (i32, i32),
    pub status: u8,
    pub broken: bool,
    /// a connection whose statement was cancelled is closed rather than handed out again
    pub cancelled: bool,
    idle_since: Instant,
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Conn(..)")
    }
}

/// When a wait ends: an instant, and whether it is the request's deadline (a `Busy` failure) or the client's own
/// limit (the failure the caller names).
#[derive(Clone, Copy)]
pub struct Until {
    at: Option<Instant>,
    request: bool,
}

impl Until {
    /// The request's deadline, or none.
    pub fn request() -> Until {
        Until { at: crate::request_limits::deadline(), request: true }
    }
    /// `limit` from now, or the request's deadline if that comes first.
    pub fn within(limit: Duration) -> Until {
        let own = Instant::now() + limit;
        match crate::request_limits::deadline() {
            Some(d) if d <= own => Until { at: Some(d), request: true },
            _ => Until { at: Some(own), request: false },
        }
    }
    fn left(&self) -> Option<Duration> {
        self.at.map(|at| at.saturating_duration_since(Instant::now()))
    }
    fn passed(&self) -> bool {
        self.left().is_some_and(|d| d.is_zero())
    }
    fn failure(&self, own: &str) -> DataError {
        if self.request { busy(DEADLINE) } else { unavailable(own) }
    }
}

/// How a read or write ended early.
enum Stop {
    Late,
    Lost,
}

fn set_timeouts(socket: &TcpStream, until: &Until) -> std::result::Result<(), Stop> {
    let left = until.left();
    if left.is_some_and(|d| d.is_zero()) { return Err(Stop::Late) }
    let _ = socket.set_read_timeout(left);
    let _ = socket.set_write_timeout(left);
    Ok(())
}

impl Conn {
    fn send(&mut self, bytes: &[u8], until: &Until) -> std::result::Result<(), Stop> {
        set_timeouts(self.stream.socket(), until)?;
        let r = self.stream.write_all(bytes).and_then(|()| self.stream.flush());
        r.map_err(|e| { self.broken = true; if timed_out(&e) { Stop::Late } else { Stop::Lost } })
    }

    fn fill(&mut self, until: &Until) -> std::result::Result<(), Stop> {
        // what was read is dropped before reading more, so a long result keeps one partial message, not all of it
        if self.at > 0 {
            self.buffer.drain(..self.at);
            self.at = 0;
        }
        set_timeouts(self.stream.socket(), until)?;
        let mut chunk = [0u8; 16 * 1024];
        match self.stream.read(&mut chunk) {
            Ok(0) => { self.broken = true; Err(Stop::Lost) }
            Ok(n) => { self.buffer.extend_from_slice(&chunk[..n]); Ok(()) }
            Err(e) if timed_out(&e) => Err(Stop::Late),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(()),
            Err(_) => { self.broken = true; Err(Stop::Lost) }
        }
    }

    /// The next backend message: its type and body. A length below four or above MAX_MESSAGE breaks the connection.
    fn receive(&mut self, until: &Until) -> std::result::Result<(u8, Vec<u8>), ReadError> {
        loop {
            let have = &self.buffer[self.at..];
            if have.len() >= 5 {
                let len = i32::from_be_bytes([have[1], have[2], have[3], have[4]]);
                if len < 4 || len as usize > MAX_MESSAGE {
                    self.broken = true;
                    return Err(ReadError::Malformed);
                }
                let total = len as usize + 1;
                if have.len() >= total {
                    let kind = have[0];
                    let body = have[5..total].to_vec();
                    self.at += total;
                    return Ok((kind, body));
                }
            }
            self.fill(until).map_err(ReadError::Stop)?;
        }
    }

    /// Reads messages until `ReadyForQuery`, collecting the statement's answer and the first `ErrorResponse`'s
    /// SQLSTATE. Notices, parameter statuses and notifications are read and discarded.
    fn answer(&mut self, until: &Until) -> std::result::Result<(Answer, Option<String>), ReadError> {
        let mut answer = Answer::default();
        let mut error = None;
        loop {
            let (kind, body) = self.receive(until)?;
            let mut f = Fields(&body);
            let checked: Result<()> = (|| {
                match kind {
                    b'1' | b'2' | b'3' | b'n' | b'I' => f.done(),
                    b'N' | b'S' | b'A' => Ok(()),
                    b'T' => {
                        let n = f.i16()?;
                        if n < 0 { return Err(Fields::bad()) }
                        let mut columns = Vec::with_capacity(n as usize);
                        for _ in 0..n {
                            let name = f.cstr()?.to_string();
                            f.take(6)?;
                            let oid = f.i32()? as u32;
                            f.take(6)?;
                            if f.i16()? != 0 { return Err(Fields::bad()) }
                            columns.push((name, oid));
                        }
                        f.done()?;
                        answer.columns = Some(columns);
                        Ok(())
                    }
                    b'D' => {
                        let n = f.i16()?;
                        if answer.columns.as_ref().is_none_or(|c| c.len() as i16 != n) { return Err(Fields::bad()) }
                        let mut row = Vec::with_capacity(n as usize);
                        for _ in 0..n {
                            let len = f.i32()?;
                            row.push(if len == -1 { None } else if len < 0 { return Err(Fields::bad()) } else { Some(f.take(len as usize)?.to_vec()) });
                        }
                        f.done()?;
                        answer.rows.push(row);
                        Ok(())
                    }
                    b'C' => {
                        let tag = f.cstr()?;
                        f.done()?;
                        answer.affected = tag.rsplit(' ').next().and_then(|n| n.parse().ok()).filter(|_| tag.contains(' ')).unwrap_or(0);
                        answer.tag = tag.to_string();
                        answer.tags.push(tag.to_string());
                        Ok(())
                    }
                    b'E' => {
                        let code = sqlstate(&body)?;
                        error.get_or_insert(code);
                        Ok(())
                    }
                    b'Z' => {
                        let status = f.take(1)?[0];
                        f.done()?;
                        if !matches!(status, b'I' | b'T' | b'E') { return Err(Fields::bad()) }
                        self.status = status;
                        Ok(())
                    }
                    _ => Err(Fields::bad()),
                }
            })();
            if checked.is_err() {
                self.broken = true;
                return Err(ReadError::Malformed);
            }
            if kind == b'Z' { return Ok((answer, error)) }
        }
    }

    /// Sends `bytes` (ending in `Sync` or a simple query) and reads the answer. At the request's deadline the client
    /// cancels the statement and waits up to CANCEL_WAIT for the server, then closes the connection if it has not
    /// answered.
    pub fn exchange(&mut self, bytes: &[u8]) -> Result<(Answer, Option<String>)> {
        self.exchange_until(bytes, Until::request())
    }

    /// `exchange` within `until`. At the client's own limit (a cleanup's) the connection closes, without a cancel.
    pub fn exchange_until(&mut self, bytes: &[u8], until: Until) -> Result<(Answer, Option<String>)> {
        if self.broken { return Err(unavailable(UNAVAILABLE)) }
        match self.send(bytes, &until) {
            Ok(()) => {}
            Err(Stop::Late) => { self.broken = true; return Err(until.failure(UNAVAILABLE)) }
            Err(Stop::Lost) => return Err(unavailable(UNAVAILABLE)),
        }
        match self.answer(&until) {
            Ok(a) => Ok(a),
            Err(ReadError::Stop(Stop::Late)) if !until.request => {
                self.broken = true;
                Err(unavailable(UNAVAILABLE))
            }
            Err(ReadError::Stop(Stop::Late)) => {
                self.cancelled = true;
                self.cancel();
                let grace = Until { at: Some(Instant::now() + CANCEL_WAIT), request: false };
                if self.answer(&grace).is_err() { self.broken = true }
                Err(busy(DEADLINE))
            }
            Err(ReadError::Stop(Stop::Lost)) => Err(unavailable(UNAVAILABLE)),
            Err(ReadError::Malformed) => Err(unavailable(BAD_MESSAGE)),
        }
    }

    /// Asks the server, over a connection of its own to the same address, to cancel what this one runs: over TLS when
    /// this connection is, after an `SSLRequest` that the server accepts, as PostgreSQL asks (D-2690). A failure to ask
    /// is ignored: the connection closes if the server does not answer.
    fn cancel(&self) {
        let Ok(mut socket) = TcpStream::connect_timeout(&self.address, CANCEL_WAIT) else { return };
        let until = Until { at: Some(Instant::now() + CANCEL_WAIT), request: false };
        let mut body = CANCEL_REQUEST.to_be_bytes().to_vec();
        body.extend_from_slice(&self.key.0.to_be_bytes());
        body.extend_from_slice(&self.key.1.to_be_bytes());
        let request = message(None, &body);
        let stream = match &self.tls {
            None => Some(Stream::Plain(socket)),
            Some((config, host)) => {
                let mut answer = [0u8; 1];
                let accepted = set_timeouts(&socket, &until).is_ok()
                    && socket.write_all(&message(None, &SSL_REQUEST.to_be_bytes())).is_ok()
                    && socket.read_exact(&mut answer).is_ok()
                    && answer[0] == b'S';
                if accepted { start_tls(socket, config.clone(), host, &until).ok() } else { None }
            }
        };
        if let Some(mut stream) = stream {
            if set_timeouts(stream.socket(), &until).is_ok() {
                let _ = stream.write_all(&request).and_then(|()| stream.flush());
                let mut sink = [0u8; 1];
                let _ = stream.read(&mut sink);
            }
        }
    }

    /// Whether the connection answers a `Sync` with `ReadyForQuery` idle, within five seconds.
    fn alive(&mut self) -> bool {
        let until = Until { at: Some(Instant::now() + super::BUSY_TIMEOUT), request: false };
        matches!(self.exchange_until(&sync(), until), Ok((_, None))) && self.status == b'I'
    }

    /// `Terminate`, written once without waiting, then the socket closes.
    fn terminate(&mut self) {
        if !self.broken {
            let until = Until { at: Some(Instant::now() + Duration::from_millis(500)), request: false };
            let _ = self.send(&message(Some(b'X'), &[]), &until);
            self.broken = true;
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.terminate();
    }
}

enum ReadError {
    Stop(Stop),
    Malformed,
}

fn start_tls(socket: TcpStream, config: Arc<rustls::ClientConfig>, host: &str, until: &Until) -> Result<Stream> {
    use rustls::pki_types::ServerName;
    let name = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ServerName::IpAddress(ip.into()),
        Err(_) => ServerName::try_from(egress::tls_name(host).to_string()).map_err(|_| unavailable(TLS_FAILED))?,
    };
    let conn = rustls::ClientConnection::new(config, name).map_err(|_| unavailable(TLS_FAILED))?;
    let mut stream = rustls::StreamOwned::new(conn, socket);
    while stream.conn.is_handshaking() {
        let left = until.left();
        if left.is_some_and(|d| d.is_zero()) { return Err(until.failure(UNAVAILABLE)) }
        let _ = stream.sock.set_read_timeout(left);
        let _ = stream.sock.set_write_timeout(left);
        if let Err(e) = stream.conn.complete_io(&mut stream.sock) {
            if timed_out(&e) { return Err(until.failure(UNAVAILABLE)) }
            let untrusted = e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()).is_some_and(|r| matches!(r, rustls::Error::InvalidCertificate(_)));
            return Err(unavailable(if untrusted { UNTRUSTED } else { TLS_FAILED }));
        }
    }
    Ok(Stream::Tls(Box::new(stream)))
}

/// Where a `Database` connects, as `Postgres.open` fixed it, and the `Network`'s rules it connects within.
pub struct Config {
    pub target: Target,
    pub tls: Option<Arc<rustls::ClientConfig>>,
    pub size: usize,
    pub hosts: Option<egress::Hosts>,
    pub loopback: bool,
    /// the connect function's seam in tests: None asks the system's resolver
    pub resolver: Option<connecting::Resolver>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Config({})", self.size)
    }
}

impl Config {
    /// The URL read, the host checked against the `Network` (its `allowHosts` list, and loopback alone for a test's),
    /// before anything is looked up, connected to or sent.
    pub fn new(url: &str, size: usize, certificates: Option<&str>, hosts: Option<&egress::Hosts>, loopback: bool) -> Result<Config> {
        let target = parse_url(url)?;
        if !egress::permits(hosts, &target.host) {
            return Err(DataError { kind: ErrorKind::NotAllowed, detail: egress::shown(&target.host).into(), column: String::new() });
        }
        if loopback && !crate::client::loopback_host(&target.host) {
            return Err(DataError { kind: ErrorKind::Unreachable, detail: egress::shown(&target.host).into(), column: String::new() });
        }
        if !(1..=64).contains(&size) { return Err(unavailable("poolSize must be between 1 and 64")) }
        let tls = if target.tls { Some(tls_config(certificates)?) } else {
            if let Some(pem) = certificates { crate::client::pem_authorities(pem).map_err(|_| unavailable(BAD_CERTIFICATES))?; }
            None
        };
        Ok(Config { target, tls, size, hosts: hosts.cloned(), loopback, resolver: None })
    }

    /// The addresses of the server's host that the `Network`'s rules let a connection reach, looked up once by the
    /// connect function the HTTP client uses (connect.rs; Platform 2.2, X-1420): a narrowed `Network` never reaches a
    /// listed name's link-local, metadata or unusable addresses, and the name keeps the scopes of its first answer.
    pub fn addresses(&self, until: &Until) -> Result<Vec<SocketAddr>> {
        let t = &self.target;
        let deadline = until.at.unwrap_or_else(|| Instant::now() + CONNECT_TIMEOUT);
        let found = connecting::lookup_with(&t.host, t.port, deadline, self.resolver.clone(), &connecting::SLOTS).map_err(|f| match f {
            Failed::Late => until.failure(UNAVAILABLE),
            _ => unavailable(UNAVAILABLE),
        })?;
        let named = |kind| DataError { kind, detail: egress::shown(&t.host).into(), column: String::new() };
        connecting::permitted(found, &t.host, self.hosts.as_ref(), self.loopback, egress::record()).map_err(|f| match f {
            Failed::NotAllowed => named(ErrorKind::NotAllowed),
            _ => named(ErrorKind::Unreachable),
        })
    }

    /// A new connection, ready for statements, within CONNECT_TIMEOUT (or the request's deadline): to the addresses
    /// checked (`addresses`), raced as the HTTP client races them.
    pub fn connect(&self) -> Result<Conn> {
        let until = Until::within(CONNECT_TIMEOUT);
        let t = &self.target;
        let allowed = self.addresses(&until)?;
        let mut threads = connecting::Threads::new(until.at.unwrap_or_else(|| Instant::now() + CONNECT_TIMEOUT));
        let deadline_ns = threads.deadline_ns();
        let socket = connecting::race(&allowed, deadline_ns, &mut threads).map_err(|_| until.failure(UNAVAILABLE))?;
        let address = socket.peer_addr().map_err(|_| until.failure(UNAVAILABLE))?;
        let _ = socket.set_nodelay(true);
        let stream = match &self.tls {
            None => Stream::Plain(socket),
            Some(config) => {
                let mut socket = socket;
                let lost = |e: std::io::Error| if timed_out(&e) { until.failure(UNAVAILABLE) } else { unavailable(UNAVAILABLE) };
                set_timeouts(&socket, &until).map_err(|_| until.failure(UNAVAILABLE))?;
                socket.write_all(&message(None, &SSL_REQUEST.to_be_bytes())).map_err(lost)?;
                let mut answer = [0u8; 1];
                socket.read_exact(&mut answer).map_err(lost)?;
                match answer[0] {
                    b'S' => start_tls(socket, config.clone(), &t.host, &until)?,
                    b'N' => return Err(unavailable(NO_TLS)),
                    _ => return Err(unavailable(BAD_MESSAGE)),
                }
            }
        };
        let mut conn = Conn {
            stream, buffer: Vec::new(), at: 0, address,
            tls: self.tls.as_ref().map(|c| (c.clone(), t.host.clone())),
            key: (0, 0), status: b'I', broken: false, cancelled: false, idle_since: Instant::now(),
        };
        self.authenticate(&mut conn, &until)?;
        let (_, error) = conn.exchange_until(&simple("SET lock_timeout = '5s'")?, until)?;
        if let Some(code) = error { return Err(server_error(&code)) }
        if conn.status != b'I' { return Err(unavailable(BAD_MESSAGE)) }
        Ok(conn)
    }

    fn authenticate(&self, conn: &mut Conn, until: &Until) -> Result<()> {
        let t = &self.target;
        let tls = self.tls.is_some();
        let lost = |stop: Stop| match stop { Stop::Late => until.failure(UNAVAILABLE), Stop::Lost => unavailable(UNAVAILABLE) };
        let read = |conn: &mut Conn| conn.receive(until).map_err(|e| match e { ReadError::Stop(s) => lost(s), ReadError::Malformed => unavailable(BAD_MESSAGE) });
        conn.send(&startup(t), until).map_err(lost)?;
        let mut phase = Phase::Start;
        let mut scram: Option<Scram> = None;
        let mut version_ok = false;
        loop {
            let (kind, body) = read(conn)?;
            let mut f = Fields(&body);
            match kind {
                b'R' => {
                    let code = f.i32()?;
                    if phase == Phase::Authenticated || (METHODS.contains(&code) && phase != Phase::Start) {
                        return Err(unavailable(BAD_MESSAGE));
                    }
                    match code {
                        0 => {
                            f.done()?;
                            if matches!(phase, Phase::Sasl | Phase::Continued) { return Err(unavailable(SCRAM_FAILED)) }
                            phase = Phase::Authenticated;
                        }
                        3 => {
                            f.done()?;
                            if !tls { return Err(unavailable(CLEARTEXT_WITHOUT_TLS)) }
                            let password = t.password.as_deref().ok_or_else(|| unavailable(NO_PASSWORD))?;
                            let mut out = Vec::new();
                            cstring(&mut out, password);
                            conn.send(&message(Some(b'p'), &out), until).map_err(lost)?;
                            phase = Phase::Cleartext;
                        }
                        5 => return Err(unavailable(MD5)),
                        2 => return Err(unavailable(KERBEROS)),
                        7 | 8 => return Err(unavailable(GSSAPI)),
                        9 => return Err(unavailable(SSPI)),
                        10 => {
                            let mut mechanisms = Vec::new();
                            loop {
                                let m = f.cstr()?;
                                if m.is_empty() { break }
                                mechanisms.push(m.to_string());
                            }
                            f.done()?;
                            if !mechanisms.iter().any(|m| m == "SCRAM-SHA-256") {
                                return Err(unavailable(if mechanisms.iter().any(|m| m == "SCRAM-SHA-256-PLUS") { CHANNEL_BINDING } else { OTHER_AUTHENTICATION }));
                            }
                            let password = t.password.as_deref().ok_or_else(|| unavailable(NO_PASSWORD))?;
                            let s = Scram::new("", password, &Scram::nonce()?);
                            let first = s.client_first();
                            let mut out = Vec::new();
                            cstring(&mut out, "SCRAM-SHA-256");
                            out.extend_from_slice(&(first.len() as i32).to_be_bytes());
                            out.extend_from_slice(first.as_bytes());
                            conn.send(&message(Some(b'p'), &out), until).map_err(lost)?;
                            scram = Some(s);
                            phase = Phase::Sasl;
                        }
                        11 => {
                            let s = scram.as_mut().filter(|_| phase == Phase::Sasl).ok_or_else(|| unavailable(BAD_MESSAGE))?;
                            let server_first = std::str::from_utf8(f.0).map_err(|_| unavailable(SCRAM_FAILED))?;
                            // the derivation is bounded (ITERATIONS), and the connect deadline holds around it
                            if until.passed() { return Err(until.failure(UNAVAILABLE)) }
                            let last = s.client_final(server_first)?;
                            if until.passed() { return Err(until.failure(UNAVAILABLE)) }
                            conn.send(&message(Some(b'p'), last.as_bytes()), until).map_err(lost)?;
                            phase = Phase::Continued;
                        }
                        12 => {
                            let s = scram.as_ref().filter(|_| phase == Phase::Continued).ok_or_else(|| unavailable(BAD_MESSAGE))?;
                            let server_final = std::str::from_utf8(f.0).map_err(|_| unavailable(SCRAM_FAILED))?;
                            if !s.verify(server_final) { return Err(unavailable(SCRAM_FAILED)) }
                            phase = Phase::Proven;
                        }
                        _ => return Err(unavailable(OTHER_AUTHENTICATION)),
                    }
                }
                b'S' | b'K' | b'Z' if phase != Phase::Authenticated => return Err(unavailable(BAD_MESSAGE)),
                b'S' => {
                    let name = f.cstr()?;
                    let value = f.cstr()?;
                    f.done()?;
                    if name == "server_version" {
                        let major: u32 = value.split(|c: char| !c.is_ascii_digit()).next().and_then(|m| m.parse().ok()).unwrap_or(0);
                        if major < OLDEST_SERVER { return Err(unavailable(OLD_SERVER)) }
                        version_ok = true;
                    }
                }
                b'K' => {
                    let pid = f.i32()?;
                    let secret = f.i32()?;
                    f.done()?;
                    conn.key = (pid, secret);
                }
                b'N' => {}
                b'E' => return Err(server_error(&sqlstate(&body)?)),
                b'Z' => {
                    let status = f.take(1)?[0];
                    f.done()?;
                    if status != b'I' { return Err(unavailable(BAD_MESSAGE)) }
                    if !version_ok { return Err(unavailable(OLD_SERVER)) }
                    conn.status = status;
                    return Ok(());
                }
                _ => return Err(unavailable(BAD_MESSAGE)),
            }
        }
    }
}

/// Where authentication stands, so each message is taken only where the protocol puts it (deep review P0-2): `Start`,
/// then `Cleartext` once a cleartext password is sent, or `Sasl`, `Continued` and `Proven` through SCRAM, then
/// `Authenticated` at AuthenticationOk, which a SCRAM exchange reaches only once the server's proof is verified.
/// ParameterStatus, BackendKeyData and ReadyForQuery come only after it, and no authentication request does.
/// interpreter/postgres.py's `authenticate` is the same machine.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Start,
    Cleartext,
    Sasl,
    Continued,
    Proven,
    Authenticated,
}

/// The authentication requests that start a method: only the first request may.
const METHODS: [i32; 7] = [2, 3, 5, 7, 8, 9, 10];

// ---- the connections a Database holds (P-D1, P-D10) ----------------------------------------------------------------

/// A `Database`'s connections: at most `size` at once; `connect` waits POOL_WAIT for one to be free.
#[derive(Debug)]
pub struct Pool {
    pub config: Config,
    slots: Mutex<Slots>,
    freed: Condvar,
}

#[derive(Debug, Default)]
struct Slots {
    /// connections open, idle ones included
    open: usize,
    /// idle connections, the most recently given back last
    idle: Vec<Conn>,
}

impl Pool {
    /// The pool, after one connection that proves the server and the credentials (P-D2), which stays in it.
    pub fn open(config: Config) -> Result<Arc<Pool>> {
        let pool = Arc::new(Pool { config, slots: Mutex::new(Slots::default()), freed: Condvar::new() });
        let first = pool.acquire()?;
        pool.release(Some(first));
        Ok(pool)
    }

    /// A connection: an idle one, a new one below the cap, or the next one given back within POOL_WAIT.
    pub fn acquire(&self) -> Result<Conn> {
        let until = Until::within(POOL_WAIT);
        if until.passed() { return Err(until.failure(NO_CONNECTION)) }
        let mut slots = self.slots.lock().map_err(|_| unavailable(UNAVAILABLE))?;
        loop {
            if let Some(conn) = slots.idle.pop() {
                drop(slots);
                if let Some(conn) = self.checked(conn) { return Ok(conn) }
                self.release(None);
                slots = self.slots.lock().map_err(|_| unavailable(UNAVAILABLE))?;
                continue;
            }
            if slots.open < self.config.size {
                slots.open += 1;
                drop(slots);
                return self.config.connect().inspect_err(|_| self.release(None));
            }
            let Some(left) = until.left().filter(|d| !d.is_zero()) else {
                return Err(if until.request { busy(DEADLINE) } else { busy(NO_CONNECTION) });
            };
            slots = self.freed.wait_timeout(slots, left).map_err(|_| unavailable(UNAVAILABLE))?.0;
        }
    }

    /// An idle connection fit to hand out: idle under IDLE_CLOSE, and checked with a round trip after IDLE_CHECK.
    fn checked(&self, mut conn: Conn) -> Option<Conn> {
        let idle = conn.idle_since.elapsed();
        if idle >= IDLE_CLOSE || (idle >= IDLE_CHECK && !conn.alive()) { return None }
        Some(conn)
    }

    /// Gives a connection back: kept idle when it is healthy and idle (no transaction open, nothing cancelled), else
    /// closed and its place freed. Idle connections past IDLE_CLOSE are closed on the way.
    pub fn release(&self, conn: Option<Conn>) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let mut closing: Vec<Conn> = Vec::new();
        match conn {
            Some(mut c) if !c.broken && !c.cancelled && c.status == b'I' => {
                c.idle_since = Instant::now();
                slots.idle.push(c);
            }
            other => {
                closing.extend(other);
                slots.open = slots.open.saturating_sub(1);
            }
        }
        let before = slots.idle.len();
        let (stale, kept): (Vec<Conn>, Vec<Conn>) = std::mem::take(&mut slots.idle).into_iter().partition(|c| c.idle_since.elapsed() >= IDLE_CLOSE);
        slots.idle = kept;
        slots.open = slots.open.saturating_sub(before - slots.idle.len());
        // one waiter for each connection or place this frees: the one given back, and each stale one closed
        let freed = 1 + stale.len();
        closing.extend(stale);
        drop(slots);
        drop(closing);
        for _ in 0..freed { self.freed.notify_one(); }
    }

    /// Connections open now, for tests.
    pub fn open_count(&self) -> usize {
        self.slots.lock().map(|s| s.open).unwrap_or(0)
    }
}

/// One `Db`'s connection, given back to its pool when the `Db` (and any `Tx` made from it) is gone.
#[derive(Debug)]
pub struct Session {
    pub conn: Option<Conn>,
    pool: Arc<Pool>,
}

impl Session {
    pub fn new(pool: Arc<Pool>) -> Result<Session> {
        let conn = pool.acquire()?;
        Ok(Session { conn: Some(conn), pool })
    }

    pub fn conn(&mut self) -> Result<&mut Conn> {
        self.conn.as_mut().filter(|c| !c.broken).ok_or_else(|| unavailable(UNAVAILABLE))
    }

    /// Whether the connection is in a live transaction (its last status `T`).
    pub fn in_transaction(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| !c.broken && c.status == b'T')
    }

    /// Whether the connection is in a transaction, live or failed, that a rollback would end.
    pub fn open_transaction(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| !c.broken && matches!(c.status, b'T' | b'E'))
    }

    pub fn broken(&self) -> bool {
        self.conn.as_ref().is_none_or(|c| c.broken)
    }

    /// One statement with its parameters, run alone (`Db`), or under a savepoint in the same round trip (`Tx`), so a
    /// failure leaves the transaction as it was before the statement, as SQLite leaves it (P-D8).
    pub fn run(&mut self, sql: &str, oids: &[u32], params: &[Option<String>], savepoint: bool) -> Result<Answer> {
        self.run_coded(sql, oids, params, savepoint).map_err(|(e, _)| e)
    }

    /// `run`, with a server refusal's SQLSTATE beside its failure.
    pub fn run_coded(&mut self, sql: &str, oids: &[u32], params: &[Option<String>], savepoint: bool) -> std::result::Result<Answer, (DataError, Option<String>)> {
        if sql.contains('\0') { return Err((unavailable("statement contains NUL"), None)) }
        let conn = self.conn().map_err(|e| (e, None))?;
        let mut bytes = Vec::new();
        if savepoint { bytes.extend(extended("SAVEPOINT fortis", &[], &[]).map_err(|e| (e, None))?); }
        bytes.extend(extended(sql, oids, params).map_err(|e| (e, None))?);
        if savepoint { bytes.extend(extended("RELEASE SAVEPOINT fortis", &[], &[]).map_err(|e| (e, None))?); }
        bytes.extend(sync());
        let mut code = None;
        let failure = match conn.exchange(&bytes) {
            Ok((mut answer, None)) => {
                // the statement's own tag, not its savepoint's
                if savepoint {
                    let tag = answer.tags.get(1).cloned().unwrap_or_default();
                    answer.affected = tag.rsplit(' ').next().and_then(|n| n.parse().ok()).filter(|_| tag.contains(' ')).unwrap_or(0);
                    answer.tag = tag;
                }
                return Ok(answer);
            }
            Ok((_, Some(sqlstate))) => {
                let failure = server_error(&sqlstate);
                code = Some(sqlstate);
                failure
            }
            Err(e) => e,
        };
        if savepoint && !conn.broken && conn.status == b'E' {
            // cleanup, within its own limit: the request's deadline may be what failed the statement
            let cleanup = Until { at: Some(Instant::now() + super::BUSY_TIMEOUT), request: false };
            match simple("ROLLBACK TO SAVEPOINT fortis; RELEASE SAVEPOINT fortis").and_then(|q| conn.exchange_until(&q, cleanup)) {
                Ok((_, None)) if conn.status == b'T' => {}
                _ => conn.broken = true,
            }
        }
        Err((failure, code))
    }

    /// Transaction control and other fixed statements, by the simple query protocol.
    pub fn simple(&mut self, sql: &str) -> Result<Answer> {
        self.simple_until(sql, Until::request())
    }

    /// A cleanup statement, within `limit` of the client's own rather than the request's deadline.
    pub fn simple_within(&mut self, sql: &str, limit: Duration) -> Result<Answer> {
        self.simple_until(sql, Until { at: Some(Instant::now() + limit), request: false })
    }

    fn simple_until(&mut self, sql: &str, until: Until) -> Result<Answer> {
        let conn = self.conn()?;
        let (answer, error) = conn.exchange_until(&simple(sql)?, until)?;
        match error { Some(code) => Err(server_error(&code)), None => Ok(answer) }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pool.release(self.conn.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7677's exchange, with its user, nonce, salt and iteration count.
    #[test]
    fn scram_matches_the_rfc_7677_vector() {
        let mut s = Scram::new("user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        assert_eq!(s.client_first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let server_first = "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
        assert_eq!(s.client_final(server_first).unwrap(), "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        assert!(s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="));
        assert!(!s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G5="));
        assert!(!s.verify("e=invalid-proof"));
    }

    #[test]
    fn scram_refuses_a_server_first_that_does_not_continue_the_nonce() {
        for first in ["r=other%x,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096", "r=abc,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096",
                      "r=abcX,s=!!,i=4096", "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=0", "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==",
                      "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=99999999999"] {
            let mut s = Scram::new("", "p", "abc");
            assert_eq!(s.client_final(first).unwrap_err().detail, SCRAM_FAILED, "{first}");
            assert!(!s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="));
        }
    }

    /// Deep review P0-2: a server first naming 16 777 216 iterations held a core past the connect timeout.
    #[test]
    fn scram_takes_iteration_counts_from_rfc_7677s_least_to_the_most() {
        let first = "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=";
        for count in ["4096", "+4096", "0004096", "600000"] {
            assert!(Scram::new("", "p", "abc").client_final(&format!("{first}{count}")).unwrap().starts_with("c=biws,r=abcX,p="), "{count}");
        }
        let padded = format!("{}600001", "0".repeat(5000));
        for count in ["4095", "1", "0", "600001", "16777216", "4294967296", padded.as_str(), "-4096", "", "+"] {
            let refused = Scram::new("", "p", "abc").client_final(&format!("{first}{count}")).unwrap_err();
            assert_eq!(refused.detail, SCRAM_FAILED, "{}", &count[..count.len().min(20)]);
        }
    }

    /// Deep review P1-5: the counts were cast `as i16`, so 65 536 parameters were sent as none.
    #[test]
    fn a_statement_binds_at_most_65535_parameters_counted_in_16_bits() {
        let frames = extended("SELECT 1", &[25; 65535], &vec![None; 65535]).unwrap();
        let at = 1 + 4 + 1 + "SELECT 1\0".len();
        assert_eq!(&frames[at..at + 2], &[0xff, 0xff], "Parse counts 65535 type OIDs");
        for (oids, params) in [(65536, 0), (0, 65536), (65536, 65536)] {
            let refused = extended("SELECT 1", &vec![25; oids], &vec![None; params]).unwrap_err();
            assert_eq!((refused.kind, refused.detail.as_str()), (ErrorKind::Unavailable, TOO_MANY_PARAMETERS));
        }
    }

    #[test]
    fn a_message_longer_than_postgresql_reads_is_refused_not_cut_short() {
        assert_eq!(MAX_SENT, (1 << 30) - 2, "PostgreSQL's PQ_LARGE_MESSAGE_LIMIT");
        let long = format!("SELECT '{}'", "x".repeat(64));
        for (sql, params) in [(long.as_str(), vec![]), ("SELECT $1", vec![Some("x".repeat(64))]), ("SELECT $1", vec![Some("x".repeat(200))])] {
            let refused = extended_within(sql, &[], &params, 64).unwrap_err();
            assert_eq!((refused.kind, refused.detail.as_str()), (ErrorKind::Unavailable, TOO_LARGE), "{sql}");
        }
        assert!(extended_within("SELECT $1", &[], &[Some("x".repeat(32))], 64).unwrap().starts_with(b"P"));
    }

    /// A release that frees several places wakes a waiter for each (deep review P1-5): it woke one, and the others
    /// slept to POOL_WAIT. interpreter/postgres.py's tests do the same.
    #[test]
    fn a_release_that_frees_several_places_wakes_a_waiter_for_each() {
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let accepted = Arc::new(Mutex::new(Vec::new()));
        {
            let accepted = accepted.clone();
            let server = server.try_clone().unwrap();
            std::thread::spawn(move || {
                for socket in server.incoming() {
                    match socket { Ok(s) => accepted.lock().unwrap().push(s), Err(_) => return }
                }
            });
        }
        let config = Config::new(&format!("postgres://ann@127.0.0.1:{port}/shop?sslmode=disable"), 3, None, None, false).unwrap();
        let pool = Arc::new(Pool { config, slots: Mutex::new(Slots { open: 3, idle: Vec::new() }), freed: Condvar::new() });
        let waiters: Vec<_> = (0..2).map(|_| {
            let pool = pool.clone();
            std::thread::spawn(move || pool.acquire().map(|_| ()).map_err(|e| e.detail))
        }).collect();
        std::thread::sleep(Duration::from_millis(300));
        // two connections idle past IDLE_CLOSE, which the next release closes: with the one it frees, three places
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let Some(long_ago) = Instant::now().checked_sub(IDLE_CLOSE + Duration::from_secs(1)) else { return };
        for _ in 0..2 {
            let stream = TcpStream::connect(other.local_addr().unwrap()).unwrap();
            let address = stream.peer_addr().unwrap();
            pool.slots.lock().unwrap().idle.push(Conn {
                stream: Stream::Plain(stream), buffer: Vec::new(), at: 0, address, tls: None, key: (0, 0), status: b'I',
                broken: false, cancelled: false, idle_since: long_ago,
            });
        }
        pool.release(None);
        let deadline = Instant::now() + Duration::from_secs(2);
        while accepted.lock().unwrap().len() < 2 && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(accepted.lock().unwrap().len(), 2, "both waiters connect at once, neither sleeps to POOL_WAIT");
        accepted.lock().unwrap().clear(); // the server hangs up: each connect fails, and its waiter returns
        for w in waiters {
            assert_eq!(w.join().unwrap(), Err(UNAVAILABLE.to_string()));
        }
        assert_eq!(pool.open_count(), 0);
    }

    #[test]
    fn base64_round_trips_and_refuses_what_is_not_canonical() {
        for raw in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0xff, 0xfe, 0x00]] {
            assert_eq!(unbase64(&base64(raw)).unwrap(), raw);
        }
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        for bad in ["Zm9", "Zm9v=", "Zh==", "Z===", "Zm9v!A==", "===="] {
            assert_eq!(unbase64(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_nonce_is_24_printable_characters_without_a_comma() {
        let n = Scram::nonce().unwrap();
        assert_eq!(n.len(), 24);
        assert!(n.bytes().all(|c| c.is_ascii_graphic() && c != b','));
        assert_ne!(n, Scram::nonce().unwrap());
    }

    #[test]
    fn the_startup_message_names_the_fixed_settings() {
        let t = parse_url("postgres://ann@db.example/shop").unwrap();
        let m = startup(&t);
        assert_eq!(i32::from_be_bytes(m[..4].try_into().unwrap()) as usize, m.len());
        assert_eq!(&m[4..8], &PROTOCOL.to_be_bytes());
        let text = String::from_utf8(m[8..].to_vec()).unwrap();
        assert_eq!(text, "user\0ann\0database\0shop\0client_encoding\0UTF8\0application_name\0fortis\0DateStyle\0ISO\0TimeZone\0UTC\0extra_float_digits\03\0\0");
    }

    #[test]
    fn a_debug_display_never_shows_the_url() {
        let t = parse_url("postgres://ann:secret@db.example/shop").unwrap();
        assert_eq!(format!("{t:?}"), "Target(..)");
    }
}
