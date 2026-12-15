//! `fortis.security.testing`'s local issuer (design-auth 0.6; X-1417) for the VM and native code, as
//! `interpreter/test_issuer.py` is the interpreter's: an OpenID Connect issuer on the test's loopback network, serving
//! its discovery document and its key set, and signing a test's tokens. RS256 signs with the kit's two fixed test keys
//! (library/fortis/security/testing-keys.json, embedded below), deterministically, so every backend's tokens for the
//! same claims at the same time are the same bytes; EdDSA signs with keys made for the issuer.
//!
//! Only a test build has this module (the `testing` feature): the VM's toolchain, and native code built with `--tests`,
//! never a program's build. The server is a thread of its own with `std::net`, one connection per request
//! (`Connection: close`), off the program's thread.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, RsaKeyPair, RSA_PKCS1_SHA256};

use crate::json::{base64url_encode as b64u, quoted, split_object};

/// One of the kit's fixed RS256 test keys: its `kid`, its modulus and exponent (base64url), and its private key
/// (PKCS #8 DER in standard base64).
pub struct FixedKey {
    pub kid: &'static str,
    pub n: &'static str,
    pub e: &'static str,
    pub pkcs8: &'static str,
}

/// library/fortis/security/testing-keys.json's keys (a unit test checks they are the file's).
pub const FIXED_KEYS: [FixedKey; 2] = [
    FixedKey {
        kid: "fortis-test-1",
        n: concat!(
            "npDHGnv4YvN0R5y52a0QG7bx58JNXyVfUngeRoEyktSVtvpli0cE5gwhKsMwY0OmyNa2OLjDlwQddiRxPcDyMnv6vScKem2I",
            "qLS34pZEwUYtr8I33L3jOxZNWLI3rznTvhLO3dHZK9GbRiQx6Q92b3P7XWqDKDJipBdm3HI1jz10UVPp-QgcL7QKqwZZzBRa",
            "h-uXezMZm71n4iCpOihb46ZckGzqOVhLZB8KL7Wp3pWDSBzuzOCyc6L4uRLKpo398_5EDDPWC-rWSmtu4K-dAL2Uah3EsZit",
            "tdPiHKxSkiJ5LU2tspsYZ71T885kMNYvU7GrwuEl1cCxUxPurJHqKw",
        ),
        e: "AQAB",
        pkcs8: concat!(
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCekMcae/hi83RHnLnZrRAbtvHnwk1fJV9SeB5GgTKS1JW2",
            "+mWLRwTmDCEqwzBjQ6bI1rY4uMOXBB12JHE9wPIye/q9Jwp6bYiotLfilkTBRi2vwjfcveM7Fk1YsjevOdO+Es7d0dkr0ZtG",
            "JDHpD3Zvc/tdaoMoMmKkF2bccjWPPXRRU+n5CBwvtAqrBlnMFFqH65d7MxmbvWfiIKk6KFvjplyQbOo5WEtkHwovtanelYNI",
            "HO7M4LJzovi5Esqmjf3z/kQMM9YL6tZKa27gr50AvZRqHcSxmK210+IcrFKSInktTa2ymxhnvVPzzmQw1i9TsavC4SXVwLFT",
            "E+6skeorAgMBAAECggEASzcy8wmuW8XPOS8La8mvs+3WlxCwofr42gZXmissAcFsmUTyyRvxo2xKiV3YhKWxJmDPRF3Ejcyq",
            "awHDY780RCVSXcp4qnVt11UOSyHr0GCJSG+RDxlWAg/EtdeoGWsNWYLTdR5XbXU6ug1uTXcDv7+dE4V0XKt15g+hv90/Mcf9",
            "nECHxF51WaoHuLJMw/s/H3WOXHch711NoYLRCB1WAu43GTUABf9qezvk2/iVmCYvtam5EJMggtzHicHJMf7u79eXcSD7ZDL4",
            "9mdnyWOlScLYpyuoo/i0dn7BfiFwpEgByKVW6w53lMDK0OWdBwXPAa0HQ6LGvVwdD1N9iLShxQKBgQDbmGDZHhrV+Xr8fpTQ",
            "8jByak3Y77cFRj0IqZel0l/ob+HoRXgNpdoMl4xkNgFH1tRznfpXR4mmUOCn6NW0NRxbfA22Zi4GctQmqMFYb5KLXveTipqP",
            "E0lBoMui+LtVPyTxYy8T41e1R1ybMJJou0GRHpWXNBL457/llKVpaN+l5QKBgQC42kyhuAeqQXGc8WVBu5+B5jcHXHBvq6gD",
            "sTzO0558PJA7oCHu2nUMFGGqtzV6zHgnxfT/d3AlfJxkGmtZ7eZY6a7SFQqDSd3cP7AF/YjGVm2HeahXgOzxSGldNfWvbd8n",
            "34mLwO50zPsP8n6ZNWIa+S40pLnj2k+M3P+8C4NOzwKBgGV0vnIxpYZs0HSt6wWqj9Wc5cCv6ChIrlQ9PrI/Q055uq78wZ3U",
            "nayprBR0mxzc1aVhPNNsWt17ioApY+rxitt9sjwuc19JWFlQKJw6WEOKKeqB5CzsZTEsIEl4j9yv4tqfz5VpuREpGlEdHNfE",
            "hGOO9OA6D/Xt5MwmZFISQRo9AoGBAJBiChsCuBH2vfv83L8kAmme3HqGbFf89uWzaTCPQCn/0BSSdg6vWV8PCF4kbcQ1suA2",
            "Ea/8pX7SPwE9VX5PgG0QUXlL8AMuDfl7UUzMhCmO1kxL7P4z+F5Z1dp1TCozImttgWzETDy04qDJIrMebDtvR/TceUmMejgn",
            "YiSJxY0nAoGAW6BV5bgEu5hANnXJg2OumLfOGwrRfrs7nRRa5cVVyh0PbC9BrxWe2iJFyEmfzJSz3BE+D5AtQmuIUiEVfpW3",
            "wYwDgbymJFnUqmXtGgUH0BmAO0Oh7wR2pegnaAJ+7Tp8s37/rNj7JlN6Q/G/WoH4UH7TTSmDA93MB6Fwuu7WKE4=",
        ),
    },
    FixedKey {
        kid: "fortis-test-2",
        n: concat!(
            "wdFmZHaUc3mB6RCDAwe2fSKLLJxQaxFRk9z6NYHy6criMWMCEFu-ZrZeJsFeUiUcieq2Rtw7g8Z_QQXzaH0EUBNEK5oiDX5b",
            "1pPeB4u3TH524gY9J6Qs8KrpRGpF4ZItchPczxTmB0E9_yDmv7FeAcHPyLITSkeWwvcvNAQ2wc2bQU1HcaYyiaS46jT9Ygx1",
            "UKs1nLdvl_UT9pwarZe1zEJVQ0FgBxU-KPlcNT9lKNxS9m9EhfiVtcc8EWmiYvBym6_lZE7RFhqCtUvlJVtUXre4rB2LHNOj",
            "q8MQlJC4EPiZiWYCFDe6KIqGVR3VF8l5Ta7k9WD0edRF7W4KULGK2w",
        ),
        e: "AQAB",
        pkcs8: concat!(
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDB0WZkdpRzeYHpEIMDB7Z9IossnFBrEVGT3Po1gfLpyuIx",
            "YwIQW75mtl4mwV5SJRyJ6rZG3DuDxn9BBfNofQRQE0QrmiINflvWk94Hi7dMfnbiBj0npCzwqulEakXhki1yE9zPFOYHQT3/",
            "IOa/sV4Bwc/IshNKR5bC9y80BDbBzZtBTUdxpjKJpLjqNP1iDHVQqzWct2+X9RP2nBqtl7XMQlVDQWAHFT4o+Vw1P2Uo3FL2",
            "b0SF+JW1xzwRaaJi8HKbr+VkTtEWGoK1S+UlW1Ret7isHYsc06OrwxCUkLgQ+JmJZgIUN7ooioZVHdUXyXlNruT1YPR51EXt",
            "bgpQsYrbAgMBAAECggEAF4OfJ4sXYZcZQrxlGKYD5tSdC/F+9C5qtkS1+m3kmaaqoJFBe9iVlgKEE7GcDt0/xB+8s4YellMr",
            "tyjQqhmYv1pHB/8wKHDvFW5lHoc92sLxC2T0YG3TofMqT8mQ5tgEOXXdcSY47iJlMiG8vP74x7/KxK+OFZHv4YF5sZbdSc/A",
            "/B0hJSmq/D3DX+RuKpGVnBJVWU4MCalFh2hIgjcqPEtXEfXsJnc+YPrNkT/xXD771F50zfq/+QYma56LSry2vStHCQFayjwU",
            "2Tc1F7ATyckvya4mV7EeMwJk+Tfyzc0BrZiXRsSsj+dvD0GDBE6xFne+wXa1NZ45Gdvo7znsMQKBgQDgwXjkwakBa7EyeZQZ",
            "vLH7miCqWyB+/4CWIi3gGowi1c0IKmS9wRFzHX2x2WHsIfILtFM6KzMER8fJHwCPozvO7pBTghQvhFkCOjQy12DdibpEbBgD",
            "E048Z8qRn6zstVdKpXt+a1BfI6fN2b0Z4i4z/ehMvARxg66iQItbQyxJ6QKBgQDcwuzIW1k9KWOuLrHjMfd2mdr1hMW+WFcn",
            "W8LxPsuuJ5KWwTBoTldZkx/By/WZ3LGLYE0itr3HJFOhYfmTwQaIomav2abqvBEv8jAwS6/ZEfCvf0qHfrRA+ps4nj/o7Exb",
            "RE5MLCQiG6Yw6NR4sh9c+LAMpHdwX4v4m+KPyPHwIwKBgQC0WCpUjFy7ahl+YfYHjNTYCb2KVKLHpOceEQD0oPivfxUNJ088",
            "v63ry88vJTogysA4yhI6S62dEqfp5vmBSD7WdbDTgT4HPtBZLDD0VsRAH6KaAo5l8VjGuZXesdyE96G6oPxt3VhZbvfYAo5t",
            "NYNTbrq2z+tU1pALW3U23rir+QKBgFMkLlz+2ksIjXwKJgC0zsgiBa61xGt9hcVS78Y/qiH60WBpfbuq1Ybsu+cW03aRAWTG",
            "bgaG4E5hxgVfisk0xysqTpYn2I9LKQXvpmpp9t4/vW+69uy0sVpPh6n5H4SvicpNnVdewHUACMUeyvZxzxIKrvLz9e+ibGrC",
            "+r7AJS4VAoGAXqBZvn8aAvwMECJcis1um8H2I+500sZU9ba920R18ILr3ZxNNV/rD4IccJCeAj0otqSNZHMQPFVX8G9fOrg/",
            "pDcevGc5RcRqrH3SK3sI9rPsEejDiww8pPCqp40DLeaci9vMDuCw9riPMbv3bynTcVkA8hFMHHZaIrc9UnJj/jM=",
        ),
    },
];


