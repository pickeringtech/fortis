//! OpenID Connect issuers for `fortis.security.issuers` (Platform 8.2; design-auth 0.2, 0.3; X-1417): discovery, the
//! issuer's key set, its freshness and rotation, and the tokens checked against it, for the VM and native code, as
//! `interpreter/issuers.py` implements them for the interpreter. The case tables tests/cases/auth/discovery.json,
//! jwks.json, rotation.json and the `issued` rows of tokens.json are the arbiter. Only a runtime built with the `tokens`
//! feature has this module; reaching an issuer (`create`) needs the `http` feature's client as well.
//!
//! - `url_ok(url, query)` is the rule for an issuer's URL (no query) and its endpoints (a query allowed).
//! - `metadata(url, status, body)` reads the discovery document (OpenID Connect Discovery 1.0, 4).
//! - `key_set(status, cache_control, body)` reads a JWK set (RFC 7517, 7518); a key that is not usable is skipped.
//! - `Issuer` holds an issuer's metadata and key set; `refresh(token)` brings the set up to date for a token, and
//!   `verify` checks a token against the set it holds (`auth::verify_issued`).
//!
//! No failure or record carries a token, a key or a claim: each is one of a fixed set of codes. The key set's times are
//! the host's monotonic clock; a token's times are the application's clock, as for every token the host checks.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::auth::{self, array, get, object, Key, Signatures};
use crate::client;
use crate::json;

/// An issuer's identifier: `SignIn.issuer` is `String<scalars: 1..255>`.
pub const URL_MAX: usize = 255;
/// An endpoint the metadata names.
pub const ENDPOINT_MAX: usize = 2048;
/// Each exchange with an issuer, or the client's own shorter timeout.
pub const FETCH_TIMEOUT_NS: i128 = 10_000_000_000;
/// Bytes read of a discovery document or a key set.
pub const FETCH_MAX_BODY: u64 = 1 << 20;
/// Keys in a set.
pub const MAX_KEYS: usize = 64;
/// Seconds a fetched set is fresh: at least, at most, and without `Cache-Control: max-age`.
pub const MIN_LIFETIME: i64 = 300;
pub const MAX_LIFETIME: i64 = 86_400;
pub const DEFAULT_LIFETIME: i64 = 3_600;
/// A `kid` a fetch did not find is not fetched for again in this many seconds.
pub const UNKNOWN_KID_COOLDOWN: f64 = 300.0;
/// Fetches for unknown `kid`s are at least this many seconds apart (D-3145).
pub const UNKNOWN_KID_BACKOFF: f64 = 30.0;
/// `kid`s remembered as not found, the oldest forgotten first.
pub const MISSING_MAX: usize = 64;
/// A failed fetch is tried again no sooner than this.
pub const RETRY_AFTER_FAILURE: f64 = 60.0;
/// A set this long past its expiry is not used: `auth.keys_unavailable`.
pub const GRACE: f64 = 86_400.0;
pub const LOOPBACK: [&str; 3] = ["127.0.0.1", "[::1]", "localhost"];
pub const WELL_KNOWN: &str = "/.well-known/openid-configuration";
/// Google's issuer, whose ID tokens may also name `accounts.google.com` (design-auth 1.6 item 15).
pub const GOOGLE: &str = "https://accounts.google.com";
pub const ASYMMETRIC: [&str; 4] = ["RS256", "PS256", "ES256", "EdDSA"];
pub const DISCOVERY: &str = "auth.discovery";
pub const KEYS: &str = "auth.keys";
pub const KEY_UNKNOWN: &str = "auth.key_unknown";
pub const UNAVAILABLE: &str = "auth.keys_unavailable";
/// The message of the record a key set that could not be fetched again writes.
pub const NOT_REFRESHED: &str = "issuer keys not refreshed";

// ---- URLs ---------------------------------------------------------------------------------------------------------

fn host_ok(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !inner.is_empty() && inner.bytes().all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.');
    }
    !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

fn port_ok(port: &str) -> bool {
    let b = port.as_bytes();
    !b.is_empty() && b.len() <= 5 && b[0] != b'0' && b.iter().all(u8::is_ascii_digit) && port.parse::<u32>().is_ok_and(|p| p <= 65535)
}

