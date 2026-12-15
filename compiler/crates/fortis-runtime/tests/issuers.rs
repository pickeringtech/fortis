//! Issuers for `fortis.security.issuers` (Platform 8.2; design-auth 0.2; X-1417): the URL rule, the discovery document,
//! the key set and its freshness and rotation, over the tables `tests/python/authentication/test_issuers.py` reads
//! with the same harness rules (tests/cases/auth/discovery.json, jwks.json, rotation.json).
use std::sync::{Arc, Mutex};

use fortis_runtime::issuers::{self, Issuer, Jwk, Material, Metadata};
use fortis_testkit::Json;

fn s(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or_default().to_string()
}

fn opt_text(v: &Option<String>) -> Json {
    v.as_ref().map_or(Json::Null, Json::str)
}

fn check_discovery(input: &Json, expect: &Json) {
    let got = match s(input, "op").as_str() {
        "url" => Json::Bool(issuers::url_ok(&s(input, "url"), false)),
        "discovery_url" => Json::str(issuers::discovery_url(&s(input, "url"))),
        "metadata" => {
            let status = input.get("status").and_then(Json::as_i64).unwrap() as u16;
            match issuers::metadata(&s(input, "url"), status, &s(input, "body")) {
                Err(c) => Json::obj([("fail", Json::str(c))]),
                Ok(m) => Json::obj([("ok", Json::obj([
                    ("issuer", Json::str(&m.issuer)),
                    ("jwks_uri", Json::str(&m.jwks_uri)),
                    ("authorization_endpoint", opt_text(&m.authorization_endpoint)),
                    ("token_endpoint", opt_text(&m.token_endpoint)),
                    ("end_session_endpoint", opt_text(&m.end_session_endpoint)),
                    ("iss_parameter", Json::Bool(m.iss_parameter)),
                ]))]),
            }
        }
        other => panic!("unknown op {other}"),
    };
    assert_eq!(&got, expect, "got {}", got.to_line());
}

fn check_keys(input: &Json, expect: &Json) {
    let status = input.get("status").and_then(Json::as_i64).unwrap() as u16;
    let cache = input.get("cache_control").and_then(Json::as_str);
    let got = match issuers::key_set(status, cache, &s(input, "body")) {
        Err(c) => Json::obj([("fail", Json::str(c))]),
        Ok((keys, life)) => Json::obj([("ok", Json::obj([
            ("keys", Json::Arr(keys.iter().map(|k| Json::Arr(vec![opt_text(&k.kid), Json::str(k.kty), opt_text(&k.alg)])).collect())),
            ("lifetime", Json::Int(life)),
        ]))]),
    };
    assert_eq!(&got, expect, "got {}", got.to_line());
}

/// Keys that name `kids`, as the harness makes them: their material is never used.
fn dummy(kids: &Json) -> Vec<Jwk> {
    kids.as_arr().unwrap().iter().map(|k| Jwk { kid: k.as_str().map(str::to_string), kty: "RSA", alg: None, material: Material::Rsa { n: vec![3], e: vec![1, 0, 1] } }).collect()
}

/// A token whose header names `kid` (or no `kid`); `<malformed>` gives one whose header cannot be read. The header is
/// Python's `json.dumps` of it, as the Python harness writes it.
fn token(kid: &Json) -> String {
    let header = match kid.as_str() {
        Some("<malformed>") => return "not-a-token".to_string(),
        Some(k) => format!("{{\"alg\": \"RS256\", \"kid\": {}}}", fortis_runtime::json::quoted(k)),
        None => "{\"alg\": \"RS256\"}".to_string(),
    };
    format!("{}.e30.AA", fortis_runtime::json::base64url_encode(header.as_bytes()))
}