// ---- claims ---------------------------------------------------------------------------------------------------------

/// A JSON object's members as `with_claim` keeps them: each key with its value's compact text.
fn members(claims: &str) -> Vec<(String, String)> {
    split_object(claims).unwrap_or_default().into_iter().map(|(k, v)| (k, v.trim().to_string())).collect()
}

/// The members as one compact JSON object, as Python's `json.dumps(..., separators=(",", ":"), ensure_ascii=False)`
/// writes it.
fn object_text(members: &[(String, String)]) -> String {
    let body: Vec<String> = members.iter().map(|(k, v)| format!("{}:{v}", quoted(k))).collect();
    format!("{{{}}}", body.join(","))
}

/// A claim's value as JSON text: a string, a flag, an integer or an array of strings.
pub enum ClaimValue<'a> {
    Text(&'a str),
    Flag(bool),
    Integer(i128),
    Texts(&'a [String]),
}

impl ClaimValue<'_> {
    fn text(&self) -> String {
        match self {
            ClaimValue::Text(t) => quoted(t),
            ClaimValue::Flag(b) => b.to_string(),
            ClaimValue::Integer(n) => n.to_string(),
            ClaimValue::Texts(ts) => format!("[{}]", ts.iter().map(|t| quoted(t)).collect::<Vec<_>>().join(",")),
        }
    }
}

