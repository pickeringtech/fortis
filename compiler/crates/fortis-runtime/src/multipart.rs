//! Multipart form bodies (Platform 4.2, Uploads; X-1408), the peer of `interpreter/multipart.py`: the boundary a
//! request's `Content-Type` names, the parts of a `multipart/form-data` body, a file name made safe, a declared media
//! type normalised, the signature table of `detectedType()`, and the body the test client writes (`postForm`). The case
//! tables `tests/cases/forms/multipart.json`, `signatures.json` and `tests/cases/http/multipart_client.json` drive both;
//! the Python module's comment states the rules.

/// The most bytes of a part's head, its empty line included.
pub const HEAD: usize = 8 * 1024;
/// The most lines of a part's head.
pub const LINES: usize = 16;
/// The most parts of a body.
pub const PARTS: usize = 256;
pub const OCTET_STREAM: &str = "application/octet-stream";

/// Why a request's `Content-Type` names no boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoBoundary {
    /// another media type: 415
    Unsupported,
    /// a missing, repeated or malformed boundary: 400
    Bad,
}

/// An upload form's body as it reaches a backend: its bytes, its boundary and the route's file limit. It crosses to
/// the program's thread whole (`relay`), and the backend reads its parts there.
#[derive(Clone, Debug, PartialEq)]
pub struct FormBody { pub bytes: std::sync::Arc<Vec<u8>>, pub boundary: Vec<u8>, pub file_limit: Option<usize> }

impl FormBody {
    /// The body's parts, or None for a body that is not one.
    pub fn parts(&self) -> Option<Vec<Part<'_>>> { parse(&self.bytes, &self.boundary) }
}

/// One part of a body.
#[derive(Clone, Debug, PartialEq)]
pub struct Part<'a> {
    pub name: String,
    /// as sent, escapes decoded; None for a text field
    pub file_name: Option<String>,
    /// the part's `Content-Type` as sent
    pub content_type: Option<String>,
    pub data: &'a [u8],
    /// a text field's content
    pub text: Option<String>,
}

impl Part<'_> {
    /// An empty file input: a file part with an empty file name and no content.
    pub fn absent(&self) -> bool { self.file_name.as_deref() == Some("") && self.data.is_empty() }
}

fn tchar(c: u8) -> bool { c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c) }
fn bchar(c: u8) -> bool { c.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&c) }
fn ows(c: u8) -> bool { c == b' ' || c == b'\t' }
fn trim(s: &[u8]) -> &[u8] {
    let start = s.iter().position(|c| !ows(*c)).unwrap_or(s.len());
    let end = s.iter().rposition(|c| !ows(*c)).map_or(start, |e| e + 1);
    &s[start..end]
}
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() { return None; }
    let first = needle[0];
    let mut at = from;
    while at + needle.len() <= hay.len() {
        match hay[at..hay.len() - needle.len() + 1].iter().position(|c| *c == first) {
            None => return None,
            Some(p) => {
                let i = at + p;
                if &hay[i..i + needle.len()] == needle { return Some(i); }
                at = i + 1;
            }
        }
    }
    None
}

/// The boundary of a multipart form's `Content-Type`.
pub fn boundary(headers: &[(String, String)]) -> Result<Vec<u8>, NoBoundary> {
    let values: Vec<&str> = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str()).collect();
    if values.len() != 1 { return Err(NoBoundary::Unsupported); }
    let mut pieces = values[0].split(';');
    let kind = trim(pieces.next().unwrap_or("").as_bytes());
    if !kind.eq_ignore_ascii_case(b"multipart/form-data") { return Err(NoBoundary::Unsupported); }
    let mut found = vec![];
    for piece in pieces {
        if trim(piece.as_bytes()).is_empty() { continue; }
        let Some((key, value)) = piece.split_once('=') else { return Err(NoBoundary::Bad) };
        if trim(key.as_bytes()).eq_ignore_ascii_case(b"boundary") { found.push(trim(value.as_bytes())); }
    }
    if found.len() != 1 { return Err(NoBoundary::Bad); }
    let mut b = found[0];
    if b.len() >= 2 && b[0] == b'"' && b[b.len() - 1] == b'"' { b = &b[1..b.len() - 1]; }
    else if b.contains(&b' ') { return Err(NoBoundary::Bad); }
    if b.is_empty() || b.len() > 70 || b[b.len() - 1] == b' ' || !b.iter().all(|c| bchar(*c)) { return Err(NoBoundary::Bad); }
    Ok(b.to_vec())
}