fn check_rotation(input: &Json, expect: &Json) {
    let now = Arc::new(Mutex::new(0.0f64));
    let answer: Arc<Mutex<Option<Json>>> = Arc::new(Mutex::new(None));
    let fetched = Arc::new(Mutex::new(false));
    let warned: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let (a, f) = (answer.clone(), fetched.clone());
    let fetch = Box::new(move || {
        *f.lock().unwrap() = true;
        match a.lock().unwrap().clone() {
            None => Err("test.unexpected_fetch".to_string()),
            Some(got) => match got.get("fail") {
                Some(code) => Err(code.as_str().unwrap().to_string()),
                None => Ok((dummy(got.get("kids").unwrap()), got.get("lifetime").and_then(Json::as_i64).unwrap())),
            },
        }
    });
    let n = now.clone();
    let w = warned.clone();
    let meta = Metadata { issuer: "https://id.example".into(), jwks_uri: "https://id.example/keys".into(), ..Metadata::default() };
    let first = input.get("initial").unwrap();
    let issuer = Issuer::new(meta, dummy(first.get("kids").unwrap()), 0.0, first.get("lifetime").and_then(Json::as_i64).unwrap(), fetch,
        Box::new(move || *n.lock().unwrap()), Box::new(move |r: &str| w.lock().unwrap().push(r.to_string())));
    let mut got = Vec::new();
    for step in input.get("steps").unwrap().as_arr().unwrap() {
        *now.lock().unwrap() = step.get("at").and_then(Json::as_i64).unwrap() as f64;
        *answer.lock().unwrap() = step.get("answer").cloned();
        *fetched.lock().unwrap() = false;
        warned.lock().unwrap().clear();
        // a bearer token's refresh (`Tokens.refreshIssued`), so at most 8 KiB is read; `pad` lengthens the token
        let pad = "A".repeat(step.get("pad").and_then(Json::as_i64).unwrap_or(0) as usize);
        let result = issuer.refresh(&format!("{}{pad}", token(step.get("kid").unwrap_or(&Json::Null))), fortis_runtime::auth::MAX_TOKEN);
        let first_warning = warned.lock().unwrap().first().cloned();
        got.push(Json::obj([
            ("fetched", Json::Bool(*fetched.lock().unwrap())),
            ("result", result.map_or(Json::Null, Json::str)),
            ("warned", first_warning.map_or(Json::Null, Json::str)),
            ("kids", Json::Arr(issuer.held().keys.iter().map(|k| opt_text(&k.kid)).collect())),
        ]));
    }
    let got = Json::Arr(got);
    assert_eq!(&got, expect, "got {}", got.to_line());
}

fn names(path: &str) -> Vec<String> {
    fortis_testkit::read_cases(path).into_iter().map(|r| r.name).collect()
}

#[test]
fn every_discovery_row() {
    for r in fortis_testkit::read_cases("auth/discovery.json") {
        let result = std::panic::catch_unwind(|| check_discovery(&r.input, &r.expect));
        assert!(result.is_ok(), "discovery row {}", r.name);
    }
    assert!(names("auth/discovery.json").len() >= 50);
}

#[test]
fn every_key_set_row() {
    for r in fortis_testkit::read_cases("auth/jwks.json") {
        let result = std::panic::catch_unwind(|| check_keys(&r.input, &r.expect));
        assert!(result.is_ok(), "jwks row {}", r.name);
    }
}

#[test]
fn every_rotation_row() {
    for r in fortis_testkit::read_cases("auth/rotation.json") {
        let result = std::panic::catch_unwind(|| check_rotation(&r.input, &r.expect));
        assert!(result.is_ok(), "rotation row {}", r.name);
    }
}

#[test]
fn no_record_or_failure_holds_a_token() {
    let warned: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let w = warned.clone();
    let meta = Metadata { issuer: "https://id.example".into(), jwks_uri: "https://id.example/keys".into(), ..Metadata::default() };
    let issuer = Issuer::new(meta, dummy(&Json::Arr(vec![Json::str("a")])), 0.0, 300, Box::new(|| Err("network.unreachable".to_string())),
        Box::new(|| 1e6), Box::new(move |r: &str| w.lock().unwrap().push(r.to_string())));
    assert_eq!(issuer.refresh(&token(&Json::str("canary-kid-0123456789")), fortis_runtime::auth::MAX_TOKEN), Some(issuers::UNAVAILABLE));
    assert_eq!(*warned.lock().unwrap(), vec!["network.unreachable".to_string()]);
}

/// A one-way signal between the test's threads.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Gate {
    fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }

    /// Whether it opened within `secs`.
    fn wait(&self, secs: u64) -> bool {
        let (open, _) = self.0 .1.wait_timeout_while(self.0 .0.lock().unwrap(), std::time::Duration::from_secs(secs), |o| !*o).unwrap();
        *open
    }
}

fn kids(names: &[&str]) -> Json {
    Json::Arr(names.iter().map(|k| Json::str(*k)).collect())
}