/// Claims naming `subject` (`sub`), for `audience` (`aud`) when one is given.
pub fn claims_of(subject: &str, audience: Option<&str>) -> String {
    let mut out = vec![("sub".to_string(), quoted(subject))];
    if let Some(a) = audience {
        out.push(("aud".to_string(), quoted(a)));
    }
    object_text(&out)
}

/// Sets `name` to the JSON text `value` among `members`: a claim already there keeps its place.
fn set(members: &mut Vec<(String, String)>, name: &str, value: String) {
    match members.iter_mut().find(|(k, _)| k == name) {
        Some((_, v)) => *v = value,
        None => members.push((name.to_string(), value)),
    }
}

/// The claims' JSON text with `name` set to `value`: a claim already there keeps its place.
pub fn with_claim(claims: &str, name: &str, value: ClaimValue) -> String {
    let mut out = members(claims);
    set(&mut out, name, value.text());
    object_text(&out)
}

// ---- the issuer -----------------------------------------------------------------------------------------------------

enum Signer {
    Rsa(RsaKeyPair),
    Ed(Ed25519KeyPair),
}

/// One of the issuer's keys: its `kid`, its algorithm, its JWK's compact JSON text and how it signs.
struct SigningKey {
    kid: String,
    algorithm: &'static str,
    jwk: String,
    signer: Signer,
}

impl SigningKey {
    fn sign(&self, message: &[u8]) -> Vec<u8> {
        match &self.signer {
            Signer::Rsa(pair) => {
                let mut sig = vec![0u8; pair.public().modulus_len()];
                pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), message, &mut sig).expect("an RSA signature");
                sig
            }
            Signer::Ed(pair) => pair.sign(message).as_ref().to_vec(),
        }
    }
}

fn rsa_key(k: &FixedKey) -> SigningKey {
    let der = crate::auth::base64_std(k.pkcs8).expect("a fixed key's PKCS #8 text");
    let pair = RsaKeyPair::from_pkcs8(&der).expect("a fixed RSA key");
    let jwk = object_text(&[
        ("kty".into(), quoted("RSA")), ("kid".into(), quoted(k.kid)), ("use".into(), quoted("sig")), ("alg".into(), quoted("RS256")),
        ("n".into(), quoted(k.n)), ("e".into(), quoted(k.e)),
    ]);
    SigningKey { kid: k.kid.to_string(), algorithm: "RS256", jwk, signer: Signer::Rsa(pair) }
}

fn ed_key(index: usize) -> SigningKey {
    let rng = SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).expect("an Ed25519 key");
    let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref()).expect("an Ed25519 key");
    let kid = format!("fortis-test-ed-{index}");
    let jwk = object_text(&[
        ("kty".into(), quoted("OKP")), ("crv".into(), quoted("Ed25519")), ("kid".into(), quoted(&kid)), ("use".into(), quoted("sig")),
        ("alg".into(), quoted("EdDSA")), ("x".into(), quoted(&b64u(pair.public_key().as_ref()))),
    ]);
    SigningKey { kid, algorithm: "EdDSA", jwk, signer: Signer::Ed(pair) }
}

/// Which key signs now, and how many are published.
struct Keys {
    current: usize,
    published: usize,
}

/// An authorisation code the issuer gave (X-1418): the user it approved (claims' JSON), the client and redirect URI of
/// the authorisation request, its PKCE challenge and nonce, and when it was issued (the test's clock, seconds).
struct Grant {
    user: String,
    client_id: String,
    redirect_uri: String,
    challenge: String,
    nonce: Option<String>,
    at: i64,
}

/// The browser side (design-auth 0.6; X-1418): who `signIn` approves next, or a decline, and the codes issued.
#[derive(Default)]
struct Browser {
    user: Option<String>,
    declines: bool,
    codes: HashMap<String, Grant>,
}

/// A running local issuer: its URL, its keys (the published ones and the one it signs with), the test's clock in whole
/// seconds, and its server, which stops when the issuer does.
pub struct TestIssuer {
    pub url: String,
    algorithm: &'static str,
    keys: Vec<SigningKey>,
    state: Mutex<Keys>,
    browser: Mutex<Browser>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    stopping: AtomicBool,
    address: SocketAddr,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// An answer of the issuer's server: its status, its `Location` when it redirects, and its JSON body.
struct Answer {
    status: u16,
    location: Option<String>,
    body: String,
}

impl Answer {
    fn json(status: u16, body: String) -> Answer {
        Answer { status, location: None, body }
    }

