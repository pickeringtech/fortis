//! The mail kit's SMTP session (`fortis.mail`; Platform 4.7; X-1419): one message, one session, on the standard
//! library's sockets and rustls. interpreter/smtp.py is the same algorithm, and its module documentation states the
//! rules; tests/cases/mail/smtp.json runs every one of them in both languages against one scripted server
//! (tests/python/mail_kit/scripted_smtp.py), the commands sent byte for byte and the failure with its payload.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::mail::{refused, Payload, Refused, Security, Settings, Written};

pub const REJECTED: &str = "mail.rejected";
pub const DEFERRED: &str = "mail.deferred";
pub const LOGIN_FAILED: &str = "mail.login_failed";
pub const INSECURE: &str = "mail.insecure";
pub const UNTRUSTED: &str = "mail.untrusted_certificate";
pub const TIMEOUT: &str = "mail.timeout";
pub const BAD_REPLY: &str = "mail.bad_reply";

const MAX_REPLY_LINE: usize = 512;
const MAX_REPLY_LINES: usize = 100;
const QUIT_WAIT: Duration = Duration::from_secs(1);

/// How a session stops early.
enum Stop {
    Refused(Refused),
    /// the deadline passed
    Late,
    /// the server sent what is not an SMTP reply
    Bad,
}

impl From<Refused> for Stop {
    fn from(r: Refused) -> Stop {
        Stop::Refused(r)
    }
}

/// A session's connection: plain, or TLS over it.
enum Conn {
    Plain(TcpStream),
    #[cfg(feature = "http")]
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    /// the connection, while it changes from plain to TLS
    Gone,
}

struct Session {
    conn: Conn,
    deadline: Instant,
    buf: Vec<u8>,
}

fn timed_out(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

impl Session {
    fn left(&self) -> Result<Duration, Stop> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(Stop::Late) } else { Ok(left) }
    }

    /// Whether the connection is TLS by now.
    fn secured(&self) -> bool {
        match &self.conn {
            #[cfg(feature = "http")]
            Conn::Tls(_) => true,
            _ => false,
        }
    }

    fn socket(&self) -> Option<&TcpStream> {
        match &self.conn {
            Conn::Plain(s) => Some(s),
            #[cfg(feature = "http")]
            Conn::Tls(t) => Some(&t.sock),
            Conn::Gone => None,
        }
    }

    fn timeout(&self) -> Result<(), Stop> {
        let left = self.left()?;
        if let Some(s) = self.socket() {
            let _ = s.set_read_timeout(Some(left));
            let _ = s.set_write_timeout(Some(left));
        }
        Ok(())
    }

    fn send(&mut self, data: &[u8]) -> Result<(), Stop> {
        self.timeout()?;
        let r = match &mut self.conn {
            Conn::Plain(s) => s.write_all(data).and_then(|()| s.flush()),
            #[cfg(feature = "http")]
            Conn::Tls(t) => t.write_all(data).and_then(|()| t.flush()),
            Conn::Gone => return Err(Stop::Bad),
        };
        match r {
            Ok(()) => Ok(()),
            Err(e) if timed_out(&e) => Err(Stop::Late),
            Err(_) => Err(Stop::Bad),
        }
    }

    fn command(&mut self, line: &str) -> Result<(), Stop> {
        self.send(format!("{line}\r\n").as_bytes())
    }

    fn more(&mut self) -> Result<(), Stop> {
        self.timeout()?;
        let mut chunk = [0u8; 4096];
        let r = match &mut self.conn {
            Conn::Plain(s) => s.read(&mut chunk),
            #[cfg(feature = "http")]
            Conn::Tls(t) => t.read(&mut chunk),
            Conn::Gone => return Err(Stop::Bad),
        };
        match r {
            Ok(0) => Err(Stop::Bad),
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Ok(())
            }
            Err(e) if timed_out(&e) => Err(Stop::Late),
            Err(_) => Err(Stop::Bad),
        }
    }

    fn line(&mut self) -> Result<Vec<u8>, Stop> {
        loop {
            if let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                if line.len() > MAX_REPLY_LINE || !line.ends_with(b"\r\n") {
                    return Err(Stop::Bad);
                }
                return Ok(line[..line.len() - 2].to_vec());
            }
            if self.buf.len() > MAX_REPLY_LINE {
                return Err(Stop::Bad);
            }
            self.more()?;
        }
    }

    /// (the code, the enhanced status of its last line or "", the text of every line).
    fn reply(&mut self) -> Result<(u16, String, Vec<String>), Stop> {
        let mut lines: Vec<String> = vec![];
        let mut code: Option<u16> = None;
        loop {
            let raw = self.line()?;
            if lines.len() == MAX_REPLY_LINES {
                return Err(Stop::Bad);
            }
            let text = String::from_utf8(raw).ok().filter(|t| t.is_ascii()).ok_or(Stop::Bad)?;
            let b = text.as_bytes();
            let digits = b.len() >= 3 && b[..3].iter().all(u8::is_ascii_digit);
            let n: u16 = if digits { text[..3].parse().map_err(|_| Stop::Bad)? } else { return Err(Stop::Bad) };
            if !(200..=599).contains(&n) || b.len() > 3 && b[3] != b'-' && b[3] != b' ' || code.is_some_and(|c| c != n) {
                return Err(Stop::Bad);
            }
            code = Some(n);
            lines.push(text.get(4..).unwrap_or("").to_string());
            if b.len() == 3 || b[3] == b' ' {
                break;
            }
        }
        let first = lines.last().and_then(|l| l.split(' ').next()).unwrap_or("").to_string();
        let status = if enhanced(&first) { first } else { String::new() };
        Ok((code.unwrap_or(0), status, lines))
    }

    /// `QUIT`, its reply waited for at most a second; what happens to it changes nothing.
    fn quit(&mut self) {
        if self.command("QUIT").is_ok() {
            self.deadline = self.deadline.min(Instant::now() + QUIT_WAIT);
            let _ = self.reply();
        }
    }

    /// The reply, when its code is one of `ok`; otherwise the refusal at `stage`, after `QUIT`.
    fn expect(&mut self, stage: &str, ok: &[u16]) -> Result<Vec<String>, Stop> {
        let (code, status, lines) = self.reply()?;
        if ok.contains(&code) {
            return Ok(lines);
        }
        let r = refusal(stage, code, &status)?;
        self.quit();
        Err(Stop::Refused(r))
    }
}

