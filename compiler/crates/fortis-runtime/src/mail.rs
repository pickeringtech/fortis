//! The mail kit (`fortis.mail`; Platform 4.7; X-1419) for the VM and native code: addresses, the checks a message
//! passes before anything is sent, how a message is written, and the outbox a test reads. The interpreter's
//! interpreter/mail.py is the same algorithm: tests/cases/mail/address.json and write.json hold the two to the same
//! answers and the same bytes. The module's documentation there gives the order of checks and the form of a message.
use std::sync::{Arc, Mutex};

pub const BAD_ADDRESS: &str = "mail.bad_address";
pub const BAD_MESSAGE: &str = "mail.bad_message";
pub const BAD_SETTINGS: &str = "mail.bad_settings";
pub const TOO_LARGE: &str = "mail.too_large";

pub const DEFAULT_TIMEOUT_NS: i128 = 60_000_000_000;
pub const DEFAULT_MAX_SIZE: u64 = 10 * 1024 * 1024;
const MAX_RECIPIENTS: usize = 100;
const LINE: usize = 78;
const MAX_LINE: usize = 998;
const BOUNDARIES: [&str; 2] = ["=_fortis_1", "=_fortis_2"];
const SPECIALS: &str = "()<>[]:;@\\,.\"";
const OWN_HEADERS: [&str; 15] = ["date", "from", "sender", "to", "cc", "bcc", "reply-to", "subject", "message-id", "mime-version",
    "content-type", "content-transfer-encoding", "content-disposition", "return-path", "received"];
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// A failure of the kit: its code and its payload (text values; `limit` and `reply` are integers written as text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub payload: Vec<(&'static str, Payload)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Int(i64),
}

pub fn refused(code: &'static str, payload: Vec<(&'static str, Payload)>) -> Refused {
    Refused { code, payload }
}

fn bad_message(field: String) -> Refused {
    refused(BAD_MESSAGE, vec![("field", Payload::Text(field))])
}

/// The message template of the kit's failure, as fortis.mail declares it, or "" for one that declares none.
pub fn message_of(code: &str) -> &'static str {
    match code {
        "mail.bad_message" => "the message's ${field} cannot be sent",
        "mail.bad_settings" => "the mailer's ${field} cannot be used",
        "mail.too_large" => "the message is longer than ${limit} bytes",
        "mail.rejected" => "the server refused the ${stage} (${reply} ${status})",
        "mail.deferred" => "the server deferred the ${stage} (${reply} ${status})",
        "mail.login_failed" => "the server refused the login (${reply})",
        _ => "",
    }
}

// ---- addresses -------------------------------------------------------------------------------------------------------

fn atext(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~-".contains(&c)
}

fn label_ok(l: &str) -> bool {
    let b = l.as_bytes();
    !b.is_empty() && b.len() <= 63 && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-') && b[0] != b'-' && b[b.len() - 1] != b'-'
}

/// `text` as an address, unchanged, or `mail.bad_address`: a dot-atom local part of at most 64 bytes, `@`, and one or
/// more labels of letters, digits and `-` (not first or last), each at most 63 bytes; at most 254 bytes, ASCII only.
pub fn parse_address(text: &str) -> Result<String, Refused> {
    let bad = || refused(BAD_ADDRESS, vec![]);
    if text.is_empty() || text.len() > 254 || !text.is_ascii() || text.matches('@').count() != 1 {
        return Err(bad());
    }
    let (local, domain) = text.split_once('@').ok_or_else(bad)?;
    if local.is_empty() || local.len() > 64 || local.split('.').any(|a| a.is_empty() || !a.bytes().all(atext)) {
        return Err(bad());
    }
    if domain.split('.').any(|l| !label_ok(l)) {
        return Err(bad());
    }
    Ok(text.to_string())
}

/// The address as recipients are compared: the local part exactly, the domain without regard to ASCII case.
pub fn address_key(address: &str) -> String {
    match address.rsplit_once('@') {
        Some((local, domain)) => format!("{local}@{}", domain.to_ascii_lowercase()),
        None => address.to_string(),
    }
}

// ---- the message's checks --------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Mailbox {
    pub address: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct File {
    pub name: String,
    pub content_type: String,
    pub content: Vec<u8>,
}

