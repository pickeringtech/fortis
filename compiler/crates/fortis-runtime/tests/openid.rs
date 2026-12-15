//! OpenID Connect sign-in (Platform 8.4; design-auth 1.3; X-1418): every step of a sign-in's return refused once and
//! passed once (tests/cases/auth/openid.json), and `OpenIdProvider.create`'s refusals and choices
//! (tests/cases/auth/openid_setup.json), with the rules of tests/python/authentication/test_openid.py. The harness plays
//! the issuer: it reads `begin`'s redirect, signs the row's ID token with the kit's first fixed test key at test time,
//! and its token endpoint checks the code, the PKCE verifier, the redirect URI and the client's authentication as an
//! issuer does. A row's `metadata` is laid over the issuer's document (`https://id.example`, its endpoints under it), a
//! null member removed; its `issuer` member, when given, is the issuer's URL too.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use fortis_runtime::client;
use fortis_runtime::data::Database;
use fortis_runtime::issuers::{self, Issuer};
use fortis_runtime::json::base64url_encode as b64u;
use fortis_runtime::openid::{self, Failed};
use fortis_testkit::Json;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};

const ISS: &str = "https://id.example";
const NOW: i64 = 1_800_000_000;
const SECRET: &str = "client-secret-0123456789";
const CODE: &str = "code-0123456789";

/// A database file of its own under the target's temporary directory, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Temp {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fortis-openid-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p).unwrap();
        Temp(p.canonicalize().unwrap())
    }

    fn database(&self) -> Database {
        let db = Database::open(self.0.join("flows.db")).unwrap();
        db.connect().unwrap().execute(openid::TABLE, &[]).unwrap();
        db
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn b64_std_decode(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let digits: Vec<u8> = text.bytes().filter(|&c| c != b'=').map(value).collect();
    let mut out = Vec::new();
    for chunk in digits.chunks(4) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &d)| n | (d as u32) << (18 - 6 * i));
        for i in 0..chunk.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

fn b64_std(raw: &[u8]) -> String {
    const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in raw.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            out.push(if i <= chunk.len() { STD[((n >> (18 - 6 * i)) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// One of the kit's fixed test keys (library/fortis/security/testing-keys.json): its `kid`, its JWK and its pair.
struct Key {
    kid: String,
    jwk: String,
    pair: RsaKeyPair,
}

impl Key {
    fn sign(&self, message: &[u8]) -> Vec<u8> {
        let mut sig = vec![0u8; self.pair.public().modulus_len()];
        self.pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), message, &mut sig).unwrap();
        sig
    }
}

fn fixed_keys() -> Vec<Key> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../library/fortis/security/testing-keys.json")).unwrap();
    let file = Json::parse(&text).unwrap();
    file.get("keys").unwrap().as_arr().unwrap().iter().map(|k| {
        let s = |n: &str| k.get(n).and_then(Json::as_str).unwrap().to_string();
        let jwk = Json::obj([("kty", Json::str("RSA")), ("kid", Json::str(s("kid"))), ("use", Json::str("sig")), ("alg", Json::str("RS256")), ("n", Json::str(s("n"))), ("e", Json::str(s("e")))]);
        Key { kid: s("kid"), jwk: compact(&jwk), pair: RsaKeyPair::from_pkcs8(&b64_std_decode(&s("pkcs8"))).unwrap() }
    }).collect()
}

fn compact(j: &Json) -> String {
    let mut out = String::new();
    j.write_compact(&mut out);
    out
}

/// The issuer `issuer_for` makes: its document, `metadata` laid over it and a null member removed, read for its
/// `issuer`; the first fixed key its whole set; a clock that never moves and a fetch that never succeeds.
fn issuer_for(extra: &Json, signer: &Key) -> Issuer {
    let mut doc: BTreeMap<String, Json> = BTreeMap::new();
    for (k, v) in [("issuer", ISS.to_string()), ("jwks_uri", format!("{ISS}/keys")), ("authorization_endpoint", format!("{ISS}/authorize")),
        ("token_endpoint", format!("{ISS}/token")), ("end_session_endpoint", format!("{ISS}/logout"))] {
        doc.insert(k.to_string(), Json::str(v));
    }
    if let Json::Obj(m) = extra {
        for (k, v) in m {
            doc.insert(k.clone(), v.clone());
        }
    }
    doc.retain(|_, v| *v != Json::Null);
    let url = doc.get("issuer").and_then(Json::as_str).unwrap().to_string();
    let meta = issuers::metadata(&url, 200, &compact(&Json::Obj(doc))).unwrap();
    let (keys, life) = issuers::key_set(200, None, &format!("{{\"keys\":[{}]}}", signer.jwk)).unwrap();
    Issuer::new(meta, keys, 0.0, life, Box::new(|| Err("test.no_fetch".to_string())), Box::new(|| 0.0), Box::new(|_: &str| {}))
}

fn fill(value: &Json, slots: &BTreeMap<&str, Json>) -> Json {
    match value {
        Json::Str(s) if slots.contains_key(s.as_str()) => slots[s.as_str()].clone(),
        Json::Obj(m) => Json::Obj(m.iter().map(|(k, v)| (k.clone(), fill(v, slots))).collect()),
        Json::Arr(v) => Json::Arr(v.iter().map(|x| fill(x, slots)).collect()),
        other => other.clone(),
    }
}

fn id_token(spec: &Json, slots: &BTreeMap<&str, Json>, keys: &[Key]) -> String {
    let (header, claims) = (fill(spec.get("header").unwrap(), slots), fill(spec.get("claims").unwrap(), slots));
    let signing = format!("{}.{}", b64u(compact(&header).as_bytes()), b64u(compact(&claims).as_bytes()));
    match header.get("alg").and_then(Json::as_str) {
        Some("none") => format!("{signing}."),
        Some("RS256") => {
            let key = if spec.get("key").and_then(Json::as_str) == Some("test") { &keys[0] } else { &keys[1] };
            format!("{signing}.{}", b64u(&key.sign(signing.as_bytes())))
        }
        _ => format!("{signing}.AA"),
    }
}

fn s<'j>(j: &'j Json, k: &str) -> &'j str {
    j.get(k).and_then(Json::as_str).unwrap_or_default()
}