    fn redirect(location: String) -> Answer {
        Answer { status: 303, location: Some(location), body: String::new() }
    }
}

/// An answer the application gave the browser `sign_in` plays: its status, its headers and its body.
pub type Answered = (u16, Vec<(String, String)>, String);

/// Python's `quote(text, safe="")`: RFC 3986's unreserved characters kept, every other byte percent-encoded.
fn quote(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Python's `unquote_plus`: `+` is a space, each `%XX` a byte, any other `%` kept; the bytes read as UTF-8, a byte
/// that is not replaced.
fn unquote_plus(text: &str) -> String {
    let b = text.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h << 4 | l);
                i += 3;
            }
            (b'+', _, _) => {
                out.push(b' ');
                i += 1;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Python's `parse_qsl(query, keep_blank_values=keep_blank)`: the `&`-separated pairs, decoded, in order.
fn parse_qsl(query: &str, keep_blank: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = match part.split_once('=') {
            Some(kv) => kv,
            None if keep_blank => (part, ""),
            None => continue,
        };
        if !v.is_empty() || keep_blank {
            out.push((unquote_plus(k), unquote_plus(v)));
        }
    }
    out
}

/// A pair's value as Python's `dict(pairs).get(name)` finds it: the last one given.
fn last<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// Python's `secrets.token_urlsafe(n)`: `n` bytes from the operating system in unpadded base64url.
fn token_urlsafe(n: usize) -> String {
    use ring::rand::SecureRandom;
    let mut raw = vec![0u8; n];
    SystemRandom::new().fill(&mut raw).expect("the operating system's random numbers");
    b64u(&raw)
}

/// The `name=value` of each cookie an answer sets.
fn cookies_of(headers: &[(String, String)]) -> Vec<String> {
    headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, v)| v.split(';').next().unwrap_or(""))
        .filter(|first| first.contains('='))
        .map(|first| first.trim().to_string())
        .collect()
}

/// A URL's path and query as Python's `urlsplit` finds them, `/` for an empty path: the target the browser asks the
/// application for.
fn path_and_query(url: &str) -> String {
    let url = url.split('#').next().unwrap_or("");
    let (before, query) = url.split_once('?').unwrap_or((url, ""));
    let rest = match before.split_once(':') {
        Some((scheme, rest)) if scheme.bytes().next().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c)) => rest,
        _ => before,
    };
    let path = match rest.strip_prefix("//") {
        Some(authority) => authority.find('/').map_or("", |i| &authority[i..]),
        None => rest,
    };
    format!("{}{}", if path.is_empty() { "/" } else { path }, if query.is_empty() { String::new() } else { format!("?{query}") })
}

impl TestIssuer {
    /// The discovery document it serves, as `test_issuer.py` writes it.
    pub fn metadata(&self) -> String {
        let u = |path: &str| quoted(&format!("{}{path}", self.url));
        object_text(&[
            ("issuer".into(), quoted(&self.url)),
            ("jwks_uri".into(), u("/keys")),
            ("authorization_endpoint".into(), u("/authorize")),
            ("token_endpoint".into(), u("/token")),
            ("end_session_endpoint".into(), u("/logout")),
            ("id_token_signing_alg_values_supported".into(), format!("[{}]", quoted(self.algorithm))),
            ("code_challenge_methods_supported".into(), "[\"S256\"]".into()),
            ("token_endpoint_auth_methods_supported".into(), "[\"client_secret_basic\",\"client_secret_post\"]".into()),
            ("authorization_response_iss_parameter_supported".into(), "true".into()),
            ("response_types_supported".into(), "[\"code\"]".into()),
            ("subject_types_supported".into(), "[\"public\"]".into()),
        ])
    }

    /// The key set it serves: the keys published so far.
    pub fn key_set(&self) -> String {
        let published = self.state.lock().unwrap_or_else(|e| e.into_inner()).published;
        format!("{{\"keys\":[{}]}}", self.keys[..published].iter().map(|k| k.jwk.as_str()).collect::<Vec<_>>().join(","))
    }

    /// A compact JWS of `claims` signed with the current key, `iss`, `iat` and `exp` filled in when the claims do not
    /// name them, at the test's clock's `now` (whole seconds).
    pub fn token_at(&self, claims: &str, lifetime_s: i64, now: i64) -> String {
        let mut payload = vec![("iss".to_string(), quoted(&self.url)), ("iat".to_string(), now.to_string()), ("exp".to_string(), (now as i128 + lifetime_s as i128).to_string())];
        for (k, v) in members(claims) {
            set(&mut payload, &k, v);
        }
        let key = &self.keys[self.state.lock().unwrap_or_else(|e| e.into_inner()).current];
        let header = object_text(&[("alg".into(), quoted(key.algorithm)), ("kid".into(), quoted(&key.kid)), ("typ".into(), quoted("JWT"))]);
        let signing = format!("{}.{}", b64u(header.as_bytes()), b64u(object_text(&payload).as_bytes()));
        let sig = key.sign(signing.as_bytes());
        format!("{signing}.{}", b64u(&sig))
    }

    /// `token_at` the test's clock's now.
    pub fn token(&self, claims: &str, lifetime_s: i64) -> String {
        self.token_at(claims, lifetime_s, (self.now)())
    }

    /// Signs with the next key from now on; the earlier key stays published.
    pub fn rotate(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.current = (s.current + 1) % self.keys.len();
        s.published = s.published.max(s.current + 1);
    }

    /// The test's clock now, in whole seconds.
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    fn browser(&self) -> std::sync::MutexGuard<'_, Browser> {
        self.browser.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer `/authorize` gives (X-1418): where it sends the browser back, with a code, `state` and `iss`, or with
    /// `error=access_denied` when the person declines. It approves at once as the user `sign_in` names.
    pub fn authorize(&self, query: &str) -> String {
        let q = parse_qsl(query, true);
        let back = last(&q, "redirect_uri").unwrap_or("").to_string();
        let tail = format!("state={}&iss={}", quote(last(&q, "state").unwrap_or("")), quote(&self.url));
        let joiner = if back.contains('?') { "&" } else { "?" };
        let mut b = self.browser();
        let user = match (&b.user, b.declines) {
            (Some(user), false) => user.clone(),
            _ => return format!("{back}{joiner}error=access_denied&{tail}"),
        };
        let code = token_urlsafe(24);
        let grant = Grant {
            user,
            client_id: last(&q, "client_id").unwrap_or("").to_string(),
            redirect_uri: back.clone(),
            challenge: last(&q, "code_challenge").unwrap_or("").to_string(),
            nonce: last(&q, "nonce").map(str::to_string),
            at: self.now(),
        };
        b.codes.insert(code.clone(), grant);
        format!("{back}{joiner}code={}&{tail}", quote(&code))
    }