/// A message as the program built it: what `Message`'s fields hold, with the HTML fragment's text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Draft {
    pub sender: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub reply_to: Option<Mailbox>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<File>,
    pub headers: Vec<(String, String)>,
}

/// A message as it was handed to the transport (`Sent`), with its envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub sender: String,
    pub recipients: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<String>,
    pub data: String,
    /// without its angle brackets, for the span (Platform 6.6)
    pub message_id: String,
}

/// A character header text must not hold: C0, DEL, C1, U+2028 and U+2029.
fn control(c: char) -> bool {
    let o = c as u32;
    o < 0x20 || (0x7F..=0x9F).contains(&o) || o == 0x2028 || o == 0x2029
}

/// `to`, `cc` and `bcc`, in that order, each once.
pub fn recipients(d: &Draft) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    d.to.iter().chain(d.cc.iter()).chain(d.bcc.iter()).filter(|m| seen.insert(address_key(&m.address))).map(|m| m.address.clone()).collect()
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`{|}~".contains(&c))
}

/// The envelope's recipients of a message that passes its checks, or `mail.bad_message` naming the first fault.
pub fn check(d: &Draft) -> Result<Vec<String>, Refused> {
    let rcpt = recipients(d);
    if rcpt.is_empty() || rcpt.len() > MAX_RECIPIENTS {
        return Err(bad_message("recipients".into()));
    }
    let mut texts: Vec<(String, Option<&String>)> = vec![("subject".into(), Some(&d.subject)), ("sender.name".into(), d.sender.name.as_ref())];
    if let Some(r) = &d.reply_to {
        texts.push(("replyTo.name".into(), r.name.as_ref()));
    }
    texts.extend(d.to.iter().enumerate().map(|(i, m)| (format!("to[{i}].name"), m.name.as_ref())));
    texts.extend(d.cc.iter().enumerate().map(|(i, m)| (format!("cc[{i}].name"), m.name.as_ref())));
    for (place, text) in texts {
        if let Some(t) = text {
            if t.chars().any(control) || t.len() > MAX_LINE {
                return Err(bad_message(place));
            }
        }
    }
    for (i, f) in d.attachments.iter().enumerate() {
        if f.name.is_empty() || f.name.len() > 255 || f.name.contains('/') || f.name.contains('\\') || f.name.chars().any(control) {
            return Err(bad_message(format!("attachments[{i}].name")));
        }
    }
    for (i, f) in d.attachments.iter().enumerate() {
        let ok = match f.content_type.split_once('/') {
            // RFC 6838 4.2 names a type and a subtype in at most 127 characters each, so the line stays below 998 (D-2905)
            Some((kind, sub)) => token(kind) && token(sub) && kind.len() <= 127 && sub.len() <= 127,
            None => false,
        };
        if !ok {
            return Err(bad_message(format!("attachments[{i}].contentType")));
        }
    }
    for (i, (name, value)) in d.headers.iter().enumerate() {
        let name_ok = !name.is_empty() && name.bytes().all(|c| (b'!'..=b'~').contains(&c) && c != b':');
        if !name_ok || OWN_HEADERS.contains(&name.to_ascii_lowercase().as_str())
            || !value.chars().all(|c| c == '\t' || (' '..='~').contains(&c)) || name.len() + 2 + value.len() > MAX_LINE {
            return Err(bad_message(format!("headers[{i}]")));
        }
    }
    Ok(rcpt)
}

// ---- writing ---------------------------------------------------------------------------------------------------------

/// RFC 5322's date of an instant `seconds` after the epoch, in UTC: `Thu, 01 Jan 1970 00:00:00 +0000`.
pub fn date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (y, m, d) = crate::time::civil_from_days(days);
    let weekday = DAYS[(days + 3).rem_euclid(7) as usize];
    format!("{weekday}, {d:02} {} {y:04} {:02}:{:02}:{:02} +0000", MONTHS[m as usize - 1], rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Standard base64 (RFC 4648 section 4), with padding.
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

/// `text` as RFC 2047 encoded words (`=?UTF-8?B?...?=`), each at most 75 characters and whole characters.
fn encoded_words(text: &str) -> Vec<String> {
    let mut words: Vec<Vec<u8>> = vec![];
    let mut chunk: Vec<u8> = vec![];
    for c in text.chars() {
        let mut b = [0u8; 4];
        let b = c.encode_utf8(&mut b).as_bytes();
        if chunk.len() + b.len() > 45 {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.extend_from_slice(b);
    }
    if !chunk.is_empty() || words.is_empty() {
        words.push(chunk);
    }
    words.iter().map(|w| format!("=?UTF-8?B?{}?=", base64(w))).collect()
}

fn plain(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c))
}

/// A display name's (`name`) or a subject's pieces, which a header may fold between: the text as it is, a name with
/// specials as one quoted string, or, for any other text and for a piece too long for a line of its own, encoded
/// words: a header line holds one piece of at most 77 characters, or several within 78, never 998.
/// Plain text in the pieces a header may fold between: split only at a single space between two words, so a run of
/// spaces stays in its piece, whose length the line's limit then bounds (D-2905); interpreter/mail.py's `FOLD_AT`.
fn fold_points(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..b.len().saturating_sub(1) {
        if b[i] == b' ' && b[i - 1] != b' ' && b[i + 1] != b' ' {
            out.push(text[start..i].to_string());
            start = i + 1;
        }
    }
    out.push(text[start..].to_string());
    out
}

fn words(text: &str, name: bool) -> Vec<String> {
    if plain(text) && !text.contains("=?") {
        let pieces: Vec<String> = if name && text.chars().any(|c| SPECIALS.contains(c)) {
            vec![format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))]
        } else {
            fold_points(text)
        };
        if pieces.iter().all(|p| p.len() < LINE) {
            return pieces;
        }
    }
    encoded_words(text)
}

fn mailbox(m: &Mailbox) -> Vec<String> {
    match &m.name {
        Some(n) if !n.trim_matches(' ').is_empty() => {
            let mut out = words(n, true);
            out.push(format!("<{}>", m.address));
            out
        }
        _ => vec![m.address.clone()],
    }
}

/// A header line `name: ...` of pieces, each (the separator before it, the piece): folded before a piece that would
/// take the line past 78 characters, never before an empty piece, so that unfolding gives the line back.
fn fold(name: &str, pieces: &[(&str, String)]) -> String {
    let mut out: Vec<String> = vec![];
    let mut line = format!("{name}:");
    for (i, (sep, piece)) in pieces.iter().enumerate() {
        let sep = if i == 0 { " " } else { *sep };
        if i > 0 && !piece.is_empty() && line.len() + sep.len() + piece.len() > LINE {
            out.push(format!("{line}{}", sep.trim_end_matches(' ')));
            line = format!(" {piece}");
        } else {
            line.push_str(sep);
            line.push_str(piece);
        }
    }
    out.push(line);
    out.join("\r\n")
}

fn addresses(name: &str, ms: &[Mailbox]) -> String {
    let mut pieces = vec![];
    for (i, m) in ms.iter().enumerate() {
        for (j, p) in mailbox(m).into_iter().enumerate() {
            pieces.push((if j == 0 { if i > 0 { ", " } else { " " } } else { " " }, p));
        }
    }
    fold(name, &pieces)
}

fn subject(text: &str) -> String {
    fold("Subject", &words(text, false).into_iter().map(|w| (" ", w)).collect::<Vec<_>>())
}

/// The lines of a body: CR LF, a lone CR and a lone LF each end one; a final line end starts no line of its own.
fn lines(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let b = text.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'\r' || b[i] == b'\n' {
            out.push(&text[start..i]);
            i += if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            start = i;
        } else {
            i += 1;
        }
    }
    if start < b.len() || out.is_empty() {
        out.push(&text[start..]);
    }
    out
}

/// `text` in quoted-printable (RFC 2045 6.7), lines of at most 76 characters, each ending CR LF.
fn quoted_printable(text: &str) -> String {
    let mut out = String::new();
    for line in lines(text) {
        let data = line.as_bytes();
        let mut cur = String::new();
        for (i, &b) in data.iter().enumerate() {
            let last = i == data.len() - 1;
            let t = if (33..=126).contains(&b) && b != b'=' || (b == b'\t' || b == b' ') && !last { (b as char).to_string() } else { format!("={b:02X}") };
            if cur.len() + t.len() > 75 {
                out.push_str(&cur);
                out.push_str("=\r\n");
                cur.clear();
            }
            cur.push_str(&t);
        }
        out.push_str(&cur);
        out.push_str("\r\n");
    }
    out
}

fn base64_lines(data: &[u8]) -> String {
    let text = base64(data);
    if text.is_empty() {
        return "\r\n".into();
    }
    text.as_bytes().chunks(76).map(|c| format!("{}\r\n", std::str::from_utf8(c).unwrap_or(""))).collect()
}

/// The HTML part's document: the subject, escaped as the `html` binding escapes text (LR 16.1), as its title, and the
/// fragment as its body.
fn document(subject_text: &str, fragment: &str) -> String {
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title></head><body>{fragment}</body></html>", crate::web::escape(subject_text, false))
}

/// A MIME parameter: a quoted string when the value is visible ASCII and spaces, else RFC 2231's `attribute*`.
fn parameter(attribute: &str, value: &str) -> String {
    if plain(value) {
        return format!("{attribute}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
    }
    let encoded: String = value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("{attribute}*=utf-8''{encoded}")
}

type Entity = (Vec<String>, String);

fn text_part() -> Vec<String> {
    vec!["Content-Type: text/plain; charset=utf-8".into(), "Content-Transfer-Encoding: quoted-printable".into()]
}

fn html_part() -> Vec<String> {
    vec!["Content-Type: text/html; charset=utf-8".into(), "Content-Transfer-Encoding: quoted-printable".into()]
}

fn multipart(kind: &str, boundary: &str, parts: Vec<Entity>) -> Entity {
    let mut body = String::new();
    for (hs, b) in parts {
        body.push_str(&format!("--{boundary}\r\n"));
        for h in hs {
            body.push_str(&h);
            body.push_str("\r\n");
        }
        body.push_str("\r\n");
        body.push_str(&b);
        // the delimiter's own CR LF (RFC 2046 5.1.1), so the part's last line keeps its line end (D-2901)
        body.push_str("\r\n");
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    (vec![format!("Content-Type: multipart/{kind}; boundary=\"{boundary}\"")], body)
}

/// The message as submitted, after `check`: its headers and its body, with CR LF line ends.
pub fn write(d: &Draft, date_text: &str, message_id: &str) -> Result<Written, Refused> {
    let rcpt = check(d)?;
    let mut head = vec![format!("Date: {date_text}"), addresses("From", std::slice::from_ref(&d.sender))];
    if !d.to.is_empty() {
        head.push(addresses("To", &d.to));
    }
    if !d.cc.is_empty() {
        head.push(addresses("Cc", &d.cc));
    }
    if let Some(r) = &d.reply_to {
        head.push(addresses("Reply-To", std::slice::from_ref(r)));
    }
    head.push(subject(&d.subject));
    head.push(format!("Message-ID: <{message_id}>"));
    head.push("MIME-Version: 1.0".into());
    head.extend(d.headers.iter().map(|(n, v)| format!("{n}: {v}")));
    let html = d.html.as_ref().map(|f| document(&d.subject, f));
    let mut content: Entity = (text_part(), quoted_printable(&d.text));
    if let Some(h) = &html {
        let inner = if d.attachments.is_empty() { BOUNDARIES[0] } else { BOUNDARIES[1] };
        content = multipart("alternative", inner, vec![content, (html_part(), quoted_printable(h))]);
    }
    if !d.attachments.is_empty() {
        let mut parts = vec![content];
        for f in &d.attachments {
            let hs = vec![
                fold("Content-Type", &[(" ", format!("{};", f.content_type)), (" ", parameter("name", &f.name))]),
                fold("Content-Disposition", &[(" ", "attachment;".into()), (" ", parameter("filename", &f.name))]),
                "Content-Transfer-Encoding: base64".into(),
            ];
            parts.push((hs, base64_lines(&f.content)));
        }
        content = multipart("mixed", BOUNDARIES[0], parts);
    }
    let mut data = String::new();
    for h in head.iter().chain(content.0.iter()) {
        data.push_str(h);
        data.push_str("\r\n");
    }
    data.push_str("\r\n");
    data.push_str(&content.1);
    Ok(Written { sender: d.sender.address.clone(), recipients: rcpt, subject: d.subject.clone(), text: d.text.clone(), html,
        attachments: d.attachments.iter().map(|f| f.name.clone()).collect(), data, message_id: message_id.to_string() })
}

/// A 64-bit word no other call repeats except by chance (as telemetry's incarnation takes its words).
fn unique_word() -> u64 {
    use std::hash::{BuildHasher, Hash, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    COUNTER.fetch_add(1, Ordering::Relaxed).hash(&mut h);
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()).hash(&mut h);
    std::process::id().hash(&mut h);
    h.finish()
}

/// `32 hexadecimal digits @ the sender's domain`: an outbox's count, or 128 random bits for a server mailer.
pub fn message_id(number: Option<u64>, sender: &str) -> String {
    let digits = match number {
        Some(n) => format!("{n:032x}"),
        None => format!("{:016x}{:016x}", unique_word(), unique_word()),
    };
    format!("{digits}@{}", sender.rsplit_once('@').map_or("", |(_, d)| d))
}

