//! API authentication (Platform 8.1, 8.2; v0.3 R19; X-887, X-926 to X-929): the token and key checks the VM and
//! native code share, as `interpreter/auth.py` implements them for the interpreter; the case table
//! tests/cases/auth/tokens.json is the arbiter. Signatures are verified by `ring` (HMAC-SHA-2, RSA PKCS #1 v1.5 and
//! PSS, ECDSA P-256, Ed25519), which only a runtime built with the `tokens` feature links: the VM's toolchain, and
//! native code for a program that imports `fortis.http` (X-930, X-926). The key and token parsing is our own, the
//! same rules as the Python peer, so both name the same failure for the same input.
//!
//! No failure carries a value: each is one of a fixed set of codes, so neither a key nor a token reaches a record.

use crate::json;

/// The algorithms a verifier may name (RFC 7518, RFC 8037).
pub const ALGORITHMS: [&str; 7] = ["HS256", "HS384", "HS512", "RS256", "PS256", "ES256", "EdDSA"];
/// Seconds of clock skew allowed on `exp` and `nbf` (X-887).
pub const LEEWAY: i128 = 60;
/// Bytes of a compact token; a longer one is malformed.
pub const MAX_TOKEN: usize = 8192;

/// A verification key that suits its algorithm.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Hmac(&'static str, Vec<u8>),
    /// RSA modulus and exponent, big-endian without leading zeros; `pss` for PS256
    Rsa { n: Vec<u8>, e: Vec<u8>, pss: bool },
    /// an uncompressed P-256 point (0x04, x, y)
    Ec(Vec<u8>),
    Ed25519(Vec<u8>),
}

fn hmac_len(algorithm: &str) -> Option<usize> {
    match algorithm {
        "HS256" => Some(32),
        "HS384" => Some(48),
        "HS512" => Some(64),
        _ => None,
    }
}

// ---- PEM and DER ------------------------------------------------------------------------------------------------------

const STD: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, canonical (it re-encodes to itself), else None.
pub(crate) fn base64_std(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let pad = bytes.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 {
        return None;
    }
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        let mut used = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' { 0 } else { STD.iter().position(|&u| u == c)? as u32 };
            if c != b'=' {
                used += 1;
            }
            n |= v << (18 - 6 * i);
        }
        let b = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&b[..used.max(1) - 1]);
    }
    // one text per value: '=' only at the end, and no stray bits
    if bytes[..bytes.len() - pad].contains(&b'=') || encode_std(&out) != text {
        return None;
    }
    Some(out)
}

