//! The JSON wire rules of the HTTP kit (Platform 4.5; v0.3 R7, X-903, X-904), implemented once for the VM and native
//! code. The wire format is the canonical text of LR 6.10 with Platform 4.5's departures, which live here: an integer
//! beyond the IEEE-safe range is a string of its canonical text, and `Bytes` are base64url without padding (each
//! backend writes an enum variant with a payload as `{"kind": ...}` in its own encoder). The request side splits a
//! body into its top-level members and assigns them to the handler's body-bound parameters (Platform 4.1), and a body
//! that does not decode is an RFC 9457 problem. The Python peer is `interpreter/jsonwire.py`; the case tables in
//! `tests/cases/json/` drive both.

/// The largest IEEE-safe integer, 2^53 - 1: a wire integer beyond ±SAFE is a string (Platform 4.5).
pub const SAFE: i128 = (1 << 53) - 1;

/// A decoding failure: its code (`codec.invalid`, `codec.unknown_field`) and a detail for the program's own failure.
#[derive(Clone, Debug, PartialEq)]
pub struct Invalid {
    pub code: &'static str,
    pub detail: String,
}

fn bad<T>(detail: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid { code: "codec.invalid", detail: detail.into() })
}

/// RFC 8259's number grammar, which every backend's JSON reader shares (D-1805): an optional minus, a zero or a digit
/// run without a leading zero, an optional fraction with digits, an optional exponent. `01`, `+1`, `1.`, `.5` and `1e`
/// are malformed input, `codec.invalid` (Platform 4.5; tests/cases/json/numbers.json). The interpreter's
/// `codec.number_ok`.
pub fn number_ok(t: &str) -> bool {
    let b = t.as_bytes();
    let mut i = 0;
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(c) if c.is_ascii_digit() => {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    i == b.len()
}

/// A text a codec diagnostic names, quoted as the canonical text writes a string (LR 6.10): in double quotes, with
/// `"`, `\`, the named control escapes and `\u00XX` for the other controls. One quoting for every codec and wire
/// diagnostic on every backend, so a failure's whole payload agrees (D-2004): the interpreter's `codec.quoted`.
pub fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The wire text of an integer: a number within the safe range, else a string of its canonical text.
pub fn int_text(n: i128) -> String {
    if (-SAFE..=SAFE).contains(&n) {
        n.to_string()
    } else {
        format!("\"{n}\"")
    }
}

/// Whether an integer type of range [lo, hi] (None: unbounded) reaches beyond the safe range, so its wire form may
/// be a string.
pub fn is_wide(lo: Option<i128>, hi: Option<i128>) -> bool {
    lo.map_or(true, |l| l < -SAFE) || hi.map_or(true, |h| h > SAFE)
}

/// A wire integer written as a JSON number (None: beyond i128): within the safe range only.
pub fn int_from_number(n: Option<i128>, shown: &str) -> Result<i128, Invalid> {
    match n {
        Some(n) if (-SAFE..=SAFE).contains(&n) => Ok(n),
        _ => bad(format!("{} is beyond the IEEE-safe range, so it is written as a string", integer_text(shown))),
    }
}

/// The value of an integer as its input spelled it, in canonical text: no `+`, no leading zeros, `0` unsigned
/// (`-00170` is `-170`). A diagnostic names the value the input holds, as the interpreter formats the integer it
/// parsed, so an integer beyond `i128` reads the same on every backend (6.10; D-2004, D-2057).
pub fn integer_text(shown: &str) -> String {
    let (negative, body) = match shown.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, shown.strip_prefix('+').unwrap_or(shown)),
    };
    let digits = body.trim_start_matches('0');
    match (digits.is_empty(), negative) {
        (true, _) => "0".to_string(),
        (false, true) => format!("-{digits}"),
        (false, false) => digits.to_string(),
    }
}

/// A wire integer written as a JSON string: canonical integer text beyond the safe range, for a wide type only.
pub fn int_from_string(s: &str, wide: bool) -> Result<i128, Invalid> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let canonical = wide && !body.is_empty() && body.chars().all(|c| c.is_ascii_digit()) && (body == "0" || !body.starts_with('0')) && s != "-0";
    match (canonical, s.parse::<i128>()) {
        (true, Ok(n)) if !(-SAFE..=SAFE).contains(&n) => Ok(n),
        _ => bad(format!("{} is not an integer beyond the IEEE-safe range", quoted(s))),
    }
}