// ---- mailers and outboxes --------------------------------------------------------------------------------------------

/// What an outbox keeps, in the host: the messages its mailers wrote, and the count its message IDs come from.
#[derive(Debug, Default)]
pub struct OutboxState {
    pub sent: Vec<Written>,
    pub count: u64,
}

pub type Outbox = Arc<Mutex<OutboxState>>;

pub fn outbox() -> Outbox {
    Arc::new(Mutex::new(OutboxState::default()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    StartTls,
    Tls,
    Plain,
}

impl Security {
    pub fn of(variant: &str) -> Security {
        match variant {
            "Tls" => Security::Tls,
            "Plain" => Security::Plain,
            _ => Security::StartTls,
        }
    }
}

/// A mailer: the server's settings (an outbox's mailer keeps `outbox` instead), its limits and the authorities it
/// trusts beside the system's (PEM text).
#[derive(Debug, Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: Option<String>,
    pub password: Option<String>,
    pub hello: String,
    pub loopback: bool,
    pub hosts: Option<crate::egress::Hosts>,
    pub timeout_ns: i128,
    pub max_size: u64,
    pub trust: Vec<String>,
    pub outbox: Option<Outbox>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { host: "outbox".into(), port: 587, security: Security::StartTls, user: None, password: None, hello: "localhost".into(),
            loopback: false, hosts: None, timeout_ns: DEFAULT_TIMEOUT_NS, max_size: DEFAULT_MAX_SIZE, trust: vec![], outbox: None }
    }
}