/// An issuer holding `a`, at monotonic second 10, whose fetch signals `started`, waits for `release`, counts itself in
/// `fetches` and answers `a` and `b`.
fn held_up(started: &Gate, release: &Gate, fetches: &Arc<Mutex<usize>>) -> Arc<Issuer> {
    let (s, r, f) = (started.clone(), release.clone(), fetches.clone());
    let fetch = Box::new(move || -> issuers::Fetched {
        *f.lock().unwrap() += 1;
        s.open();
        r.wait(10);
        Ok((dummy(&kids(&["a", "b"])), 3600))
    });
    let meta = Metadata { issuer: "https://id.example".into(), jwks_uri: "https://id.example/keys".into(), ..Metadata::default() };
    Arc::new(Issuer::new(meta, dummy(&kids(&["a"])), 0.0, 3600, fetch, Box::new(|| 10.0), Box::new(|_: &str| {})))
}

/// The fetch runs without the issuer's lock (D-3145): while one token's fetch is under way, a token whose key the set
/// holds is refreshed and verified at once.
#[test]
fn a_fetch_under_way_holds_up_no_check_of_a_held_key() {
    let (started, release, fetches) = (Gate::default(), Gate::default(), Arc::new(Mutex::new(0)));
    let issuer = held_up(&started, &release, &fetches);
    let i = issuer.clone();
    let fetching = std::thread::spawn(move || i.refresh(&token(&Json::str("b")), fortis_runtime::auth::MAX_TOKEN));
    assert!(started.wait(10));
    let begun = std::time::Instant::now();
    assert_eq!(issuer.refresh(&token(&Json::str("a")), fortis_runtime::auth::MAX_TOKEN), None);
    let never = |_: &fortis_runtime::auth::Key, _: &[u8], _: &[u8]| false;
    assert!(issuer.verify(never, &token(&Json::str("a")), "shop", &["RS256".to_string()], 0).is_err());
    assert!(begun.elapsed() < std::time::Duration::from_secs(1), "a held key's check waited {:?}", begun.elapsed());
    assert!(!fetching.is_finished());
    release.open();
    assert_eq!(fetching.join().unwrap(), None);
    let held: Vec<Option<String>> = issuer.held().keys.into_iter().map(|k| k.kid).collect();
    assert_eq!(held, vec![Some("a".to_string()), Some("b".to_string())]);
}

/// Single flight (D-3145): a second token whose `kid` the set lacks waits for the fetch under way and starts no other.
#[test]
fn one_fetch_at_a_time_and_a_token_it_may_serve_waits_for_it() {
    let (started, release, fetches) = (Gate::default(), Gate::default(), Arc::new(Mutex::new(0)));
    let issuer = held_up(&started, &release, &fetches);
    let (i1, i2) = (issuer.clone(), issuer.clone());
    let first = std::thread::spawn(move || i1.refresh(&token(&Json::str("b")), fortis_runtime::auth::MAX_TOKEN));
    assert!(started.wait(10));
    let second = std::thread::spawn(move || i2.refresh(&token(&Json::str("b")), fortis_runtime::auth::MAX_TOKEN));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!second.is_finished(), "the second token went on without the fetch under way");
    release.open();
    assert_eq!((first.join().unwrap(), second.join().unwrap()), (None, None));
    assert_eq!(*fetches.lock().unwrap(), 1);
}

/// The `kid`s a fetch did not find are remembered for UNKNOWN_KID_COOLDOWN, at most MISSING_MAX of them.
#[test]
fn the_kids_remembered_missing_are_bounded() {
    let now = Arc::new(Mutex::new(0.0f64));
    let n = now.clone();
    let meta = Metadata { issuer: "https://id.example".into(), jwks_uri: "https://id.example/keys".into(), ..Metadata::default() };
    let issuer = Issuer::new(meta, dummy(&kids(&["a"])), 0.0, 86_400, Box::new(|| -> issuers::Fetched { Ok((dummy(&kids(&["a"])), 86_400)) }),
        Box::new(move || *n.lock().unwrap()), Box::new(|_: &str| {}));
    for i in 0..100 {
        *now.lock().unwrap() = 10.0 + i as f64 * issuers::UNKNOWN_KID_BACKOFF;
        issuer.refresh(&token(&Json::str(&format!("bogus-{i}"))), fortis_runtime::auth::MAX_TOKEN);
        assert!(issuer.held().missing.len() <= issuers::MISSING_MAX);
    }
    let mut missing: Vec<String> = issuer.held().missing.into_iter().map(|(k, _)| k).collect();
    missing.sort();
    let mut expected: Vec<String> = (90..100).map(|i| format!("bogus-{i}")).collect();
    expected.sort();
    assert_eq!(missing, expected);
}