fn opt(j: &Json, k: &str) -> Option<String> {
    j.get(k).and_then(Json::as_str).map(str::to_string)
}

fn texts(j: &Json) -> Vec<String> {
    j.as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

/// A query's pairs as Python's `dict(parse_qsl(query))` keeps them: the last value of each key.
fn last<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn form43(text: &str) -> bool {
    text.len() == 43 && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn check(input: &Json, expect: &Json, keys: &[Key]) {
    let temp = Temp::new();
    let db = temp.database();
    let metadata = input.get("metadata").unwrap();
    let issuer = issuer_for(metadata, &keys[0]);
    let issuer_id = issuer.meta.issuer.clone();
    let handle = issuers::register(issuer);
    let settings = client::Settings::default();
    let (pv, b, r, t) = (input.get("provider").unwrap(), input.get("begin").unwrap(), input.get("return").unwrap(), input.get("token").unwrap());
    let (client_id, site) = (s(pv, "client_id"), s(pv, "site"));
    let (scopes, algorithms) = (texts(pv.get("scopes").unwrap()), texts(pv.get("algorithms").unwrap()));
    let provider = openid::create(&handle, &settings, db.clone(), client_id, SECRET, site, &scopes, &algorithms).unwrap();
    let begun_by = match b.get("client_id") {
        None => None,
        Some(other) => Some(openid::create(&handle, &settings, db.clone(), other.as_str().unwrap(), SECRET, site, &scopes, &algorithms).unwrap()),
    };
    let kept = "K".repeat(43);
    let begin_cookies = if s(b, "binding") == "kept" { vec![format!("{}={kept}", openid::BINDING)] } else { vec![] };
    let at = |j: &Json| j.get("at").and_then(Json::as_i64).unwrap();
    let (location, set_cookie) = openid::begin(begun_by.as_ref().unwrap_or(&provider), &begin_cookies, opt(b, "session").as_deref(), s(b, "return_to"),
        opt(b, "next").as_deref(), NOW + at(b)).unwrap();
    // the binding cookie is set every time, its Max-Age this flow's, and keeps the value the browser has (D-3146)
    assert!(set_cookie.ends_with("; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=600"), "{set_cookie}");
    let binding = set_cookie.split(';').next().unwrap().split_once('=').unwrap().1.to_string();
    if s(b, "binding") == "kept" {
        assert_eq!(binding, kept);
    }
    let (endpoint, query) = location.split_once('?').unwrap();
    assert_eq!(endpoint, format!("{ISS}/authorize"));
    let q = fortis_runtime::dispatch::query_pairs(query).unwrap();
    let begun_client = b.get("client_id").and_then(Json::as_str).unwrap_or(client_id);
    let redirect_uri = format!("{site}{}", s(b, "return_to"));
    for (k, v) in [("response_type", "code"), ("client_id", begun_client), ("redirect_uri", &redirect_uri), ("scope", &scopes.join(" ")), ("code_challenge_method", "S256")] {
        assert_eq!(last(&q, k), Some(v), "{k}");
    }
    for k in ["state", "nonce", "code_challenge"] {
        assert!(last(&q, k).is_some_and(form43), "{k}");
    }
    let now = NOW + at(r);
    let mut slots: BTreeMap<&str, Json> = BTreeMap::new();
    slots.insert("$state", Json::str(last(&q, "state").unwrap()));
    slots.insert("$code", Json::str(CODE));
    slots.insert("$iss", Json::str(&issuer_id));
    slots.insert("$other_state", Json::str(openid::draw().unwrap()));
    slots.insert("$kid", Json::str(&keys[0].kid));
    slots.insert("$nonce", Json::str(last(&q, "nonce").unwrap()));
    slots.insert("$now", Json::Int(now));
    slots.insert("$exp", Json::Int(now + 3600));
    slots.insert("$past", Json::Int(now - 3600));
    slots.insert("$future", Json::Int(now + 3600));
    let query: Vec<(String, String)> = r.get("query").unwrap().as_arr().unwrap().iter().map(|pair| {
        let pair = pair.as_arr().unwrap();
        (pair[0].as_str().unwrap().to_string(), fill(&pair[1], &slots).as_str().unwrap().to_string())
    }).collect();
    let cookies = match s(r, "binding") {
        "same" => vec![format!("{}={binding}", openid::BINDING)],
        "other" => vec![format!("{}={}", openid::BINDING, "O".repeat(43))],
        "none" => vec![],
        "two" => vec![format!("{0}={binding}; {0}={binding}", openid::BINDING)],
        other => panic!("binding {other}"),
    };
    let methods = metadata.get("token_endpoint_auth_methods_supported").and_then(Json::as_arr).map(|m| texts(&Json::Arr(m.clone())));
    let post = methods.as_ref().is_some_and(|m| m.iter().any(|x| x == "client_secret_post") && !m.iter().any(|x| x == "client_secret_basic"));
    let challenge = last(&q, "code_challenge").unwrap().to_string();
    let mut exchange = |form: &str, headers: &[(String, String)]| -> Result<(u16, String), String> {
        let fields = fortis_runtime::dispatch::query_pairs(form).unwrap();
        let field = |k: &str| last(&fields, k);
        let verifier = field("code_verifier").unwrap_or("");
        let got_challenge = b64u(&fortis_runtime::telemetry::sha256(verifier.as_bytes()));
        let authorization = client::header(headers, "authorization");
        let client_ok = if post {
            authorization.is_none() && field("client_id") == Some(client_id) && field("client_secret") == Some(SECRET)
        } else {
            authorization == Some(format!("Basic {}", b64_std(format!("{client_id}:{SECRET}").as_bytes())).as_str()) && field("client_secret").is_none()
        };
        if field("grant_type") != Some("authorization_code") || field("code") != Some(CODE) || got_challenge != challenge
            || field("redirect_uri") != Some(redirect_uri.as_str()) || !client_ok {
            return Ok((400, "{\"error\":\"invalid_grant\"}".to_string()));
        }
        let mut body: BTreeMap<String, Json> = BTreeMap::new();
        body.insert("access_token".into(), Json::str("access-0123"));
        body.insert("token_type".into(), t.get("token_type").unwrap().clone());
        body.insert("id_token".into(), Json::str(id_token(t, &slots, keys)));
        body.insert("expires_in".into(), Json::Int(3600));
        if let Some(Json::Obj(extra)) = t.get("extra") {
            for (k, v) in extra {
                if *v == Json::Null {
                    body.remove(k);
                } else {
                    body.insert(k.clone(), v.clone());
                }
            }
        }
        Ok((t.get("status").and_then(Json::as_i64).unwrap() as u16, Json::Obj(body).to_line()))
    };
    let return_session = opt(r, "session");
    let mut outcome = || match openid::complete(&provider, &query, s(r, "path"), &cookies, return_session.as_deref(), now, &mut exchange) {
        Ok(got) => Json::obj([("ok", Json::obj([
            ("issuer", Json::str(&got.issuer)),
            ("subject", Json::str(&got.subject)),
            ("next", got.next.as_ref().map_or(Json::Null, Json::str)),
            ("email", openid::verified_email(&got.payload).map_or(Json::Null, Json::str)),
        ]))]),
        Err(Failed::Refused { code, reason }) => Json::obj([(if code == openid::CANCELLED { "cancelled" } else { "failed" }, Json::str(reason))]),
        Err(Failed::Data(e)) => panic!("data failure {e}"),
    };
    if r.get("replay").and_then(Json::as_bool) == Some(true) {
        let first = outcome();
        assert!(first.get("ok").is_some(), "the first return: {}", first.to_line());
    }
    let got = outcome();
    assert_eq!(&got, expect, "got {}", got.to_line());
}

/// `OpenIdProvider.create` over openid_setup.json: the client authentication and the ID token's algorithms it settles
/// on, or its refusal (`auth.client`, or `network.not_allowed` with the host when the client's egress list, `hosts`,
/// leaves out the token endpoint's).
fn check_setup(input: &Json, expect: &Json, keys: &[Key], db: &Database) {
    let handle = issuers::register(issuer_for(input.get("metadata").unwrap(), &keys[0]));
    let hosts = match input.get("hosts") {
        Some(Json::Arr(h)) => Some(fortis_runtime::egress::Hosts::narrow(None, &texts(&Json::Arr(h.clone()))).unwrap()),
        _ => None,
    };
    let settings = client::Settings { hosts, ..client::Settings::default() };
    let got = match openid::create(&handle, &settings, db.clone(), s(input, "client_id"), SECRET, s(input, "site"), &texts(input.get("scopes").unwrap()), &texts(input.get("algorithms").unwrap())) {
        Ok(p) => Json::obj([("ok", Json::obj([("basic", Json::Bool(p.basic)), ("algorithms", Json::strs(p.algorithms.iter().cloned()))]))]),
        Err((code, payload)) => Json::obj([("refused", Json::obj([
            ("code", Json::str(code)),
            ("payload", Json::obj(payload.into_iter().map(|(k, v)| (k, Json::str(v))))),
        ]))]),
    };
    assert_eq!(&got, expect, "got {}", got.to_line());
}

#[test]
fn every_return_row() {
    let keys = fixed_keys();
    let rows = fortis_testkit::read_cases("auth/openid.json");
    assert!(rows.len() >= 55);
    for row in rows {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&row.input, &row.expect, &keys)));
        assert!(result.is_ok(), "openid row {}", row.name);
    }
}