/// A `hello` name: a domain name, or an address literal (`[192.0.2.1]`, `[IPv6:...]`).
fn hello_ok(name: &str) -> bool {
    if let Some(inner) = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        // the tag compared as bytes: a slice at byte 5 inside a multi-byte character would panic (D-3076)
        if inner.as_bytes().get(..5).is_some_and(|p| p.eq_ignore_ascii_case(b"ipv6:")) {
            return inner[5..].parse::<std::net::Ipv6Addr>().is_ok();
        }
        return inner.parse::<std::net::Ipv4Addr>().is_ok();
    }
    name.len() <= 253 && name.split('.').all(label_ok)
}

/// A server's host: a name or an IP address as the client reads one (egress.rs), without a port or a scheme.
fn host_ok(host: &str) -> bool {
    crate::egress::Host::read(host).is_some()
}

/// `Mailer.create`'s settings, or `mail.bad_settings` naming the field: a host that is no host, a `hello` that is no
/// domain name or address literal, a login with `Plain`, or a user or password holding NUL.
#[allow(clippy::too_many_arguments)]
pub fn create(host: &str, port: u16, security: Security, user: Option<String>, password: Option<String>, hello: &str, loopback: bool, hosts: Option<crate::egress::Hosts>) -> Result<Settings, Refused> {
    let bad = |f: &str| refused(BAD_SETTINGS, vec![("field", Payload::Text(f.into()))]);
    if !host_ok(host) {
        return Err(bad("host"));
    }
    if !hello_ok(hello) {
        return Err(bad("hello"));
    }
    if user.is_some() && security == Security::Plain {
        return Err(bad("login"));
    }
    // RFC 4616's `AUTH PLAIN` separates the user and the password with NUL, so neither may hold one (D-2904)
    if user.as_deref().is_some_and(|u| u.contains('\0')) || password.as_deref().is_some_and(|p| p.contains('\0')) {
        return Err(bad("login"));
    }
    Ok(Settings { host: host.into(), port, security, user, password, hello: hello.into(), loopback, hosts, ..Settings::default() })
}