    /// `/token`'s answer (status, document): the code once and within 60 seconds of the test's clock, the PKCE verifier
    /// against its challenge, the redirect URI against the authorisation request's, and a client that authenticated
    /// (any client ID and secret). The ID token holds the user's claims, the client as `aud` unless the user names one,
    /// and the flow's `nonce`.
    pub fn exchange(&self, form: &str, authorization: Option<&str>) -> (u16, String) {
        let f = parse_qsl(form, true);
        let invalid = (400, "{\"error\":\"invalid_grant\"}".to_string());
        let grant = self.browser().codes.remove(last(&f, "code").unwrap_or(""));
        let Some(grant) = grant else { return invalid };
        if last(&f, "grant_type") != Some("authorization_code") || self.now() > grant.at.saturating_add(60) {
            return invalid;
        }
        // Python's `encode("ascii", "replace")`: each character outside ASCII is a `?`
        let verifier: String = last(&f, "code_verifier").unwrap_or("").chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
        if b64u(&crate::telemetry::sha256(verifier.as_bytes())) != grant.challenge || last(&f, "redirect_uri") != Some(grant.redirect_uri.as_str()) {
            return invalid;
        }
        let basic = authorization.unwrap_or("").starts_with("Basic ");
        if !basic && !(last(&f, "client_id").is_some_and(|c| !c.is_empty()) && last(&f, "client_secret").is_some_and(|c| !c.is_empty())) {
            return (401, "{\"error\":\"invalid_client\"}".to_string());
        }
        let mut claims = members(&grant.user);
        if !claims.iter().any(|(k, _)| k == "aud") {
            claims.push(("aud".to_string(), quoted(&grant.client_id)));
        }
        if let Some(nonce) = &grant.nonce {
            set(&mut claims, "nonce", quoted(nonce));
        }
        let token = self.token(&object_text(&claims), 3600);
        let body = object_text(&[
            ("access_token".into(), quoted(&token_urlsafe(24))),
            ("token_type".into(), quoted("Bearer")),
            ("id_token".into(), quoted(&token)),
            ("expires_in".into(), "3600".into()),
        ]);
        (200, body)
    }

    /// Plays a browser through a sign-in (X-1418), as `user` (claims' JSON) or declining (None): `GET start` through
    /// `request`, the application's client with no redirect followed; the issuer's answer to the authorisation request
    /// it redirects to; the return to the application, by its path and query, with the cookies it set. The
    /// application's last answer, or the client's failure.
    pub fn sign_in<E>(&self, mut request: impl FnMut(&str, &str, &[(String, String)]) -> Result<Answered, E>, start: &str, user: Option<&str>) -> Result<Answered, E> {
        {
            let mut b = self.browser();
            b.user = user.map(str::to_string);
            b.declines = user.is_none();
        }
        let (status, headers, body) = request("GET", start, &[])?;
        let location = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone());
        let to_issuer = format!("{}/authorize", self.url);
        let Some(location) = location.filter(|l| status == 303 && l.starts_with(&to_issuer)) else { return Ok((status, headers, body)) };
        let query = location.split('#').next().unwrap_or("").split_once('?').map_or("", |(_, q)| q).to_string();
        let back = self.authorize(&query);
        let jar = cookies_of(&headers);
        let cookie = if jar.is_empty() { vec![] } else { vec![("Cookie".to_string(), jar.join("; "))] };
        request("GET", &path_and_query(&back), &cookie)
    }

    /// What the server answers a request: the discovery document, the key set, and the browser side (X-1418):
    /// `/authorize`, `/token` and `/logout`.
    fn answer(&self, method: &str, target: &str, headers: &[(String, String)], body: &str) -> Answer {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let not_found = || Answer::json(404, "{\"error\":\"not_found\"}".into());
        match (method, path) {
            ("GET", "/.well-known/openid-configuration") => Answer::json(200, self.metadata()),
            ("GET", "/keys") => Answer::json(200, self.key_set()),
            ("GET", "/authorize") => Answer::redirect(self.authorize(query)),
            ("GET", "/logout") => match last(&parse_qsl(query, false), "post_logout_redirect_uri") {
                Some(back) if !back.is_empty() => Answer::redirect(back.to_string()),
                _ => Answer::json(200, "{}".into()),
            },
            ("GET", _) => not_found(),
            ("POST", "/token") => {
                let authorization = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.as_str());
                let (status, document) = self.exchange(body, authorization);
                Answer::json(status, document)
            }
            _ => not_found(),
        }
    }

    fn stop(&self) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        // a connection of its own wakes the accepting thread, which then sees the stop
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Unknown",
    }
}