const URL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url (RFC 4648 section 5) without padding.
pub fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..=chunk.len() {
            out.push(URL[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// The bytes of base64url text without padding, or None for any other text (padding, another alphabet, a length
/// that is 1 modulo 4, or non-zero bits after the last byte).
pub fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut vals = Vec::with_capacity(text.len());
    for c in text.bytes() {
        vals.push(URL.iter().position(|&u| u == c)? as u32);
    }
    let mut out = Vec::new();
    for chunk in vals.chunks(4) {
        let mut n = 0u32;
        for (i, v) in chunk.iter().enumerate() {
            n |= v << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    // one text per value: bits after the last byte must be zero, so the text re-encodes to itself
    if base64url_encode(&out) != text {
        return None;
    }
    Some(out)
}

// ---- request bodies (Platform 4.1, 4.5) ------------------------------------------------------------------------------

fn skip_ws(s: &[char], mut i: usize) -> usize {
    while i < s.len() && matches!(s[i], ' ' | '\t' | '\r' | '\n') {
        i += 1;
    }
    i
}

/// The index after the JSON string that starts at s[i], with its unescaped text.
fn string(s: &[char], mut i: usize) -> Result<(usize, String), Invalid> {
    if s.get(i) != Some(&'"') {
        return bad(format!("expected a string at {i}"));
    }
    i += 1;
    let mut out = String::new();
    while i < s.len() {
        let c = s[i];
        if c == '"' {
            return Ok((i + 1, out));
        }
        if c == '\\' {
            let e = s.get(i + 1).copied();
            match e {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('b') => out.push('\u{8}'),
                Some('f') => out.push('\u{c}'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    // exactly four hexadecimal digits (from_str_radix alone also takes a sign)
                    let hex = |at: usize| -> Option<u32> {
                        let h = s.get(at..at + 4)?;
                        h.iter().all(char::is_ascii_hexdigit).then(|| u32::from_str_radix(&h.iter().collect::<String>(), 16).ok())?
                    };
                    let mut cp = match hex(i + 2) {
                        Some(cp) => cp,
                        None => return bad("bad \\u escape"),
                    };
                    i += 6;
                    // a high surrogate pairs only with a low one; any other surrogate is no scalar (X-951)
                    if (0xD800..0xDC00).contains(&cp) && s.get(i) == Some(&'\\') && s.get(i + 1) == Some(&'u') {
                        if let Some(lo) = hex(i + 2).filter(|lo| (0xDC00..0xE000).contains(lo)) {
                            cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                            i += 6;
                        }
                    }
                    match char::from_u32(cp) {
                        Some(ch) => out.push(ch),
                        None => return bad("bad \\u escape"),
                    }
                    continue;
                }
                _ => return bad("bad escape"),
            }
            i += 2;
            continue;
        }
        if (c as u32) < 0x20 {
            return bad("control character in string");
        }
        out.push(c);
        i += 1;
    }
    bad("unterminated string")
}

/// How deep arrays and objects may nest in a JSON text every backend decodes: a body, a response, `fromJson`, a
/// token's claims (X-951, D-1162). A deeper text is `codec.invalid`, never a recursion as deep as the text.
pub const MAX_NESTING: usize = 128;

/// The index after the JSON value that starts at s[i] (whitespace skipped first); its syntax is checked when it is
/// decoded, except the nesting, whose depth is bounded here.
fn skip_value(s: &[char], i: usize, depth: usize) -> Result<usize, Invalid> {
    if depth > MAX_NESTING {
        return bad("nested more than 128 deep");
    }
    let mut i = skip_ws(s, i);
    let c = match s.get(i) {
        Some(c) => *c,
        None => return bad("unexpected end of input"),
    };
    if c == '"' {
        return Ok(string(s, i)?.0);
    }
    if c == '[' || c == '{' {
        let close = if c == '[' { ']' } else { '}' };
        i = skip_ws(s, i + 1);
        if s.get(i) == Some(&close) {
            return Ok(i + 1);
        }
        loop {
            if c == '{' {
                i = string(s, skip_ws(s, i))?.0;
                i = skip_ws(s, i);
                if s.get(i) != Some(&':') {
                    return bad(format!("expected ':' at {i}"));
                }
                i += 1;
            }
            i = skip_ws(s, skip_value(s, i, depth + 1)?);
            match s.get(i) {
                Some(',') => i += 1,
                Some(x) if *x == close => return Ok(i + 1),
                _ => return bad(format!("expected ',' or '{close}' at {i}")),
            }
        }
    }
    let mut j = i;
    while j < s.len() && (s[j].is_alphanumeric() || matches!(s[j], '+' | '-' | '.')) {
        j += 1;
    }
    if j == i {
        return bad(format!("unexpected {} at {i}", quoted(&c.to_string())));
    }
    Ok(j)
}

/// The text of a JSON string that is the whole of `text` (whitespace around it allowed), unescaped; None otherwise
/// (the token verifiers read claims with it, v0.3 R19).
pub fn string_value(text: &str) -> Option<String> {
    let s: Vec<char> = text.chars().collect();
    let start = skip_ws(&s, 0);
    let (end, out) = string(&s, start).ok()?;
    (skip_ws(&s, end) == s.len()).then_some(out)
}

/// The members of a JSON object, each key with its value's text as written; `codec.invalid` for text that is not one
/// object, or that names a key twice.
pub fn split_object(text: &str) -> Result<Vec<(String, String)>, Invalid> {
    let s: Vec<char> = text.chars().collect();
    let mut i = skip_ws(&s, 0);
    if s.get(i) != Some(&'{') {
        return bad("a request body is a JSON object");
    }
    let mut out: Vec<(String, String)> = Vec::new();
    i = skip_ws(&s, i + 1);
    if s.get(i) == Some(&'}') {
        if skip_ws(&s, i + 1) != s.len() {
            return bad("trailing characters after the value");
        }
        return Ok(out);
    }
    loop {
        let (end, key) = string(&s, skip_ws(&s, i))?;
        if out.iter().any(|(k, _)| *k == key) {
            return bad(format!("duplicate field {}", quoted(&key)));
        }
        i = skip_ws(&s, end);
        if s.get(i) != Some(&':') {
            return bad(format!("expected ':' at {i}"));
        }
        let vstart = skip_ws(&s, i + 1);
        let vend = skip_value(&s, vstart, 0)?;
        out.push((key, s[vstart..vend].iter().collect()));
        i = skip_ws(&s, vend);
        match s.get(i) {
            Some(',') => i += 1,
            Some('}') => {
                if skip_ws(&s, i + 1) != s.len() {
                    return bad("trailing characters after the value");
                }
                return Ok(out);
            }
            _ => return bad(format!("expected ',' or '}}' at {i}")),
        }
    }
}

/// One body-bound parameter: its name, whether it is optional, and whether it takes the whole body (a handler's one
/// body-bound parameter of a class type).
pub struct BodyParam {
    pub name: String,
    pub optional: bool,
    pub whole: bool,
}

/// The text of each body-bound parameter's value, None for an absent optional one (Platform 4.1, 4.5). An empty body
/// is the empty object. `codec.unknown_field` for a member no parameter names; `codec.invalid` for a missing required
/// parameter or a body that is not one JSON object.
pub fn bind_body(text: &str, params: &[BodyParam]) -> Result<Vec<(String, Option<String>)>, Invalid> {
    if params.len() == 1 && params[0].whole {
        if text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
            return bad(format!("missing field {}", quoted(&params[0].name)));
        }
        return Ok(vec![(params[0].name.clone(), Some(text.to_string()))]);
    }
    let blank = text.trim_matches([' ', '\t', '\r', '\n']).is_empty();
    let members = split_object(if blank { "{}" } else { text })?;
    for (key, _) in &members {
        if !params.iter().any(|p| p.name == *key) {
            return Err(Invalid { code: "codec.unknown_field", detail: key.clone() });
        }
    }
    let mut out = Vec::new();
    for p in params {
        match members.iter().find(|(k, _)| *k == p.name) {
            Some((_, v)) => out.push((p.name.clone(), Some(v.clone()))),
            None if p.optional => out.push((p.name.clone(), None)),
            None => return bad(format!("missing field {}", quoted(&p.name))),
        }
    }
    Ok(out)
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The title of a status in a problem.
pub fn title(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// An RFC 9457 problem body (`application/problem+json`): status, title, the failure's code, the request ID and the
/// parameter a decoding failure concerns; never a value from the request or a failure's payload (X-887).
pub fn problem(status: u16, code: &str, request_id: &str, parameter: Option<&str>) -> String {
    let mut parts = vec![
        "\"type\":\"about:blank\"".to_string(),
        format!("\"title\":{}", quote(title(status))),
        format!("\"status\":{status}"),
        format!("\"code\":{}", quote(code)),
        format!("\"requestId\":{}", quote(request_id)),
    ];
    if let Some(p) = parameter {
        parts.push(format!("\"parameter\":{}", quote(p)));
    }
    format!("{{{}}}", parts.join(","))
}