fn unescape(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        let three = value.get(i..i + 3).map(|t| t.to_ascii_uppercase());
        match three.as_deref() {
            Some(b"%22") => { out.push(b'"'); i += 3; }
            Some(b"%0D") => { out.push(b'\r'); i += 3; }
            Some(b"%0A") => { out.push(b'\n'); i += 3; }
            _ => { out.push(value[i]); i += 1; }
        }
    }
    out
}

/// The name and file name of a `form-data` disposition, or None when it is not one.
fn disposition(value: &[u8]) -> Option<(String, Option<String>)> {
    let at = value.iter().position(|c| *c == b';');
    if !trim(&value[..at.unwrap_or(value.len())]).eq_ignore_ascii_case(b"form-data") { return None; }
    let (mut i, n) = (at.unwrap_or(value.len()), value.len());
    let (mut name, mut file_name): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let skip = |i: &mut usize| while *i < n && ows(value[*i]) { *i += 1 };
    loop {
        skip(&mut i);
        if i == n { break; }
        if value[i] != b';' { return None; }
        i += 1;
        skip(&mut i);
        if i == n { break; }
        let start = i;
        while i < n && tchar(value[i]) { i += 1; }
        let key = value[start..i].to_ascii_lowercase();
        if key.is_empty() { return None; }
        skip(&mut i);
        if i == n || value[i] != b'=' { return None; }
        i += 1;
        skip(&mut i);
        let v = if i < n && value[i] == b'"' {
            let end = value[i + 1..].iter().position(|c| *c == b'"')? + i + 1;
            let v = &value[i + 1..end];
            i = end + 1;
            v
        } else {
            let start = i;
            while i < n && tchar(value[i]) { i += 1; }
            if start == i { return None; }
            &value[start..i]
        };
        let slot = match key.as_slice() { b"name" => &mut name, b"filename" => &mut file_name, _ => continue };
        if slot.is_some() { return None; }
        *slot = Some(v);
    }
    let name = String::from_utf8(unescape(name?)).ok()?;
    let file_name = match file_name { Some(f) => Some(String::from_utf8(unescape(f)).ok()?), None => None };
    Some((name, file_name))
}

/// A part's name, file name and content type from its head's lines, or None.
fn head(lines: &[&[u8]]) -> Option<(String, Option<String>, Option<String>)> {
    let (mut disp, mut kind, mut encoding) = (vec![], vec![], vec![]);
    for line in lines {
        let colon = line.iter().position(|c| *c == b':').filter(|c| *c > 0)?;
        if !line[..colon].iter().all(|c| tchar(*c)) { return None; }
        let value = trim(&line[colon + 1..]);
        if value.iter().any(|c| (*c < 0x20 && *c != b'\t') || *c == 0x7f) { return None; }
        match line[..colon].to_ascii_lowercase().as_slice() {
            b"content-disposition" => disp.push(value),
            b"content-type" => kind.push(value),
            b"content-transfer-encoding" => encoding.push(value),
            _ => {}
        }
    }
    if disp.len() != 1 || kind.len() > 1 || encoding.len() > 1 { return None; }
    if let Some(e) = encoding.first() {
        if !matches!(e.to_ascii_lowercase().as_slice(), b"binary" | b"8bit" | b"7bit") { return None; }
    }
    let (name, file_name) = disposition(disp[0])?;
    Some((name, file_name, kind.first().map(|k| k.iter().map(|c| char::from(*c)).collect())))
}

/// The parts of a multipart body whose boundary is `b`, or None for a body that is not one (400).
pub fn parse<'a>(body: &'a [u8], b: &[u8]) -> Option<Vec<Part<'a>>> {
    let mut dash = b"--".to_vec();
    dash.extend_from_slice(b);
    let mut delimiter = b"\r\n".to_vec();
    delimiter.extend_from_slice(&dash);
    let mut at = if body.starts_with(&dash) { dash.len() } else { find(body, &delimiter, 0)? + delimiter.len() };
    let mut parts = vec![];
    loop {
        if body[at..].starts_with(b"--") { return Some(parts); }
        while at < body.len() && ows(body[at]) { at += 1; }
        if !body[at..].starts_with(b"\r\n") { return None; }
        at += 2;
        if parts.len() == PARTS { return None; }
        let start = at;
        let mut lines: Vec<&[u8]> = vec![];
        loop {
            let nl = body[at..].iter().position(|c| *c == b'\n')? + at;
            if nl + 1 - start > HEAD { return None; }
            let line = &body[at..=nl];
            if !line.ends_with(b"\r\n") || line[..line.len() - 2].iter().any(|c| *c == b'\r') { return None; }
            at = nl + 1;
            if line == b"\r\n" { break; }
            lines.push(&line[..line.len() - 2]);
            if lines.len() > LINES { return None; }
        }
        let (name, file_name, content_type) = head(&lines)?;
        let end = find(body, &delimiter, at)?;
        let data = &body[at..end];
        let text = if file_name.is_none() { Some(std::str::from_utf8(data).ok()?.to_string()) } else { None };
        parts.push(Part { name, file_name, content_type, data, text });
        at = end + delimiter.len();
    }
}