/// (scheme, host in lower case, path, query) of an absolute `http` or `https` URL of visible ASCII with no fragment and
/// no user information, its host a name, an IPv4 address or a bracketed IPv6 address with an optional port; else None.
pub fn split_url(url: &str) -> Option<(String, String, String, Option<String>)> {
    if url.is_empty() || !url.bytes().all(|c| (0x21..=0x7e).contains(&c)) || url.contains('#') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let cut = [rest.find('/'), rest.find('?')].into_iter().flatten().min().unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(cut);
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let (host, after) = authority.split_at(close + 1);
        if after.is_empty() {
            (host, None)
        } else {
            (host, Some(after.strip_prefix(':')?))
        }
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if !host_ok(host) || port.is_some_and(|p| !port_ok(p)) {
        return None;
    }
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q.to_string())),
        None => (tail, None),
    };
    Some((scheme.to_string(), host.to_ascii_lowercase(), path.to_string(), query))
}

/// An issuer's URL (`query` false) or an endpoint's (`query` true): `https` with a host, or `http` on a loopback host
/// (127.0.0.1, [::1], localhost), so that a local issuer needs no certificate; at most 255 characters for an issuer,
/// 2048 for an endpoint.
pub fn url_ok(url: &str, query: bool) -> bool {
    let Some((scheme, host, _, q)) = split_url(url) else { return false };
    if url.chars().count() > if query { ENDPOINT_MAX } else { URL_MAX } {
        return false;
    }
    if q.is_some() && !query {
        return false;
    }
    scheme == "https" || LOOPBACK.contains(&host.as_str())
}

/// Where an issuer's metadata is (Discovery 4.1): its URL without a final `/`, then `/.well-known/...`.
pub fn discovery_url(url: &str) -> String {
    format!("{}{WELL_KNOWN}", url.strip_suffix('/').unwrap_or(url))
}

// ---- the metadata ---------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub issuer: String,
    pub jwks_uri: String,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub end_session_endpoint: Option<String>,
    pub id_token_algorithms: Option<Vec<String>>,
    pub code_challenge_methods: Option<Vec<String>>,
    pub token_auth_methods: Option<Vec<String>>,
    pub iss_parameter: bool,
}

/// A member's text when it is a JSON string.
fn text_of(v: &str) -> Option<String> {
    if v.starts_with('"') { json::string_value(v) } else { None }
}

/// A member's strings when it is a JSON array of strings.
fn strings_of(v: &str) -> Option<Vec<String>> {
    if !v.starts_with('[') {
        return None;
    }
    array(v)?.iter().map(|e| text_of(e)).collect()
}

/// The discovery document an issuer at `url` answered, or `auth.discovery`.
pub fn metadata(url: &str, status: u16, body: &str) -> Result<Metadata, &'static str> {
    let doc = if status == 200 { object(body.as_bytes()) } else { None }.ok_or(DISCOVERY)?;
    if get(&doc, "issuer").and_then(text_of).as_deref() != Some(url) {
        return Err(DISCOVERY);
    }
    let jwks_uri = get(&doc, "jwks_uri").and_then(text_of).filter(|u| url_ok(u, true)).ok_or(DISCOVERY)?;
    let mut got = Metadata { issuer: url.to_string(), jwks_uri, ..Metadata::default() };
    for member in ["authorization_endpoint", "token_endpoint"] {
        if let Some(v) = get(&doc, member) {
            let endpoint = text_of(v).filter(|u| url_ok(u, true)).ok_or(DISCOVERY)?;
            if member == "authorization_endpoint" {
                got.authorization_endpoint = Some(endpoint);
            } else {
                got.token_endpoint = Some(endpoint);
            }
        }
    }
    got.end_session_endpoint = get(&doc, "end_session_endpoint").and_then(text_of).filter(|u| url_ok(u, true));
    for member in ["id_token_signing_alg_values_supported", "code_challenge_methods_supported", "token_endpoint_auth_methods_supported"] {
        if let Some(v) = get(&doc, member) {
            let values = strings_of(v).ok_or(DISCOVERY)?;
            match member {
                "id_token_signing_alg_values_supported" => got.id_token_algorithms = Some(values),
                "code_challenge_methods_supported" => got.code_challenge_methods = Some(values),
                _ => got.token_auth_methods = Some(values),
            }
        }
    }
    if let Some(v) = get(&doc, "authorization_response_iss_parameter_supported") {
        got.iss_parameter = match v {
            "true" => true,
            "false" => false,
            _ => return Err(DISCOVERY),
        };
    }
    Ok(got)
}