fn encode_std(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(STD[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The DER of a PEM `PUBLIC KEY` block (RFC 7468).
fn pem_public_key(text: &str) -> Option<Vec<u8>> {
    let lines: Vec<&str> = text.trim().lines().map(str::trim).collect();
    if lines.len() < 3 || lines[0] != "-----BEGIN PUBLIC KEY-----" || lines[lines.len() - 1] != "-----END PUBLIC KEY-----" {
        return None;
    }
    let body: String = lines[1..lines.len() - 1].concat();
    base64_std(&body)
}

/// (tag, contents, next index) of the DER element at `at`: definite, minimal lengths.
fn der_read(data: &[u8], at: usize) -> Option<(u8, &[u8], usize)> {
    let tag = *data.get(at)?;
    let first = *data.get(at + 1)?;
    let mut at = at + 2;
    let n = if first < 0x80 {
        first as usize
    } else {
        let k = (first & 0x7f) as usize;
        if k == 0 || k > 4 || at + k > data.len() || data[at] == 0 {
            return None;
        }
        let n = data[at..at + k].iter().fold(0usize, |a, &b| a << 8 | b as usize);
        if n < 0x80 {
            return None;
        }
        at += k;
        n
    };
    if at + n > data.len() {
        return None;
    }
    Some((tag, &data[at..at + n], at + n))
}

/// The elements of the one DER SEQUENCE that is the whole of `data`.
fn der_sequence(data: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let (tag, inner, end) = der_read(data, 0)?;
    if tag != 0x30 || end != data.len() {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < inner.len() {
        let (t, c, next) = der_read(inner, at)?;
        out.push((t, c));
        at = next;
    }
    Some(out)
}

/// A positive, minimally encoded DER INTEGER, without its sign byte.
fn der_uint(c: &[u8]) -> Option<&[u8]> {
    if c.is_empty() || c[0] & 0x80 != 0 || (c.len() > 1 && c[0] == 0 && c[1] & 0x80 == 0) {
        return None;
    }
    Some(if c[0] == 0 { &c[1..] } else { c })
}

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];

/// (algorithm OID, parameters OID, key bits) of a SubjectPublicKeyInfo.
fn spki(der: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>, Vec<u8>)> {
    let top = der_sequence(der)?;
    if top.len() != 2 || top[0].0 != 0x30 || top[1].0 != 0x03 {
        return None;
    }
    let mut wrapped = vec![0x30];
    wrapped.extend(der_len(top[0].1.len()));
    wrapped.extend_from_slice(top[0].1);
    let alg = der_sequence(&wrapped)?;
    if alg.is_empty() || alg.len() > 2 || alg[0].0 != 0x06 {
        return None;
    }
    let params = match alg.get(1) {
        None => None,
        Some((0x06, oid)) => Some(oid.to_vec()),
        Some((0x05, c)) if c.is_empty() => None,
        _ => return None,
    };
    let bits = top[1].1;
    if bits.first() != Some(&0) {
        return None;
    }
    Some((alg[0].1.to_vec(), params, bits[1..].to_vec()))
}

fn der_len(n: usize) -> Vec<u8> {
    if n < 0x80 {
        return vec![n as u8];
    }
    let b: Vec<u8> = n.to_be_bytes().iter().copied().skip_while(|&x| x == 0).collect();
    let mut out = vec![0x80 | b.len() as u8];
    out.extend(b);
    out
}

fn bit_len(be: &[u8]) -> usize {
    match be.first() {
        None => 0,
        Some(&b) => (be.len() - 1) * 8 + (8 - b.leading_zeros() as usize),
    }
}

/// The verification key `key` names for `algorithm`, or None when it does not suit it.
pub fn parse_key(algorithm: &str, key: &str) -> Option<Key> {
    if let Some(need) = hmac_len(algorithm) {
        let raw = key.as_bytes().to_vec();
        let name = ALGORITHMS.iter().find(|a| **a == algorithm)?;
        return (raw.len() >= need).then_some(Key::Hmac(name, raw));
    }
    let (oid, params, bits) = spki(&pem_public_key(key)?)?;
    match algorithm {
        "RS256" | "PS256" => {
            if oid != OID_RSA || params.is_some() {
                return None;
            }
            let rsa = der_sequence(&bits)?;
            if rsa.len() != 2 || rsa[0].0 != 0x02 || rsa[1].0 != 0x02 {
                return None;
            }
            let (n, e) = (der_uint(rsa[0].1)?, der_uint(rsa[1].1)?);
            // ring's rule: at least 2048 bits counted in whole bytes, at most 8192, odd; e odd in [3, 2^33 - 1]
            if n.len() * 8 < 2048 || bit_len(n) > 8192 || n[n.len() - 1] & 1 == 0 {
                return None;
            }
            if e.len() > 5 {
                return None;
            }
            let ev = e.iter().fold(0u64, |a, &b| a << 8 | b as u64);
            if ev < 3 || ev & 1 == 0 || ev >= 1 << 33 {
                return None;
            }
            Some(Key::Rsa { n: n.to_vec(), e: e.to_vec(), pss: algorithm == "PS256" })
        }
        "ES256" => (oid == OID_EC && params.as_deref() == Some(OID_P256) && bits.len() == 65 && bits[0] == 4).then_some(Key::Ec(bits)),
        "EdDSA" => (oid == OID_ED25519 && params.is_none() && bits.len() == 32).then_some(Key::Ed25519(bits)),
        _ => None,
    }
}

/// None when `key` suits `algorithm`, else the failure code (never the key's text).
pub fn check_key(algorithm: &str, key: &str) -> Option<&'static str> {
    if !ALGORITHMS.contains(&algorithm) {
        return Some("auth.algorithm");
    }
    if parse_key(algorithm, key).is_some() {
        None
    } else {
        Some("auth.key")
    }
}

// ---- signatures (ring) ------------------------------------------------------------------------------------------------

/// How a backend verifies a signature: `auth_ring::verify_signature`, which fortis-runtime compiles with its `tokens`
/// feature and fortis-vm compiles itself (X-926).
pub type Signatures = fn(&Key, &[u8], &[u8]) -> bool;

#[cfg(feature = "tokens")]
pub use crate::auth_ring::verify_signature;

/// `verify_with` on ring's signatures.
#[cfg(feature = "tokens")]
pub fn verify(token: &str, algorithm: &str, key: &str, issuer: Option<&str>, audience: Option<&str>, now: i128) -> Result<String, &'static str> {
    verify_with(verify_signature, token, algorithm, key, issuer, audience, now)
}

// ---- JSON objects, read strictly --------------------------------------------------------------------------------------

/// The members of a JSON object, each value as written; None for anything else or a key named twice.
pub(crate) fn object(raw: &[u8]) -> Option<Vec<(String, String)>> {
    let text = std::str::from_utf8(raw).ok()?;
    let members = json::split_object(text).ok()?;
    // every value must be JSON: a number, a string, true, false, null, an array or an object
    for (_, v) in &members {
        if !value_ok(v) {
            return None;
        }
    }
    Some(members)
}

fn value_ok(v: &str) -> bool {
    let t = v.trim();
    if t.starts_with('"') {
        return json::string_value(t).is_some();
    }
    if t.starts_with('{') {
        return object(t.as_bytes()).is_some();
    }
    if t.starts_with('[') {
        return array(t).is_some();
    }
    matches!(t, "true" | "false" | "null") || json::number_ok(t)
}

/// The elements of a JSON array, each as written.
pub(crate) fn array(t: &str) -> Option<Vec<String>> {
    let wrapped = format!("{{\"a\":{t}}}");
    let members = json::split_object(&wrapped).ok()?;
    let inner = members.into_iter().next()?.1;
    let inner = inner.trim();
    let body = inner.strip_prefix('[')?.strip_suffix(']')?;
    if body.trim().is_empty() {
        return Some(vec![]);
    }
    // split the elements by wrapping each position into an object of numbered keys
    let mut out = Vec::new();
    let chars: Vec<char> = body.chars().collect();
    let (mut depth, mut start, mut in_str, mut esc) = (0i32, 0usize, false, false);
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(chars[start..i].iter().collect::<String>().trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(chars[start..].iter().collect::<String>().trim().to_string());
    if out.iter().any(|e| e.is_empty() || !value_ok(e)) {
        return None;
    }
    Some(out)
}

pub(crate) fn get<'a>(members: &'a [(String, String)], name: &str) -> Option<&'a str> {
    members.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim())
}