/// The PEM text of `trusting`, or `mail.bad_settings` with `field` `certificates`.
pub fn check_trust(pem: &str) -> Result<(), Refused> {
    crate::client::check_trust(pem).map_err(|_| refused(BAD_SETTINGS, vec![("field", Payload::Text("certificates".into()))]))
}

fn too_large(limit: u64) -> Refused {
    refused(TOO_LARGE, vec![("limit", Payload::Int(limit.min(i64::MAX as u64) as i64))])
}

/// Checks and writes the message, then keeps it (an outbox's mailer) or submits it (smtp.rs). A message that passes its
/// checks is counted in `mail_send_duration_seconds` under its server (`outbox` for an outbox's mailer) and its outcome;
/// one that fails them is not, since nothing was sent (Platform 4.7, 6.6).
pub fn send(s: &Settings, d: &Draft, now_seconds: i64) -> Result<Written, Refused> {
    let started = std::time::Instant::now();
    if let Some(outbox) = &s.outbox {
        let mut kept = outbox.lock().unwrap_or_else(|e| e.into_inner());
        let number = kept.count + 1;
        let w = write(d, &date(now_seconds), &message_id(Some(number), &d.sender.address))?;
        if w.data.len() as u64 > s.max_size {
            return Err(too_large(s.max_size));
        }
        kept.count = number;
        kept.sent.push(w.clone());
        crate::metrics::registry().record_mail("outbox", "sent", started.elapsed().as_nanos() as i128);
        return Ok(w);
    }
    let w = write(d, &date(now_seconds), &message_id(None, &d.sender.address))?;
    if w.data.len() as u64 > s.max_size {
        return Err(too_large(s.max_size));
    }
    submit(s, &w, started)?;
    Ok(w)
}