// ---- the key set ----------------------------------------------------------------------------------------------------

/// A usable key's material: an RSA modulus and exponent (big-endian, no leading zero bytes), a P-256 point
/// (0x04, x, y), or an Ed25519 public key.
#[derive(Clone, Debug, PartialEq)]
pub enum Material {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    Ec(Vec<u8>),
    Okp(Vec<u8>),
}

/// A usable key of a set: its `kid` (or None), its `kty`, its `alg` (or None) and its material.
#[derive(Clone, Debug, PartialEq)]
pub struct Jwk {
    pub kid: Option<String>,
    pub kty: &'static str,
    pub alg: Option<String>,
    pub material: Material,
}

impl Jwk {
    /// Whether the key verifies `alg`: its kind is `alg`'s, and its own `alg`, when it names one, is `alg`.
    pub fn suits(&self, alg: &str) -> bool {
        let kind = match alg {
            "RS256" | "PS256" => "RSA",
            "ES256" => "EC",
            "EdDSA" => "OKP",
            _ => return false,
        };
        kind == self.kty && self.alg.as_deref().is_none_or(|a| a == alg)
    }

    /// The verification key for `alg`.
    pub fn key(&self, alg: &str) -> Key {
        match &self.material {
            Material::Rsa { n, e } => Key::Rsa { n: n.clone(), e: e.clone(), pss: alg == "PS256" },
            Material::Ec(point) => Key::Ec(point.clone()),
            Material::Okp(x) => Key::Ed25519(x.clone()),
        }
    }
}

fn b64(v: Option<&str>) -> Option<Vec<u8>> {
    json::base64url_decode(&text_of(v?)?)
}

fn stripped(b: &[u8]) -> Vec<u8> {
    b.iter().copied().skip_while(|&x| x == 0).collect()
}

fn bit_len(be: &[u8]) -> usize {
    match be.first() {
        None => 0,
        Some(&b) => (be.len() - 1) * 8 + (8 - b.leading_zeros() as usize),
    }
}

/// The key a JWK names when it is usable for verifying signatures (design-auth 0.2), else None.
pub fn usable(k: &[(String, String)]) -> Option<Jwk> {
    // `null` is a member's absence, as Python's `dict.get` reads it
    let present = |name: &str| get(k, name).filter(|v| *v != "null");
    let kid = match present("kid") {
        None => None,
        Some(v) => Some(text_of(v)?),
    };
    if let Some(v) = get(k, "use") {
        if text_of(v).as_deref() != Some("sig") {
            return None;
        }
    }
    if let Some(v) = get(k, "key_ops") {
        if !strings_of(v).is_some_and(|ops| ops.iter().any(|o| o == "verify")) {
            return None;
        }
    }
    let alg = match present("alg") {
        None => None,
        Some(v) => Some(text_of(v).filter(|a| ASYMMETRIC.contains(&a.as_str()))?),
    };
    let kty = get(k, "kty").and_then(text_of);
    let crv = get(k, "crv").and_then(text_of);
    let alg_is = |allowed: &[&str]| alg.as_deref().is_none_or(|a| allowed.contains(&a));
    match kty.as_deref() {
        Some("RSA") if alg_is(&["RS256", "PS256"]) => {
            let (n, e) = (stripped(&b64(get(k, "n"))?), stripped(&b64(get(k, "e"))?));
            // ring's rule, as for a PEM key: 2048 to 8192 bits counted in whole bytes, odd; e odd in [3, 2^33 - 1]
            if n.len() * 8 < 2048 || bit_len(&n) > 8192 || n.last().is_none_or(|b| b & 1 == 0) {
                return None;
            }
            if e.len() > 5 {
                return None;
            }
            let ev = e.iter().fold(0u64, |a, &b| a << 8 | b as u64);
            if ev < 3 || ev & 1 == 0 || ev >= 1 << 33 {
                return None;
            }
            Some(Jwk { kid, kty: "RSA", alg, material: Material::Rsa { n, e } })
        }
        Some("EC") if alg_is(&["ES256"]) && crv.as_deref() == Some("P-256") => {
            let (x, y) = (b64(get(k, "x"))?, b64(get(k, "y"))?);
            if x.len() != 32 || y.len() != 32 {
                return None;
            }
            let mut point = vec![4u8];
            point.extend(x);
            point.extend(y);
            Some(Jwk { kid, kty: "EC", alg, material: Material::Ec(point) })
        }
        Some("OKP") if alg_is(&["EdDSA"]) && crv.as_deref() == Some("Ed25519") => {
            let x = b64(get(k, "x"))?;
            (x.len() == 32).then_some(Jwk { kid, kty: "OKP", alg, material: Material::Okp(x) })
        }
        _ => None,
    }
}