/// An enhanced status code (RFC 3463): a class of 2, 4 or 5, then two numbers of one to three digits.
fn enhanced(t: &str) -> bool {
    let parts: Vec<&str> = t.split('.').collect();
    parts.len() == 3 && matches!(parts[0], "2" | "4" | "5") && parts[1..].iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()))
}

fn refusal(stage: &str, code: u16, status: &str) -> Result<Refused, Stop> {
    let payload = vec![("stage", Payload::Text(stage.into())), ("reply", Payload::Int(code as i64)), ("status", Payload::Text(status.into()))];
    match code {
        500..=599 => Ok(refused(REJECTED, payload)),
        400..=499 => Ok(refused(DEFERRED, payload)),
        _ => Err(Stop::Bad),
    }
}

/// The keywords an `EHLO` reply lists after its first line, in upper case, with their parameters: a keyword listed twice
/// keeps its first line's, except `AUTH`, whose mechanisms are every `AUTH` line's, in order, as interpreter/smtp.py
/// reads them (D-2906).
fn extensions(lines: &[String]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for l in lines.iter().skip(1) {
        let mut words = l.split_whitespace().map(str::to_ascii_uppercase);
        let Some(key) = words.next() else { continue };
        let params: Vec<String> = words.collect();
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, have)) if key == "AUTH" => have.extend(params),
            Some(_) => {}
            None => out.push((key, params)),
        }
    }
    out
}

fn extension<'e>(ext: &'e [(String, Vec<String>)], name: &str) -> Option<&'e Vec<String>> {
    ext.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// The message as DATA sends it: every line that starts with `.` given one more, then the `.` line.