/// A file name as the program sees it: the last segment after `/` or `\`, without C0 and C1 controls or U+007F, in
/// NFC, and empty for `.` or `..`. A name is never a path.
pub fn file_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let kept: String = last.chars().filter(|c| !(*c < '\u{20}' || ('\u{7f}'..='\u{9f}').contains(c))).collect();
    let kept = crate::normalise::nfc(&kept);
    if kept == "." || kept == ".." { String::new() } else { kept }
}

/// A declared media type in lower case without its parameters, or `application/octet-stream` for none or one that is
/// not `type/subtype`.
pub fn media_type(declared: Option<&str>) -> String {
    let Some(d) = declared else { return OCTET_STREAM.into() };
    let kind = String::from_utf8_lossy(trim(d.split(';').next().unwrap_or("").as_bytes())).to_ascii_lowercase();
    let token = |s: &str| !s.is_empty() && s.bytes().all(tchar);
    match kind.split_once('/') { Some((t, s)) if token(t) && token(s) => kind, _ => OCTET_STREAM.into() }
}

/// The media type the content's first bytes show, from a fixed table, or None (`detectedType()`).
pub fn detected_type(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("image/png"); }
    if data.starts_with(b"\xff\xd8\xff") { return Some("image/jpeg"); }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") { return Some("image/gif"); }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" { return Some("image/webp"); }
    if data.len() >= 12 && &data[4..8] == b"ftyp" && matches!(&data[8..12], b"avif" | b"avis") { return Some("image/avif"); }
    if data.starts_with(b"%PDF-") { return Some("application/pdf"); }
    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") { return Some("application/zip"); }
    None
}

/// A file limit as its message writes it: whole MiB or KiB, otherwise bytes.
pub fn limit_text(n: usize) -> String {
    if n > 0 && n % (1 << 20) == 0 { format!("{} MiB", n >> 20) }
    else if n > 0 && n % 1024 == 0 { format!("{} KiB", n >> 10) }
    else if n == 1 { "1 byte".into() }
    else { format!("{n} bytes") }
}

/// The `_csrf` text fields of a multipart form body (Platform 8.2), or None when the request is not one.
pub fn csrf_fields(headers: &[(String, String)], body: &[u8]) -> Option<Vec<String>> {
    let b = boundary(headers).ok()?;
    Some(parse(body, &b).map(|parts| parts.into_iter().filter(|p| p.name == "_csrf").filter_map(|p| p.text).collect()).unwrap_or_default())
}

fn quoted(s: &str) -> Vec<u8> {
    let mut out = vec![];
    for c in s.bytes() {
        match c { b'"' => out.extend_from_slice(b"%22"), b'\r' => out.extend_from_slice(b"%0D"), b'\n' => out.extend_from_slice(b"%0A"), c => out.push(c) }
    }
    out
}

/// One part `postForm` sends: its name, its file name (None for a text field), its media type and its content.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing { pub name: String, pub file_name: Option<String>, pub media_type: String, pub data: Vec<u8> }

/// The `Content-Type` and body `postForm` sends for `parts`: the boundary is `fortis-form-N` for the smallest N whose
/// delimiter appears in no part, so every backend sends the same bytes.
pub fn encode(parts: &[Outgoing]) -> (String, Vec<u8>) {
    let heads: Vec<(Vec<u8>, &[u8])> = parts.iter().map(|p| {
        let mut h = b"Content-Disposition: form-data; name=\"".to_vec();
        h.extend(quoted(&p.name));
        h.push(b'"');
        if let Some(f) = &p.file_name {
            h.extend_from_slice(b"; filename=\"");
            h.extend(quoted(f));
            h.extend_from_slice(b"\"\r\nContent-Type: ");
            h.extend_from_slice(p.media_type.as_bytes());
        }
        (h, p.data.as_slice())
    }).collect();
    let mut n = 0u64;
    let b = loop {
        let b = format!("fortis-form-{n}");
        let d = format!("--{b}");
        if !heads.iter().any(|(h, data)| find(h, d.as_bytes(), 0).is_some() || find(data, d.as_bytes(), 0).is_some()) { break b; }
        n += 1;
    };
    let mut body = vec![];
    for (h, data) in &heads {
        body.extend_from_slice(format!("--{b}\r\n").as_bytes());
        body.extend_from_slice(h);
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), body)
}