/// Seconds a fetched set stays fresh: the first `max-age` of `Cache-Control`, within 5 minutes and 24 hours, else one
/// hour.
pub fn lifetime(cache_control: Option<&str>) -> i64 {
    for directive in cache_control.unwrap_or("").split(',') {
        let directive = directive.trim();
        let (name, value) = match directive.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (directive, None),
        };
        if name.trim().to_lowercase() == "max-age" {
            if let Some(value) = value {
                let value = value.trim();
                if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
                    let n = value.parse::<u64>().unwrap_or(u64::MAX).min(i64::MAX as u64) as i64;
                    return n.clamp(MIN_LIFETIME, MAX_LIFETIME);
                }
                break;
            }
        }
    }
    DEFAULT_LIFETIME
}

/// A JWK set an issuer answered: its usable keys in order and its lifetime, or `auth.keys`.
pub fn key_set(status: u16, cache_control: Option<&str>, body: &str) -> Result<(Vec<Jwk>, i64), &'static str> {
    let doc = if status == 200 { object(body.as_bytes()) } else { None }.ok_or(KEYS)?;
    let keys = get(&doc, "keys").filter(|v| v.starts_with('[')).and_then(array).ok_or(KEYS)?;
    if keys.len() > MAX_KEYS {
        return Err(KEYS);
    }
    let objects: Vec<Vec<(String, String)>> = keys.iter().map(|k| if k.starts_with('{') { object(k.as_bytes()) } else { None }).collect::<Option<_>>().ok_or(KEYS)?;
    let found: Vec<Jwk> = objects.iter().filter_map(|k| usable(k)).collect();
    if found.is_empty() {
        return Err(KEYS);
    }
    Ok((found, lifetime(cache_control)))
}

/// The held key a token's header names: the first whose `kid` is the header's and that suits its `alg`; with no
/// `kid`, the one key that suits `alg` when the set holds exactly one.
pub fn select<'k>(keys: &'k [Jwk], kid: Option<&str>, alg: &str) -> Option<&'k Jwk> {
    let mut suited = keys.iter().filter(|k| k.suits(alg));
    match kid {
        Some(kid) => suited.find(|k| k.kid.as_deref() == Some(kid)),
        None => {
            let first = suited.next()?;
            suited.next().is_none().then_some(first)
        }
    }
}

/// (whether the token's header names a `kid` as text, the `kid`), read loosely: only to decide on a fetch, never to
/// accept a token. A token longer than `max_size` bytes, which its check refuses as `auth.malformed`, names none: a
/// bearer token's limit is 8 KiB (`auth::MAX_TOKEN`), an ID token's 16 KiB (D-3145).
pub fn token_kid(token: &str, max_size: usize) -> (bool, Option<String>) {
    let head = token.split('.').next().unwrap_or("");
    let raw = if token.len() <= max_size { json::base64url_decode(head) } else { None };
    let kid = raw.and_then(|r| object(&r)).and_then(|h| get(&h, "kid").and_then(text_of));
    (kid.is_some(), kid)
}

// ---- an issuer and its freshness --------------------------------------------------------------------------------------

/// What one fetch of the key set gave: the set and its lifetime, or a failure's code.
pub type Fetched = Result<(Vec<Jwk>, i64), String>;

/// The key set an issuer holds: when it was fetched (monotonic seconds) and for how long it is fresh, when it last
/// fetched for an unknown `kid` and last failed, the `kid`s a fetch did not find with when (oldest first), and whether
/// a fetch is under way.
#[derive(Clone, Debug)]
pub struct Held {
    pub keys: Vec<Jwk>,
    pub fetched_at: f64,
    pub lifetime: i64,
    pub unknown_at: Option<f64>,
    pub failed_at: Option<f64>,
    pub missing: Vec<(String, f64)>,
    pub refreshing: bool,
}

impl Held {
    fn missing(&self, kid: &str, now: f64) -> bool {
        self.missing.iter().any(|(k, at)| k == kid && now - at < UNKNOWN_KID_COOLDOWN)
    }