pub fn dot_stuffed(data: &str) -> Vec<u8> {
    let mut lines: Vec<&str> = data.split("\r\n").collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut out = String::new();
    for l in lines {
        if l.starts_with('.') {
            out.push('.');
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    out.push_str(".\r\n");
    out.into_bytes()
}

/// The server as the client names a host: in lower case, an IPv6 address without its brackets.
fn host_of(s: &Settings) -> String {
    let h = s.host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&s.host);
    h.to_ascii_lowercase()
}

/// Submits the written message to the mailer's server in one session.
pub fn session(s: &Settings, w: &Written) -> Result<(), Refused> {
    let left = crate::request_limits::remaining();
    if left.is_some_and(|d| d.is_zero()) {
        return Err(refused(TIMEOUT, vec![]));
    }
    let ns = left.map_or(s.timeout_ns, |d| s.timeout_ns.min(d.as_nanos() as i128)).clamp(0, u64::MAX as i128) as u64;
    let deadline = Instant::now().checked_add(Duration::from_nanos(ns)).unwrap_or_else(|| Instant::now() + Duration::from_secs(u32::MAX as u64));
    let sock = match crate::client::connect_for(&host_of(s), s.port, s.loopback, s.hosts.as_ref(), deadline) {
        Ok(sock) => sock,
        Err(Some((code, payload))) => return Err(refused(code, payload.into_iter().map(|(k, v)| (k, Payload::Text(v))).collect())),
        Err(None) => return Err(refused(TIMEOUT, vec![])),
    };
    let mut c = Session { conn: Conn::Plain(sock), deadline, buf: vec![] };
    let result = run(&mut c, s, w);
    if let Some(sock) = c.socket() {
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }
    match result {
        Ok(()) => Ok(()),
        Err(Stop::Refused(r)) => Err(r),
        Err(Stop::Late) => Err(refused(TIMEOUT, vec![])),
        Err(Stop::Bad) => Err(refused(BAD_REPLY, vec![])),
    }
}

/// TLS over the session's connection, the certificate verified for the server's host, as the client verifies one.
fn secure(c: &mut Session, s: &Settings) -> Result<(), Stop> {
    let Conn::Plain(sock) = std::mem::replace(&mut c.conn, Conn::Gone) else { return Err(Stop::Bad) };
    #[cfg(feature = "http")]
    {
        match crate::client::tls_for(sock, &host_of(s), &s.trust, c.deadline) {
            Ok(stream) => {
                c.conn = Conn::Tls(Box::new(stream));
                Ok(())
            }
            Err(Some(untrusted)) => Err(Stop::Refused(refused(if untrusted { UNTRUSTED } else { INSECURE }, vec![]))),
            Err(None) => Err(Stop::Late),
        }
    }
    #[cfg(not(feature = "http"))]
    {
        let _ = (sock, s);
        Err(Stop::Refused(refused(INSECURE, vec![])))
    }
}

fn run(c: &mut Session, s: &Settings, w: &Written) -> Result<(), Stop> {
    if s.security == Security::Tls {
        secure(c, s)?;
    }
    c.expect("greeting", &[220])?;
    c.command(&format!("EHLO {}", s.hello))?;
    let mut ext = extensions(&c.expect("hello", &[250])?);
    if s.security == Security::StartTls {
        if extension(&ext, "STARTTLS").is_none() {
            c.quit(); // QUIT, and nothing else, ends the session (D-2907)
            return Err(Stop::Refused(refused(INSECURE, vec![])));
        }
        c.command("STARTTLS")?;
        let (code, _, _) = c.reply()?;
        if code != 220 {
            c.quit();
            return Err(Stop::Refused(refused(INSECURE, vec![])));
        }
        if !c.buf.is_empty() {
            return Err(Stop::Bad); // bytes the server sent before the handshake
        }
        secure(c, s)?;
        c.command(&format!("EHLO {}", s.hello))?;
        ext = extensions(&c.expect("hello", &[250])?); // only what the server says inside TLS is believed
    }
    if let (Some(user), Some(password)) = (&s.user, &s.password) {
        // never met (`create` refuses a login with `Plain`); kept so that no later change can send a password in clear
        if !c.secured() {
            return Err(Stop::Refused(refused(INSECURE, vec![])));
        }
        login(c, user, password, extension(&ext, "AUTH").cloned().unwrap_or_default())?;
    }
    let size = extension(&ext, "SIZE");
    if let Some(p) = size {
        let limit: u64 = p.first().and_then(|n| n.parse().ok()).unwrap_or(0);
        if limit > 0 && w.data.len() as u64 > limit {
            c.quit();
            return Err(Stop::Refused(refused(crate::mail::TOO_LARGE, vec![("limit", Payload::Int(limit.min(i64::MAX as u64) as i64))])));
        }
    }
    let sized = if size.is_some() { format!(" SIZE={}", w.data.len()) } else { String::new() };
    c.command(&format!("MAIL FROM:<{}>{sized}", w.sender))?;
    c.expect("sender", &[250])?;
    for r in &w.recipients {
        c.command(&format!("RCPT TO:<{r}>"))?;
        let (code, status, _) = c.reply()?;
        if code != 250 && code != 251 {
            let r = refusal("recipient", code, &status)?;
            if c.command("RSET").is_ok() && c.reply().is_ok() {
                c.quit();
            }
            return Err(Stop::Refused(r));
        }
    }
    c.command("DATA")?;
    c.expect("data", &[354])?;
    c.send(&dot_stuffed(&w.data))?;
    c.expect("data", &[250])?;
    c.quit();
    Ok(())
}

fn login(c: &mut Session, user: &str, password: &str, mechanisms: Vec<String>) -> Result<(), Stop> {
    fn answer(c: &mut Session, ok: u16) -> Result<(), Stop> {
        let (code, _, _) = c.reply()?;
        if code == ok {
            return Ok(());
        }
        c.quit();
        Err(Stop::Refused(refused(LOGIN_FAILED, vec![("reply", Payload::Int(code as i64))])))
    }
    let b64 = |t: &str| crate::mail::base64(t.as_bytes());
    if mechanisms.iter().any(|m| m == "PLAIN") {
        c.command(&format!("AUTH PLAIN {}", b64(&format!("\0{user}\0{password}"))))?;
        answer(c, 235)
    } else if mechanisms.iter().any(|m| m == "LOGIN") {
        c.command("AUTH LOGIN")?;
        answer(c, 334)?;
        c.command(&b64(user))?;
        answer(c, 334)?;
        c.command(&b64(password))?;
        answer(c, 235)
    } else {
        c.quit();
        Err(Stop::Refused(refused(LOGIN_FAILED, vec![("reply", Payload::Int(0))])))
    }
}