/// An integer NumericDate (RFC 7519 2): a fraction or an exponent is refused.
pub(crate) fn numeric_date(v: &str) -> Option<i128> {
    let digits = v.strip_prefix('-').unwrap_or(v);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0')) || digits.len() > 30 {
        return None;
    }
    v.parse().ok()
}

// ---- tokens -------------------------------------------------------------------------------------------------------

/// The payload's JSON text, or the failure code; checked in the fixed order the Python peer uses: the key, the
/// shape, the header, the algorithm, the signature, then the claims. `now` is whole seconds since the epoch.
pub fn verify_with(signatures: Signatures, token: &str, algorithm: &str, key: &str, issuer: Option<&str>, audience: Option<&str>, now: i128) -> Result<String, &'static str> {
    let verify_signature = signatures;
    let key = parse_key(algorithm, key).ok_or("auth.key")?;
    if token.len() > MAX_TOKEN {
        return Err("auth.malformed");
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0].is_empty() || parts[1].is_empty() {
        return Err("auth.malformed");
    }
    let raw: Vec<Vec<u8>> = parts.iter().map(|p| json::base64url_decode(p)).collect::<Option<_>>().ok_or("auth.malformed")?;
    let header = object(&raw[0]).ok_or("auth.malformed")?;
    match get(&header, "alg").and_then(json::string_value) {
        Some(alg) if alg == algorithm => {}
        _ => return Err("auth.algorithm"),
    }
    if get(&header, "crit").is_some() {
        return Err("auth.malformed");
    }
    let input = format!("{}.{}", parts[0], parts[1]);
    if !verify_signature(&key, input.as_bytes(), &raw[2]) {
        return Err("auth.signature");
    }
    let claims = object(&raw[1]).ok_or("auth.malformed")?;
    let exp = numeric_date(get(&claims, "exp").ok_or("auth.claims")?).ok_or("auth.claims")?;
    if now >= exp + LEEWAY {
        return Err("auth.expired");
    }
    if let Some(v) = get(&claims, "nbf") {
        let nbf = numeric_date(v).ok_or("auth.claims")?;
        if now < nbf - LEEWAY {
            return Err("auth.not_yet_valid");
        }
    }
    if let Some(iss) = issuer {
        if get(&claims, "iss").and_then(json::string_value).as_deref() != Some(iss) {
            return Err("auth.issuer");
        }
    }
    if let Some(aud) = audience {
        let ok = match get(&claims, "aud") {
            Some(v) if v.starts_with('"') => json::string_value(v).as_deref() == Some(aud),
            Some(v) if v.starts_with('[') => array(v).unwrap_or_default().iter().any(|e| json::string_value(e).as_deref() == Some(aud)),
            _ => false,
        };
        if !ok {
            return Err("auth.audience");
        }
    }
    String::from_utf8(raw[1].clone()).map_err(|_| "auth.malformed")
}