    fn remember_missing(&mut self, kid: &str, now: f64) {
        self.missing.retain(|(k, at)| k != kid && now - at < UNKNOWN_KID_COOLDOWN);
        while self.missing.len() >= MISSING_MAX {
            self.missing.remove(0);
        }
        self.missing.push((kid.to_string(), now));
    }

    fn past_grace(&self, now: f64) -> bool {
        now >= self.fetched_at + self.lifetime as f64 + GRACE
    }
}

/// An issuer: its metadata and the set it holds. `fetch` gets the set again; `clock` reads monotonic seconds; `warn`
/// writes a record's reason. The lock guards the held state alone: a fetch runs without it, one at a time per issuer
/// (`Held::refreshing`, `done`), so a check of a key the set holds never waits for one (D-3145).
pub struct Issuer {
    pub meta: Metadata,
    held: Mutex<Held>,
    /// signalled when a fetch under way ends
    done: Condvar,
    fetch: Box<dyn Fn() -> Fetched + Send + Sync>,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    warn: Box<dyn Fn(&str) + Send + Sync>,
    /// the client's settings for an exchange with the issuer (no redirect, 10 s, 1 MiB), which sign-in uses
    pub settings: Option<client::Settings>,
}

/// The end of a fetch under way, even one whose `fetch` panicked: `refreshing` cleared and the waiters woken.
struct Fetching<'i>(&'i Issuer);

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        self.0.lock().refreshing = false;
        self.0.done.notify_all();
    }
}

impl Issuer {
    pub fn new(meta: Metadata, keys: Vec<Jwk>, fetched_at: f64, lifetime: i64, fetch: Box<dyn Fn() -> Fetched + Send + Sync>, clock: Box<dyn Fn() -> f64 + Send + Sync>, warn: Box<dyn Fn(&str) + Send + Sync>) -> Issuer {
        let held = Held { keys, fetched_at, lifetime, unknown_at: None, failed_at: None, missing: Vec::new(), refreshing: false };
        Issuer { meta, held: Mutex::new(held), done: Condvar::new(), fetch, clock, warn, settings: None }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The set it holds now.
    pub fn held(&self) -> Held {
        self.lock().clone()
    }

    /// Bring the set up to date for `token` before it is checked: fetched again when it has expired, or when the
    /// token's `kid` names no key it holds, unless a fetch for an unknown `kid` ran within UNKNOWN_KID_BACKOFF or one
    /// within UNKNOWN_KID_COOLDOWN did not find this `kid` (so a made-up `kid` costs one fetch, and holds back a
    /// rotated key's for UNKNOWN_KID_BACKOFF at most); a failed fetch keeps the set, writes one `warn` record and is
    /// tried again no sooner than RETRY_AFTER_FAILURE. One fetch runs at a time, without the lock: a token the set
    /// cannot check meanwhile (its `kid` unknown, or the set past GRACE) waits for that fetch, any other goes on with the
    /// set held. A token over `max_size` bytes names no `kid`. None, or `auth.keys_unavailable` when the set is more
    /// than GRACE past its expiry (D-3145).
    pub fn refresh(&self, token: &str, max_size: usize) -> Option<&'static str> {
        let (has_kid, kid) = token_kid(token, max_size);
        let mut held = self.lock();
        let now = (self.clock)();
        let expired = now >= held.fetched_at + held.lifetime as f64;
        let known = has_kid && held.keys.iter().any(|k| k.kid == kid);
        let unknown = !expired
            && has_kid
            && !known
            && !kid.as_deref().is_some_and(|k| held.missing(k, now))
            && held.unknown_at.is_none_or(|at| now - at >= UNKNOWN_KID_BACKOFF);
        let due = (expired || unknown) && held.failed_at.is_none_or(|at| now - at >= RETRY_AFTER_FAILURE);
        let mut failure = None;
        if held.refreshing {
            if (has_kid && !known) || held.past_grace(now) {
                held = self.done.wait_while(held, |h| h.refreshing).unwrap_or_else(|e| e.into_inner());
            }
        } else if due {
            if unknown {
                held.unknown_at = Some(now);
            }
            held.refreshing = true;
            drop(held);
            let fetching = Fetching(self);
            let got = (self.fetch)();
            {
                let mut h = self.lock();
                match got {
                    Ok((keys, lifetime)) => {
                        h.keys = keys;
                        h.fetched_at = now;
                        h.lifetime = lifetime;
                        h.failed_at = None;
                        if let Some(kid) = kid.as_deref().filter(|k| h.keys.iter().all(|key| key.kid.as_deref() != Some(*k))) {
                            h.remember_missing(kid, now);
                        }
                    }
                    Err(code) => {
                        h.failed_at = Some(now);
                        failure = Some(code);
                    }
                }
            }
            drop(fetching);
            held = self.lock();
        }
        let stale = held.past_grace(now);
        drop(held);
        if let Some(code) = failure {
            (self.warn)(&code); // the record is written outside the lock
        }
        stale.then_some(UNAVAILABLE)
    }