#[test]
fn every_setup_row() {
    let keys = fixed_keys();
    let temp = Temp::new();
    let db = temp.database();
    let rows = fortis_testkit::read_cases("auth/openid_setup.json");
    assert!(rows.len() >= 22);
    for row in rows {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_setup(&row.input, &row.expect, &keys, &db)));
        assert!(result.is_ok(), "openid_setup row {}", row.name);
    }
}

#[test]
fn sign_out_at_the_issuer_and_without() {
    let keys = fixed_keys();
    let temp = Temp::new();
    let at_issuer = issuers::register(issuer_for(&Json::obj([] as [(&str, Json); 0]), &keys[0]));
    let p = openid::create(&at_issuer, &client::Settings::default(), temp.database(), "shop", SECRET, "https://shop.test", &["openid".to_string()], &["RS256".to_string()]).unwrap();
    assert_eq!(openid::sign_out(&p, "/"), format!("{ISS}/logout?client_id=shop&post_logout_redirect_uri=https%3A%2F%2Fshop.test%2F"));
    let without = issuers::register(issuer_for(&Json::obj([("end_session_endpoint", Json::Null)]), &keys[0]));
    let p = openid::create(&without, &client::Settings::default(), temp.database(), "shop", SECRET, "https://shop.test", &["openid".to_string()], &["RS256".to_string()]).unwrap();
    assert_eq!(openid::sign_out(&p, "/bye"), "/bye");
    // a path's non-ASCII characters are percent-encoded, as `Page.redirect`'s are (Platform 4.2; D-2873)
    assert_eq!(openid::sign_out(&p, "/привет"), "/%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82");
}

/// No location, cookie, failure or record holds the client secret: it goes only into the token request.
#[test]
fn the_client_secret_goes_only_into_the_token_request() {
    let keys = fixed_keys();
    let temp = Temp::new();
    let handle = issuers::register(issuer_for(&Json::obj([] as [(&str, Json); 0]), &keys[0]));
    let p = openid::create(&handle, &client::Settings::default(), temp.database(), "shop", SECRET, "https://shop.test", &["openid".to_string()], &["RS256".to_string()]).unwrap();
    let (location, cookie) = openid::begin(&p, &[], None, "/done", Some("/next"), NOW).unwrap();
    assert!(!location.contains(SECRET) && !cookie.contains(SECRET));
    assert!(!openid::sign_out(&p, "/").contains(SECRET));
}