// ---- tokens from an issuer (design-auth 0.3; X-1417) --------------------------------------------------------------

/// The largest token any issuer check reads: an ID token (design-auth 0.3).
pub const MAX_ISSUED_TOKEN: usize = 16384;
/// `typ` of an access token, in any case (RFC 9068 2.1).
pub const TYPES: [&str; 3] = ["jwt", "at+jwt", "application/at+jwt"];
/// Header members by which a token would name where its key comes from: a token from an issuer names none.
pub const KEY_LOCATORS: [&str; 5] = ["crit", "jku", "jwk", "x5u", "x5c"];

/// The key a token's header names in the issuer's set: its `kid` (None without one) and its `alg`.
pub type Lookup<'a> = &'a dyn Fn(Option<&str>, &str) -> Option<Key>;

/// The payload's JSON text of a token from an issuer, or the failure code (design-auth 0.3; X-1417;
/// `interpreter/auth.py` `verify_issued`), checked in this order: the shape (at most `max_size` bytes); the header:
/// `alg` among `algorithms` (never `none` or an HMAC algorithm), no `crit`, `jku`, `jwk`, `x5u` or `x5c`, a `typ`, when
/// present, among `types` in any case, a `kid`, when present, that is text; the key `lookup(kid, alg)` gives (None:
/// `auth.key_unknown`); the signature; `exp` (required) and `nbf` against `now` with LEEWAY seconds; `iss` equal to
/// `issuer` or one of `issuers_also`; `aud` naming `audience`.
#[allow(clippy::too_many_arguments)]
pub fn verify_issued(signatures: Signatures, token: &str, lookup: Lookup, issuer: &str, audience: &str, algorithms: &[String], now: i128, max_size: usize, types: &[&str], issuers_also: &[&str]) -> Result<String, &'static str> {
    if token.len() > max_size {
        return Err("auth.malformed");
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err("auth.malformed");
    }
    let raw: Vec<Vec<u8>> = parts.iter().map(|p| json::base64url_decode(p)).collect::<Option<_>>().ok_or("auth.malformed")?;
    if parts[0].is_empty() || parts[1].is_empty() {
        return Err("auth.malformed");
    }
    let header = object(&raw[0]).ok_or("auth.malformed")?;
    let alg = match get(&header, "alg").and_then(json::string_value) {
        Some(a) if algorithms.iter().any(|x| *x == a) && hmac_len(&a).is_none() && ALGORITHMS.contains(&a.as_str()) => a,
        _ => return Err("auth.algorithm"),
    };
    if KEY_LOCATORS.iter().any(|k| get(&header, k).is_some()) {
        return Err("auth.malformed");
    }
    if let Some(v) = get(&header, "typ") {
        match json::string_value(v) {
            Some(t) if v.starts_with('"') && types.contains(&t.to_lowercase().as_str()) => {}
            _ => return Err("auth.malformed"),
        }
    }
    let kid = match get(&header, "kid") {
        None => None,
        Some(v) if v.starts_with('"') => Some(json::string_value(v).ok_or("auth.malformed")?),
        Some(_) => return Err("auth.malformed"),
    };
    let key = lookup(kid.as_deref(), &alg).ok_or("auth.key_unknown")?;
    let input = format!("{}.{}", parts[0], parts[1]);
    if !signatures(&key, input.as_bytes(), &raw[2]) {
        return Err("auth.signature");
    }
    let claims = object(&raw[1]).ok_or("auth.malformed")?;
    let exp = numeric_date(get(&claims, "exp").ok_or("auth.claims")?).ok_or("auth.claims")?;
    if now >= exp + LEEWAY {
        return Err("auth.expired");
    }
    if let Some(v) = get(&claims, "nbf") {
        let nbf = numeric_date(v).ok_or("auth.claims")?;
        if now < nbf - LEEWAY {
            return Err("auth.not_yet_valid");
        }
    }
    let iss = get(&claims, "iss").filter(|v| v.starts_with('"')).and_then(json::string_value);
    if !iss.as_deref().is_some_and(|i| i == issuer || issuers_also.contains(&i)) {
        return Err("auth.issuer");
    }
    let named = match get(&claims, "aud") {
        Some(v) if v.starts_with('"') => json::string_value(v).as_deref() == Some(audience),
        Some(v) if v.starts_with('[') => array(v).unwrap_or_default().iter().any(|e| e.starts_with('"') && json::string_value(e).as_deref() == Some(audience)),
        _ => false,
    };
    if !named {
        return Err("auth.audience");
    }
    String::from_utf8(raw[1].clone()).map_err(|_| "auth.malformed")
}