    /// The payload of `token` checked against the set held now, or the failure code; fetches nothing.
    pub fn verify(&self, signatures: Signatures, token: &str, audience: &str, algorithms: &[String], now: i128) -> Result<String, &'static str> {
        let keys = self.lock().keys.clone();
        let lookup = |kid: Option<&str>, alg: &str| select(&keys, kid, alg).map(|k| k.key(alg));
        auth::verify_issued(signatures, token, &lookup, &self.meta.issuer, audience, algorithms, now, auth::MAX_TOKEN, &auth::TYPES, &[])
    }

    /// An ID token (OpenID Connect Core 3.1.3.7) against the set held now: design-auth 0.3's checks, up to 16 KiB, a
    /// `typ` of `JWT` when present, the client as the audience. Google documents that its ID tokens' `iss` may also be
    /// `accounts.google.com` without the scheme, so for that issuer alone that spelling is accepted too (design-auth
    /// 1.6 item 15).
    pub fn verify_id_token(&self, signatures: Signatures, token: &str, client_id: &str, algorithms: &[String], now: i128) -> Result<String, &'static str> {
        let keys = self.lock().keys.clone();
        let lookup = |kid: Option<&str>, alg: &str| select(&keys, kid, alg).map(|k| k.key(alg));
        let also: &[&str] = if self.meta.issuer == GOOGLE { &["accounts.google.com"] } else { &[] };
        auth::verify_issued(signatures, token, &lookup, &self.meta.issuer, client_id, algorithms, now, auth::MAX_ISSUED_TOKEN, &["jwt"], also)
    }
}

/// The host's record of a key set that could not be fetched again: one `warn` record with the failure's code alone, on
/// the diagnostic plane.
pub fn not_refreshed(reason: &str) {
    let (json, text) = crate::records::host_log("warn", NOT_REFRESHED, "host", &[("reason", reason)]);
    crate::records::write(&json, &text);
}

/// Monotonic seconds since the first reading in this process.
pub fn monotonic() -> f64 {
    static ORIGIN: OnceLock<std::time::Instant> = OnceLock::new();
    ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

// ---- the backend's registry -------------------------------------------------------------------------------------------

fn registry() -> &'static Mutex<HashMap<String, Arc<Issuer>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<Issuer>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 16 random bytes from the operating system, as hexadecimal: a handle no program can guess.
pub fn fresh_handle() -> String {
    use ring::rand::SecureRandom;
    let mut raw = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut raw).expect("the operating system's random numbers");
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

/// A fresh handle for `issuer`, by which an `Issuer` value and its verifiers find it.
pub fn register(issuer: Issuer) -> String {
    let handle = fresh_handle();
    registry().lock().unwrap_or_else(|e| e.into_inner()).insert(handle.clone(), Arc::new(issuer));
    handle
}

/// The issuer held as `handle`.
pub fn held(handle: &str) -> Option<Arc<Issuer>> {
    registry().lock().unwrap_or_else(|e| e.into_inner()).get(handle).cloned()
}

/// The client's settings for an exchange with an issuer: no redirect followed, 10 seconds or the client's shorter
/// timeout, at most 1 MiB read.
pub fn fetch_settings(settings: &client::Settings) -> client::Settings {
    client::Settings { max_redirects: 0, max_body: FETCH_MAX_BODY, timeout_ns: settings.timeout_ns.min(FETCH_TIMEOUT_NS), ..settings.clone() }
}

/// A failure of `create`: its code and payload.
pub type Refusal = (&'static str, Vec<(&'static str, String)>);

/// The issuer's key set fetched again, or the failure's code: the client's, or `auth.keys`.
#[cfg(feature = "http")]
pub fn fetch_keys(settings: &client::Settings, jwks_uri: &str) -> Fetched {
    let r = client::request(settings, "GET", jwks_uri, &[], "").map_err(|r| r.code.to_string())?;
    key_set(r.status, client::header(&r.headers, "cache-control"), &r.body).map_err(str::to_string)
}