/// One request on its own connection: its head and body read within 10 seconds, the answer written, the connection
/// closed.
fn serve(issuer: &TestIssuer, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > 64 * 1024 {
            return;
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    let length = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0).min(1 << 20);
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    body.truncate(length);
    let a = issuer.answer(&method, &target, &headers, &String::from_utf8_lossy(&body));
    let mut out = format!("HTTP/1.1 {} {}\r\n", a.status, reason(a.status));
    if let Some(l) = &a.location {
        out.push_str(&format!("Location: {l}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
    } else {
        out.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", a.body.len(), a.body));
    }
    let _ = stream.write_all(out.as_bytes());
    let _ = stream.flush();
}

// ---- the running issuers ----------------------------------------------------------------------------------------------

fn running() -> &'static Mutex<HashMap<String, Arc<TestIssuer>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<TestIssuer>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// (handle, url) of a new local issuer signing with `algorithm` (`RS256` or `EdDSA`); `now` reads the test's clock in
/// whole seconds. Fails as the system does when it cannot listen.
/// The algorithms a test issuer signs with: RS256 with the kit's fixed keys, EdDSA with keys made for it. Any other is
/// refused `auth.algorithm` by `TestIssuer.start` on every backend (D-2874).
pub fn signs_with(algorithm: &str) -> bool {
    matches!(algorithm, "RS256" | "EdDSA")
}

pub fn start(algorithm: &str, now: Box<dyn Fn() -> i64 + Send + Sync>) -> std::io::Result<(String, String)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let (algorithm, keys): (&'static str, Vec<SigningKey>) = if algorithm == "EdDSA" {
        ("EdDSA", vec![ed_key(1), ed_key(2)])
    } else {
        ("RS256", FIXED_KEYS.iter().map(rsa_key).collect())
    };
    let issuer = Arc::new(TestIssuer {
        url: format!("http://127.0.0.1:{}", address.port()),
        algorithm,
        keys,
        state: Mutex::new(Keys { current: 0, published: 1 }),
        browser: Mutex::new(Browser::default()),
        now,
        stopping: AtomicBool::new(false),
        address,
        thread: Mutex::new(None),
    });
    let serving = issuer.clone();
    let thread = std::thread::Builder::new().name("fortis-test-issuer".into()).spawn(move || {
        for stream in listener.incoming() {
            if serving.stopping.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(stream) = stream {
                let one = serving.clone();
                let _ = std::thread::Builder::new().name("fortis-test-issuer-request".into()).spawn(move || serve(&one, stream));
            }
        }
    })?;
    *issuer.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
    let handle = crate::issuers::fresh_handle();
    let url = issuer.url.clone();
    running().lock().unwrap_or_else(|e| e.into_inner()).insert(handle.clone(), issuer);
    Ok((handle, url))
}

/// The issuer running as `handle`.
pub fn get(handle: &str) -> Option<Arc<TestIssuer>> {
    running().lock().unwrap_or_else(|e| e.into_inner()).get(handle).cloned()
}

/// Stops the issuer running as `handle`, when one is.
pub fn stop(handle: &str) {
    let issuer = running().lock().unwrap_or_else(|e| e.into_inner()).remove(handle);
    if let Some(i) = issuer {
        i.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_keys_are_the_kits_file() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../library/fortis/security/testing-keys.json")).unwrap();
        let file = split_object(&text).unwrap();
        let keys = &file.iter().find(|(k, _)| k == "keys").unwrap().1;
        let keys = crate::auth::array(keys.trim()).unwrap();
        assert_eq!(keys.len(), FIXED_KEYS.len());
        for (k, fixed) in keys.iter().zip(FIXED_KEYS.iter()) {
            let m = split_object(k).unwrap();
            let get = |name: &str| crate::json::string_value(&m.iter().find(|(n, _)| n == name).unwrap().1).unwrap();
            assert_eq!((get("kid"), get("n"), get("e"), get("pkcs8")), (fixed.kid.to_string(), fixed.n.to_string(), fixed.e.to_string(), fixed.pkcs8.to_string()));
        }
    }

    #[test]
    fn a_claim_set_again_keeps_its_place() {
        let c = claims_of("7", Some("orders"));
        assert_eq!(c, r#"{"sub":"7","aud":"orders"}"#);
        let c = with_claim(&c, "scope", ClaimValue::Text("a b"));
        let c = with_claim(&c, "sub", ClaimValue::Text("8"));
        let roles = ["x\"y".to_string(), "é".to_string()];
        let c = with_claim(&c, "roles", ClaimValue::Texts(&roles));
        assert_eq!(c, r#"{"sub":"8","aud":"orders","scope":"a b","roles":["x\"y","é"]}"#);
        assert_eq!(with_claim(&c, "n", ClaimValue::Integer(-3600)), r#"{"sub":"8","aud":"orders","scope":"a b","roles":["x\"y","é"],"n":-3600}"#);
    }

    #[test]
    fn an_rs256_token_verifies_with_the_published_key_and_is_deterministic() {
        let (handle, url) = start("RS256", Box::new(|| 1_800_000_000)).unwrap();
        let issuer = get(&handle).unwrap();
        let claims = with_claim(&claims_of("7", Some("orders")), "exp", ClaimValue::Integer(1_900_000_000));
        let token = issuer.token(&claims, 3600);
        assert_eq!(token, issuer.token(&claims, 3600));
        let (keys, _) = crate::issuers::key_set(200, None, &issuer.key_set()).unwrap();
        let lookup = |kid: Option<&str>, alg: &str| crate::issuers::select(&keys, kid, alg).map(|k| k.key(alg));
        let payload = crate::auth::verify_issued(crate::auth_ring::verify_signature, &token, &lookup, &url, "orders", &["RS256".to_string()], 1_800_000_000, crate::auth::MAX_TOKEN, &crate::auth::TYPES, &[]).unwrap();
        assert_eq!(payload, format!(r#"{{"iss":"{url}","iat":1800000000,"exp":1900000000,"sub":"7","aud":"orders"}}"#));
        issuer.rotate();
        assert!(issuer.key_set().contains("fortis-test-2"));
        stop(&handle);
        assert!(get(&handle).is_none());
    }

    /// The bytes `interpreter/test_issuer.py` writes for these claims at this time, from its issuer at this URL.
    #[test]
    fn rs256_tokens_are_the_interpreters_bytes() {
        let issuer = TestIssuer {
            url: "http://127.0.0.1:5000".into(),
            algorithm: "RS256",
            keys: FIXED_KEYS.iter().map(rsa_key).collect(),
            state: Mutex::new(Keys { current: 0, published: 1 }),
            browser: Mutex::new(Browser::default()),
            now: Box::new(|| 1_800_000_000),
            stopping: AtomicBool::new(true),
            address: "127.0.0.1:1".parse().unwrap(),
            thread: Mutex::new(None),
        };
        let c = with_claim(&claims_of("7", Some("orders")), "scope", ClaimValue::Text("orders:read orders:write"));
        let roles = ["staff".to_string(), "adm\u{ef}n\"".to_string()];
        let c = with_claim(&with_claim(&c, "roles", ClaimValue::Texts(&roles)), "exp", ClaimValue::Integer(-3600));
        assert_eq!(c, "{\"sub\":\"7\",\"aud\":\"orders\",\"scope\":\"orders:read orders:write\",\"roles\":[\"staff\",\"adm\u{ef}n\\\"\"],\"exp\":-3600}");
        assert_eq!(issuer.token(&c, 3600), concat!(
            "eyJhbGciOiJSUzI1NiIsImtpZCI6ImZvcnRpcy10ZXN0LTEiLCJ0eXAiOiJKV1QifQ.eyJpc3MiOiJodHRwOi8vMTI3LjAuMC4xOjUwMDAiLCJpYXQiOjE4MDAwMDAwMDAs",
            "ImV4cCI6LTM2MDAsInN1YiI6IjciLCJhdWQiOiJvcmRlcnMiLCJzY29wZSI6Im9yZGVyczpyZWFkIG9yZGVyczp3cml0ZSIsInJvbGVzIjpbInN0YWZmIiwiYWRtw69uXCIi",
            "XX0.TeyJ_rzHiwnQFlEEhPaM5TRD5PfZCb7J3o-SvbinVg1mka4OsnEJLfh5otaHURV2Zib7-sLvaghvzqQGbpzhr9f-x0SFbljm9gRafC93apDFQhsDO2U7lWOeXAQFoKGU",
            "FuCdfH9BniMpw4Cc5r-GQ8P3euEONDeSNHeDLKuAzdIU8Puv-doh5GzrbZHf5s_rvWFrTSSmegRXUyeucaGj-S8WaUfqy4HpAjUZTX8S3wASSJSABze2DbJfILZEUHj1iFRF",
            "hSoJmaK7cFwgOGuhdRbrAUmsKYI32uVrF2JWPgX4q5-4y4E1xhr5_r8vufZD3Cy94xQQWQjCCI1LrzKWYg"
        ));
        issuer.rotate();
        assert_eq!(issuer.token(&claims_of("8", Some("orders")), 60), concat!(
            "eyJhbGciOiJSUzI1NiIsImtpZCI6ImZvcnRpcy10ZXN0LTIiLCJ0eXAiOiJKV1QifQ.eyJpc3MiOiJodHRwOi8vMTI3LjAuMC4xOjUwMDAiLCJpYXQiOjE4MDAwMDAwMDAs",
            "ImV4cCI6MTgwMDAwMDA2MCwic3ViIjoiOCIsImF1ZCI6Im9yZGVycyJ9.Mp9OIksa6ZUq9dFs-zdxG_Lb58vbabJMXoX0k_byER7vt3y6Q4eN4krQ46aXCnejU3aIXYL1c3Gv",
            "khzwbOKgj8qTxWLOz2bpsUjht9h6fd1Wu4nMWFtaR7arwdkFF5-8uWNvANN2we_EOZM04BMAeaJD7JPuRFJg9zHnR1hLmzSPp85ISXqMfqUepYjGTVvNBUumG73VagJM31Vx",
            "kd3XVnUyXI6KX8XztoqGmtyTHx8J3QmLzrJGVqC_mby3GarThNrUk_YtuZVdmi9dyJBWXVkg_h2hD4Uh44THdAOuFlK_2lXvvE3ldDz3lCSHcYAZLdaf8kxJN4ZIxgdO_2GXcw"
        ));
    }

    /// An ID token (sign-in's, X-1418): up to 16 KiB, the client as the audience, and Google's other spelling of its
    /// issuer for that issuer alone.
    #[test]
    fn an_id_token_is_checked_as_its_own_kind() {
        let (handle, url) = start("RS256", Box::new(|| 1_800_000_000)).unwrap();
        let local = get(&handle).unwrap();
        let (keys, _) = crate::issuers::key_set(200, None, &local.key_set()).unwrap();
        let issuer_at = |iss: &str| {
            let meta = crate::issuers::Metadata { issuer: iss.to_string(), jwks_uri: format!("{iss}/keys"), ..Default::default() };
            crate::issuers::Issuer::new(meta, keys.clone(), 0.0, 3600, Box::new(|| Err("test.unexpected_fetch".into())), Box::new(|| 0.0), Box::new(|_: &str| {}))
        };
        let rs256 = ["RS256".to_string()];
        let check = crate::auth_ring::verify_signature;
        let own = issuer_at(&url);
        let padding = "x".repeat(9000);
        let large = local.token(&with_claim(&claims_of("7", Some("client")), "pad", ClaimValue::Text(&padding)), 3600);
        assert!(own.verify_id_token(check, &large, "client", &rs256, 1_800_000_000).is_ok());
        assert_eq!(own.verify(check, &large, "client", &rs256, 1_800_000_000), Err("auth.malformed"));
        let small = local.token(&claims_of("7", Some("client")), 3600);
        assert_eq!(own.verify_id_token(check, &small, "another", &rs256, 1_800_000_000), Err("auth.audience"));
        let google = issuer_at(crate::issuers::GOOGLE);
        let spelled = local.token(&with_claim(&claims_of("7", Some("client")), "iss", ClaimValue::Text("accounts.google.com")), 3600);
        assert!(google.verify_id_token(check, &spelled, "client", &rs256, 1_800_000_000).is_ok());
        assert_eq!(google.verify(check, &spelled, "client", &rs256, 1_800_000_000), Err("auth.issuer"));
        assert_eq!(issuer_at("https://id.example").verify_id_token(check, &spelled, "client", &rs256, 1_800_000_000), Err("auth.issuer"));
        stop(&handle);
    }

    /// The browser side (X-1418): `sign_in` follows the application's redirect to `/authorize` with the cookies it set,
    /// a code is redeemed once with its verifier, and the ID token holds the user's claims, the client and the nonce.
    #[test]
    fn a_sign_in_approves_once_and_a_decline_says_access_denied() {
        let (handle, url) = start("RS256", Box::new(|| 1_800_000_000)).unwrap();
        let issuer = get(&handle).unwrap();
        let verifier = "v".repeat(43);
        let challenge = b64u(&crate::telemetry::sha256(verifier.as_bytes()));
        let location = format!("{url}/authorize?response_type=code&client_id=shop&redirect_uri=https%3A%2F%2Fshop.test%2Fdone&state=S1&nonce=N1&code_challenge={challenge}&code_challenge_method=S256");
        let mut asked: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut app = |_: &str, target: &str, headers: &[(String, String)]| -> Result<Answered, ()> {
            asked.push((target.to_string(), headers.to_vec()));
            if asked.len() == 1 {
                Ok((303, vec![("Location".into(), location.clone()), ("Set-Cookie".into(), "a=b; Path=/".into()), ("set-cookie".into(), "c=d".into())], String::new()))
            } else {
                Ok((200, vec![], "back".into()))
            }
        };
        let user = claims_of("g-1", None);
        assert_eq!(issuer.sign_in(&mut app, "/signin", Some(&user)), Ok((200, vec![], "back".to_string())));
        let (target, headers) = asked[1].clone();
        assert_eq!(headers, vec![("Cookie".to_string(), "a=b; c=d".to_string())]);
        let tail = format!("&state=S1&iss={}", quote(&url));
        assert!(target.starts_with("/done?code=") && target.ends_with(&tail), "{target}");
        let code = target.trim_start_matches("/done?code=").trim_end_matches(&tail).to_string();
        let form = format!("grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fshop.test%2Fdone&code_verifier={verifier}");
        assert_eq!(issuer.exchange(&form, None).0, 401);
        let form_post = format!("grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fshop.test%2Fdone&code_verifier={verifier}");
        assert_eq!(issuer.exchange(&form_post, Some("Basic eA==")).0, 400, "a code is taken once, whatever its first exchange gave");
        let mut again = |_: &str, target: &str, _: &[(String, String)]| -> Result<Answered, ()> {
            Ok(if target == "/signin" { (303, vec![("Location".into(), location.clone())], String::new()) } else { (200, vec![], target.to_string()) })
        };
        let (_, _, back) = issuer.sign_in(&mut again, "/signin", Some(&user)).unwrap();
        let code = back.trim_start_matches("/done?code=").trim_end_matches(&tail).to_string();
        let form = format!("grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fshop.test%2Fdone&code_verifier={verifier}");
        let (status, answer) = issuer.exchange(&form, Some("Basic eA=="));
        assert_eq!(status, 200, "{answer}");
        let doc = split_object(&answer).unwrap();
        let token = crate::json::string_value(doc.iter().find(|(k, _)| k == "id_token").unwrap().1.trim()).unwrap();
        let (keys, _) = crate::issuers::key_set(200, None, &issuer.key_set()).unwrap();
        let lookup = |kid: Option<&str>, alg: &str| crate::issuers::select(&keys, kid, alg).map(|k| k.key(alg));
        let payload = crate::auth::verify_issued(crate::auth_ring::verify_signature, &token, &lookup, &url, "shop", &["RS256".to_string()], 1_800_000_000, crate::auth::MAX_ISSUED_TOKEN, &["jwt"], &[]).unwrap();
        assert_eq!(payload, format!(r#"{{"iss":"{url}","iat":1800000000,"exp":1800003600,"sub":"g-1","aud":"shop","nonce":"N1"}}"#));
        assert_eq!(issuer.exchange(&form, Some("Basic eA==")).0, 400);
        let (_, _, declined) = issuer.sign_in(&mut again, "/signin", None).unwrap();
        assert_eq!(declined, format!("/done?error=access_denied{tail}"));
        stop(&handle);
    }

    #[test]
    fn query_texts_read_as_python_reads_them() {
        assert_eq!(parse_qsl("a=1&&b&c=&d=%41%zz+x&a=2", true), vec![("a".into(), "1".into()), ("b".into(), "".into()), ("c".into(), "".into()), ("d".into(), "A%zz x".into()), ("a".into(), "2".into())]);
        assert_eq!(parse_qsl("b&c=&d=1", false), vec![("d".to_string(), "1".to_string())]);
        assert_eq!(path_and_query("https://shop.test/done?x=1#f"), "/done?x=1");
        assert_eq!(path_and_query("https://shop.test?x=1"), "/?x=1");
        assert_eq!(path_and_query("/a/b"), "/a/b");
        assert_eq!(cookies_of(&[("Set-Cookie".into(), " a=b ; Path=/".into()), ("Set-Cookie".into(), "nameless".into())]), vec!["a=b".to_string()]);
    }

    #[test]
    fn an_eddsa_issuer_serves_its_metadata_and_keys() {
        let (handle, url) = start("EdDSA", Box::new(|| 0)).unwrap();
        let mut s = TcpStream::connect(url.trim_start_matches("http://")).unwrap();
        s.write_all(b"GET /.well-known/openid-configuration HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut got = String::new();
        s.read_to_string(&mut got).unwrap();
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        let body = got.split("\r\n\r\n").nth(1).unwrap();
        assert!(crate::issuers::metadata(&url, 200, body).is_ok(), "{body}");
        let issuer = get(&handle).unwrap();
        let (keys, _) = crate::issuers::key_set(200, None, &issuer.key_set()).unwrap();
        assert_eq!((keys.len(), keys[0].kty), (1, "OKP"));
        stop(&handle);
    }
}