/// Submits a written message to the mailer's server in one SMTP session (smtp.rs): one `CLIENT` span, `mail send`,
/// whose status is `ERROR` with the failure's code when it fails, and the metric's outcome `sent`, `rejected`, `deferred`
/// or `failed` (Platform 6.6).
pub fn submit(s: &Settings, w: &Written, started: std::time::Instant) -> Result<(), Refused> {
    use crate::tracing::{self, Attribute as A};
    let mut span = tracing::start("mail send", 3, vec![
        ("server.address".into(), A::String(s.host.clone())),
        ("server.port".into(), A::Int(s.port as i64)),
        ("fortis.mail.recipients".into(), A::Int(w.recipients.len() as i64)),
        ("fortis.mail.message_id".into(), A::String(w.message_id.clone())),
    ], None);
    let result = crate::smtp::session(s, w);
    let outcome = match &result {
        Ok(()) => "sent",
        Err(r) if r.code == "mail.rejected" => "rejected",
        Err(r) if r.code == "mail.deferred" => "deferred",
        Err(_) => "failed",
    };
    if let (Some(span), Err(r)) = (span.as_mut(), &result) {
        span.error(r.code);
    }
    crate::metrics::registry().record_mail(&s.host, outcome, started.elapsed().as_nanos() as i128);
    if let Some(span) = span {
        span.finish();
    }
    result
}

/// What an outbox's mailers have sent so far, in order.
pub fn sent(outbox: &Outbox) -> Vec<Written> {
    outbox.lock().unwrap_or_else(|e| e.into_inner()).sent.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(date(1_765_317_600), "Tue, 09 Dec 2025 22:00:00 +0000");
        assert_eq!(date(-1), "Wed, 31 Dec 1969 23:59:59 +0000");
    }

    #[test]
    fn base64_of_rfc4648() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }
}