/// `Issuer.create(client, url)`: the handle of the issuer at `url`, or the failure: the URL, then the metadata, then
/// the key set, each fetched once through the client's settings.
#[cfg(feature = "http")]
pub fn create(settings: &client::Settings, url: &str) -> Result<String, Refusal> {
    if !url_ok(url, false) {
        return Err((DISCOVERY, vec![]));
    }
    let settings = fetch_settings(settings);
    let r = client::request(&settings, "GET", &discovery_url(url), &[], "").map_err(|r| (r.code, r.payload))?;
    let meta = metadata(url, r.status, &r.body).map_err(|c| (c, vec![]))?;
    let r = client::request(&settings, "GET", &meta.jwks_uri, &[], "").map_err(|r| (r.code, r.payload))?;
    let (keys, life) = key_set(r.status, client::header(&r.headers, "cache-control"), &r.body).map_err(|c| (c, vec![]))?;
    let (fetching, jwks_uri) = (settings.clone(), meta.jwks_uri.clone());
    let mut issuer = Issuer::new(meta, keys, monotonic(), life, Box::new(move || fetch_keys(&fetching, &jwks_uri)), Box::new(monotonic), Box::new(not_refreshed));
    issuer.settings = Some(settings);
    Ok(register(issuer))
}

/// Whether a verifier's audience is blank: nothing but whitespace, as Python's `str.isspace` counts it (Unicode's
/// White_Space and the four separators U+001C to U+001F), so every backend refuses the same audiences.
pub fn blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// `issuer.verifier`'s refusals: `auth.algorithm` for no algorithm or an HMAC one, `auth.audience` for a blank
/// audience.
pub fn verifier_refusal(audience: &str, algorithms: &[String]) -> Option<&'static str> {
    if algorithms.is_empty() || algorithms.iter().any(|a| a.starts_with("HS")) {
        return Some("auth.algorithm");
    }
    blank(audience).then_some("auth.audience")
}

/// The issuer's identifier, exactly as its metadata states it.
pub fn url(handle: &str) -> Option<String> {
    held(handle).map(|i| i.meta.issuer.clone())
}

/// The payload's JSON text of a compact token that the issuer held as `issuer` signed with a usable key of the set it
/// holds now, by one of `algorithms`, for `audience`, checked at `now` (whole seconds since the epoch); or the failure
/// code. `auth.missing` names an issuer no longer held, which no program reaches.
pub fn verify_issued(token: &str, issuer: &str, audience: &str, algorithms: &[String], now: i128) -> Result<String, &'static str> {
    held(issuer).ok_or("auth.missing")?.verify(crate::auth_ring::verify_signature, token, audience, algorithms, now)
}

/// Brings the key set of the issuer held as `issuer` up to date for the bearer `token` before it is checked (one over
/// 8 KiB, which its check refuses, names no `kid` to fetch for; D-3145); or the failure code.
pub fn refresh_issued(token: &str, issuer: &str) -> Result<(), &'static str> {
    match held(issuer).ok_or("auth.missing")?.refresh(token, auth::MAX_TOKEN) {
        None => Ok(()),
        Some(code) => Err(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_fresh_hexadecimal() {
        let (a, b) = (fresh_handle(), fresh_handle());
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn a_failed_refresh_past_the_grace_is_unavailable_and_warns_with_the_code_alone() {
        let warned = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = warned.clone();
        let meta = Metadata { issuer: "https://id.example".into(), jwks_uri: "https://id.example/keys".into(), ..Metadata::default() };
        let key = Jwk { kid: Some("a".into()), kty: "RSA", alg: None, material: Material::Rsa { n: vec![3], e: vec![1, 0, 1] } };
        let issuer = Issuer::new(meta, vec![key], 0.0, 300, Box::new(|| Err("network.unreachable".into())), Box::new(|| 1e6), Box::new(move |r| sink.lock().unwrap().push(r.to_string())));
        assert_eq!(issuer.refresh("eyJraWQiOiJjYW5hcnkta2lkIn0.e30.AA", auth::MAX_TOKEN), Some(UNAVAILABLE));
        assert_eq!(*warned.lock().unwrap(), vec!["network.unreachable".to_string()]);
    }
}