/// One claim of a verified payload, by kind.
#[derive(Clone, Debug, PartialEq)]
pub enum Claim {
    Text(String),
    Integer(i64),
    Flag(bool),
}

/// The claim `name` when it is of `kind` ("text", "integer" or "flag"), else None.
pub fn claim(payload: &str, name: &str, kind: &str) -> Option<Claim> {
    let members = object(payload.as_bytes())?;
    let v = get(&members, name)?;
    match kind {
        "text" if v.starts_with('"') => json::string_value(v).map(Claim::Text),
        "integer" => numeric_date(v).and_then(|n| i64::try_from(n).ok()).map(Claim::Integer),
        "flag" => match v {
            "true" => Some(Claim::Flag(true)),
            "false" => Some(Claim::Flag(false)),
            _ => None,
        },
        _ => None,
    }
}

/// The strings of a JSON array of strings as written, each decoded; None for anything else.
fn texts_of(v: &str) -> Option<Vec<String>> {
    if !v.starts_with('[') {
        return None;
    }
    array(v)?.iter().map(|e| if e.starts_with('"') { json::string_value(e) } else { None }).collect()
}

/// The strings of the claim `name` of a verified payload when it is an array of strings, each as it is; else empty,
/// so a rule that looks for a role fails closed (X-1417; `interpreter/auth.py` `claim_texts`).
pub fn claim_texts(payload: &str, name: &str) -> Vec<String> {
    object(payload.as_bytes()).and_then(|members| get(&members, name).and_then(texts_of)).unwrap_or_default()
}

/// A verified payload's scopes (RFC 8693 4.2; X-1417; `interpreter/auth.py` `claim_scopes`): its `scope` claim, then
/// its `scp` claim, each a string split on spaces, empty pieces dropped, or an array of strings taken as it is; a
/// claim of any other form gives none.
pub fn claim_scopes(payload: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(members) = object(payload.as_bytes()) else {
        return out;
    };
    for name in ["scope", "scp"] {
        let Some(v) = get(&members, name) else {
            continue;
        };
        if v.starts_with('"') {
            if let Some(text) = json::string_value(v) {
                out.extend(text.split(' ').filter(|s| !s.is_empty()).map(str::to_string));
            }
        } else if let Some(items) = texts_of(v) {
            out.extend(items);
        }
    }
    out
}

/// The token of an `Authorization: Bearer <token>` header (RFC 6750 2.1; the scheme in any case).
pub fn bearer(authorization: Option<&str>) -> Option<&str> {
    let (scheme, token) = authorization?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return None;
    }
    let body = token.trim_end_matches('=');
    if body.is_empty() || !body.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~+/".contains(&c)) {
        return None;
    }
    Some(token)
}

/// Whether an API key or bearer token equals the configured one, in time that does not depend on where they differ.
pub fn same_key(presented: &str, key: &str) -> bool {
    let (a, b) = (presented.as_bytes(), key.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u64;
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as u64;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_base64_is_canonical() {
        assert_eq!(base64_std("TWFu").as_deref(), Some(&b"Man"[..]));
        assert_eq!(base64_std("TWE=").as_deref(), Some(&b"Ma"[..]));
        assert_eq!(base64_std("TQ==").as_deref(), Some(&b"M"[..]));
        assert_eq!(base64_std("TR=="), None);
        assert_eq!(base64_std("T==="), None);
        assert_eq!(base64_std("TQ=A"), None);
    }

    #[test]
    fn numbers_follow_rfc_8259() {
        for ok in ["0", "-1", "12", "1.5", "1e9", "-0.0E+2"] {
            assert!(json::number_ok(ok), "{ok}");
        }
        for bad in ["01", "+1", "1.", ".5", "1e", "NaN", "Infinity", "0x10"] {
            assert!(!json::number_ok(bad), "{bad}");
        }
    }

    #[test]
    fn same_key_needs_every_byte() {
        assert!(same_key("abc", "abc"));
        assert!(!same_key("abc", "abd"));
        assert!(!same_key("ab", "abc"));
        assert!(!same_key("", "a"));
    }
}
