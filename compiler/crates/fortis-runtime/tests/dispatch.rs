//! Platform 4.1, 4.2, 4.5 (v0.3 R5, R10, R11, R20; X-920 to X-922): the request dispatcher on request/response rows,
//! with a backend whose handlers the row describes; `tests/python/http_kit/test_dispatch.py` reads the same table.
use fortis_runtime::dispatch::*;
use fortis_runtime::json;
use fortis_runtime::metrics::Registry;
use fortis_testkit::Json;

fn text(j: &Json) -> String {
    j.as_str().unwrap().to_string()
}

fn opt(j: &Json) -> Option<i128> {
    match j {
        Json::Int(v) => Some(*v as i128),
        _ => None,
    }
}

fn truth(j: Option<&Json>) -> bool {
    matches!(j, Some(Json::Bool(true)))
}

fn domain(j: &Json) -> Domain {
    if let Some(r) = j.get("int") {
        let r = r.as_arr().unwrap();
        Domain::Int(opt(&r[0]), opt(&r[1]))
    } else if j.get("bool").is_some() {
        Domain::Bool
    } else if let Some(vs) = j.get("enum") {
        Domain::Enum(vs.as_arr().unwrap().iter().map(text).collect())
    } else {
        let r = j.get("string").unwrap().as_arr().unwrap();
        Domain::Str(opt(&r[0]), opt(&r[1]))
    }
}

fn route(j: &Json) -> Route {
    let segments = j.get("segments").unwrap().as_arr().unwrap().iter().map(|s| {
        let s = s.as_arr().unwrap();
        if text(&s[0]) == "literal" { Segment::Literal(text(&s[1])) } else { Segment::Param(text(&s[1]), domain(&s[2])) }
    }).collect();
    let params = j.get("params").unwrap().as_arr().unwrap().iter().map(|p| Param {
        name: text(p.get("name").unwrap()),
        place: match text(p.get("place").unwrap()).as_str() { "context" => Place::Context, "who" => Place::Who, "path" => Place::Path, "query" => Place::Query, _ => Place::Body },
        scalar: match text(p.get("scalar").unwrap()).as_str() { "int" => Scalar::Int, "bool" => Scalar::Bool, "text" => Scalar::Text, _ => Scalar::Json },
        optional: truth(p.get("optional")),
        whole: truth(p.get("whole")),
        lenient: truth(p.get("lenient")),
    }).collect();
    let pairs = |k: &str| -> Vec<(String, u16)> { j.get(k).unwrap().as_arr().unwrap().iter().map(|x| { let x = x.as_arr().unwrap(); (text(&x[0]), opt(&x[1]).unwrap() as u16) }).collect() };
    Route {
            limits: Default::default(), page: false, upload: false,
        method: text(j.get("method").unwrap()),
        template: text(j.get("template").unwrap()),
        segments,
        kind: match text(j.get("kind").unwrap()).as_str() { "health" => Kind::Health, "ready" => Kind::Ready, "metrics" => Kind::Metrics, _ => Kind::Handler },
        params,
        status: opt(j.get("status").unwrap()).unwrap() as u16,
        responses: pairs("responses"),
        failures: pairs("failures"),
        auth: truth(j.get("auth")),
        // `scopes:`, those the credential must all hold (X-1417; http/scopes.json)
        scopes: j.get("scopes").and_then(Json::as_arr).map(|a| a.iter().map(text).collect()).unwrap_or_default(),
    }
}

struct Mock<'a> {
    data: &'a Json,
    routes: &'a [Route],
    lenient: Vec<bool>,
}

impl Handlers for Mock<'_> {
    fn page(&self, _route: usize) -> bool { truth(self.data.get("page")) }
    fn page_endpoint(&mut self, route: usize) -> bool { self.page(route) }
    fn form(&self, route: usize, param: usize) -> bool { truth(self.data.get("form")) && self.routes[route].params[param].place == Place::Body }
    fn body_limit(&self, _route: usize) -> usize { self.data.get("body_limit").and_then(Json::as_i64).map_or(usize::MAX, |n| n as usize) }
    type Value = String;
    type Identity = String;
    /// the row's `identity` is the caller its credentials name
    fn authenticate(&mut self, _credentials: &[(String, String)]) -> Result<String, String> {
        self.data.get("identity").and_then(|i| i.as_str()).map(|i| i.to_string()).ok_or_else(|| "auth.missing".to_string())
    }
    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<String, json::Invalid> {
        self.lenient.push(lenient);
        if let Some(code) = self.data.get("decode_fail").unwrap().get(&format!("{route}.{param}")) {
            let code: &'static str = Box::leak(text(code).into_boxed_str());
            return Err(json::Invalid { code, detail: "refused".into() });
        }
        Ok(json.to_string())
    }
    fn granted(&mut self, _route: usize, who: &String) -> bool {
        self.data.get("granted").unwrap().as_arr().unwrap().iter().any(|g| text(g) == *who)
    }
    fn call(&mut self, route: usize, args: Vec<Arg<String, String>>, request_id: &str, template: &str) -> Result<Body, Failed> {
        let h = self.data.get("handlers").unwrap().get(&route.to_string()).unwrap();
        if let Some(code) = h.get("fail") {
            // `coerced`: the failure is that parameter's coercion's, which the handler never saw (LR 8.5)
            return Err(match h.get("coerced") {
                Some(p) => Failed::coerced(&text(p), text(code)),
                None => text(code).into(),
            });
        }
        if truth(h.get("empty")) {
            return Ok(Body { variant: None, json: None, ..Body::default() });
        }
        if let Some(j) = h.get("json") {
            return Ok(Body { variant: h.get("variant").and_then(|v| v.as_str()).map(|v| v.to_string()), json: Some(text(j)), problem: truth(h.get("problem")), html: truth(h.get("html")), location: h.get("location").and_then(Json::as_str).map(str::to_string), download: None, cookie: None });
        }
        let mut parts: Vec<String> = self.routes[route].params.iter().zip(args).map(|(p, a)| {
            let v = match a {
                Arg::Context => format!("\"<context {request_id} {template}>\""),
                Arg::Who(i) => format!("\"{i}\""),
                Arg::Absent => "null".to_string(),
                Arg::Value(v) => v,
            };
            format!("\"{}\":{v}", p.name)
        }).collect();
        if h.as_str() == Some("echo_lenient") {
            parts.push(format!("\"lenient\":[{}]", self.lenient.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(",")));
        }
        Ok(Body { variant: None, json: Some(format!("{{{}}}", parts.join(","))), ..Body::default() })
    }
    fn ready(&mut self) -> bool {
        truth(self.data.get("ready"))
    }
    fn now_ns(&mut self) -> i128 {
        0
    }
}

fn check(input: &Json, expect: &Json) {
    let routes: Vec<Route> = input.get("routes").unwrap().as_arr().unwrap().iter().map(route).collect();
    let registry = Registry::new();
    // the process's start, which a served `/metrics` ends with (X-1412)
    registry.set_started_ns(input.get("started_ns").and_then(Json::as_i64).unwrap_or(0) as i128);
    let phase = match text(input.get("phase").unwrap()).as_str() { "starting" => Phase::Starting, "stopping" => Phase::Stopping, _ => Phase::Serving };
    let host = Host { routes: &routes, phase, authenticator: truth(input.get("authenticator")), metrics: &registry };
    let q = input.get("request").unwrap();
    let req = Request {
        secure: false,
        method: text(q.get("method").unwrap()),
        target: text(q.get("target").unwrap()),
        headers: q.get("headers").unwrap().as_arr().unwrap().iter().map(|h| { let h = h.as_arr().unwrap(); (text(&h[0]), text(&h[1])) }).collect(),
        body: text(q.get("body").unwrap()),
        // what the host's authentication step found besides the caller: the credential's scopes, and whether an
        // issuer's key set could not be had (X-1417; http/scopes.json)
        scopes: input.get("credential_scopes").and_then(Json::as_arr).map(|a| a.iter().map(text).collect()).unwrap_or_default(),
        unavailable: truth(input.get("unavailable")),
        ..Request::default()
    };
    let identity = input.get("identity").and_then(|i| i.as_str()).map(|i| i.to_string());
    let mut mock = Mock { data: input, routes: &routes, lenient: vec![] };
    let out = dispatch(&host, &req, identity, &text(input.get("fresh_id").unwrap()), &mut mock);
    assert_eq!(out.response.status as i64, match expect.get("status") { Some(Json::Int(s)) => *s, _ => panic!() });
    let headers: Vec<(String, String)> = expect.get("headers").unwrap().as_arr().unwrap().iter().map(|h| { let h = h.as_arr().unwrap(); (text(&h[0]), text(&h[1])) }).collect();
    assert_eq!(out.response.headers, headers);
    assert_eq!(out.response.body, text(expect.get("body").unwrap()));
    assert_eq!(out.failure, expect.get("failure").and_then(|f| f.as_str()).map(|f| f.to_string()));
    assert_eq!(out.route, expect.get("route").and_then(|r| r.as_str()).unwrap_or(UNMATCHED));
    assert!(out.access.0.contains(&format!("\"status\":{}", out.response.status)), "{}", out.access.0);
    // a refusal's request record: its level, message, fields, request and route, or none (X-1417)
    if let Some(want) = expect.get("log") {
        let got = out.log.as_ref().map(|(json, _)| {
            let record = Json::parse(json).unwrap();
            let Json::Obj(m) = record else { panic!("a record is an object: {json}") };
            Json::Obj(m.into_iter().filter(|(k, _)| ["level", "message", "fields", "request", "route"].contains(&k.as_str())).collect())
        });
        assert_eq!(got.as_ref().unwrap_or(&Json::Null), want);
    }
}

fortis_testkit::case_tests!("http/dispatch.json", check;
    path_parameter,
    path_unsafe_integer,
    path_outside_domain_is_not_found,
    path_leading_zero_is_not_found,
    unknown_path,
    method_not_allowed,
    method_not_allowed_by_template,
    dot_segment,
    encoded_slash,
    empty_segment,
    trailing_slash,
    bad_percent,
    percent_decoded_segment,
    nfd_segment_reaches_parameter_in_nfc,
    nfd_request_matches_nfc_literal,
    nfc_request_matches_nfd_literal,
    fragment_ignored,
    body_fields_and_context,
    body_optional_absent,
    body_unknown_field,
    body_missing_field,
    body_not_json,
    body_value_refused,
    failure_mapped,
    failure_mapped_404,
    failure_unmapped,
    query_parameters,
    query_absent,
    query_unknown,
    query_repeated,
    query_not_integer,
    query_bad_percent,
    get_body_ignored,
    auth_granted,
    auth_denied,
    auth_missing_credential,
    auth_no_authenticator,
    auth_before_binding,
    health,
    ready_serving,
    ready_check_failing,
    ready_starting,
    ready_stopping,
    request_id_kept,
    request_id_header_case,
    request_id_too_long,
    request_id_with_space,
    enum_and_whole_body,
    enum_outside_domain,
    lenient_reaches_decoder,
    envelope_variant_status,
    envelope_found,
    string_domain_too_long,
    bool_path,
    empty_body_result,
    patch_unknown_body_member,
    metrics_exposition,
    coercion_failure_is_422_naming_the_parameter,
    coercion_failure_takes_the_status_failures_maps,
    coercion_failure_on_a_page_is_the_kits_page
);

// ---- the caller a host passes to `dispatch` (R19; X-929) -------------------------------------------------------------

/// An authenticator that names `alice` for the key `good`, refuses any other key and counts what it is asked.
struct Keys {
    asked: Vec<Vec<(String, String)>>,
}

impl Handlers for Keys {
    type Value = String;
    type Identity = String;
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<String, String> {
        self.asked.push(credentials.to_vec());
        match credentials.iter().find(|(k, _)| k == "x-api-key") {
            Some((_, v)) if v == "good" => Ok("alice".into()),
            Some(_) => Err("auth.unknown_key".into()),
            None => Err("auth.missing".into()),
        }
    }
    fn decode(&mut self, _route: usize, _param: usize, json: &str, _lenient: bool) -> Result<String, json::Invalid> {
        Ok(json.to_string())
    }
    fn granted(&mut self, _route: usize, _who: &String) -> bool {
        true
    }
    fn call(&mut self, _route: usize, _args: Vec<Arg<String, String>>, _request_id: &str, _template: &str) -> Result<Body, Failed> {
        Ok(Body { variant: None, json: Some("1".into()), ..Body::default() })
    }
    fn ready(&mut self) -> bool {
        true
    }
    fn now_ns(&mut self) -> i128 {
        0
    }
}

fn guarded(template: &str, auth: bool) -> Route {
    Route { method: "GET".into(), template: template.into(), segments: vec![Segment::Literal(template[1..].into())], kind: Kind::Handler, params: vec![], status: 200, responses: vec![], failures: vec![], auth, limits: Default::default(), page: false, upload: false, scopes: vec![] }
}

fn get(target: &str, headers: &[(&str, &str)]) -> Request {
    Request { secure: false, method: "GET".into(), target: target.into(), headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: String::new(), ..Request::default() }
}

#[test]
fn the_authenticator_is_asked_only_for_an_endpoint_with_auth_when_run_was_given_one() {
    let routes = vec![guarded("/orders", true), guarded("/about", false)];
    let registry = Registry::new();
    let mut keys = Keys { asked: vec![] };
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    let (who, refused) = authenticate(&host, &get("/about", &[("X-Api-Key", "good")]), "f", &mut keys);
    assert_eq!((who, refused), (None, None));
    let (who, refused) = authenticate(&host, &get("/nothing", &[("X-Api-Key", "good")]), "f", &mut keys);
    assert_eq!((who, refused), (None, None));
    assert!(keys.asked.is_empty(), "a public endpoint never asks, so it never logs a refused credential");
    let without = Host { authenticator: false, ..host };
    let (who, refused) = authenticate(&without, &get("/orders", &[("X-Api-Key", "good")]), "f", &mut keys);
    assert_eq!((who, refused), (None, None));
    assert!(keys.asked.is_empty());
}

#[test]
fn the_authenticator_is_given_the_requests_credentials_and_names_the_caller() {
    let routes = vec![guarded("/orders", true)];
    let registry = Registry::new();
    let mut keys = Keys { asked: vec![] };
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    let req = get("/orders#top", &[("X-Api-Key", "good"), ("Accept", "a"), ("accept", "b")]);
    let (who, refused) = authenticate(&host, &req, "f", &mut keys);
    assert_eq!((who.as_deref(), refused), (Some("alice"), None));
    assert_eq!(keys.asked, vec![credential_headers(&req.headers)]);
    let out = dispatch(&host, &req, who, "f", &mut keys);
    assert_eq!(out.response.status, 200);
}

#[test]
fn a_refusal_is_the_dispatchers_401_and_a_record_with_the_failure_code_alone() {
    let routes = vec![guarded("/orders", true)];
    let registry = Registry::new();
    let mut keys = Keys { asked: vec![] };
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    let req = get("/orders", &[("X-Api-Key", "a-key-that-must-never-be-logged"), ("X-Request-Id", "r-7")]);
    let (who, refused) = authenticate(&host, &req, "f", &mut keys);
    assert_eq!(who, None);
    let (json, text) = refused.expect("the refusal's record");
    let record = Json::parse(&json).unwrap();
    assert_eq!(record.get("kind").and_then(Json::as_str), Some("log"));
    assert_eq!(record.get("level").and_then(Json::as_str), Some("warn"));
    assert_eq!(record.get("message").and_then(Json::as_str), Some(REFUSED));
    assert_eq!(record.get("request").and_then(Json::as_str), Some("r-7"));
    assert_eq!(record.get("route").and_then(Json::as_str), Some("/orders"));
    assert_eq!(record.get("fields").and_then(|f| f.get("reason")).and_then(Json::as_str), Some("auth.unknown_key"));
    assert!(matches!(record.get("fields"), Some(Json::Obj(f)) if f.len() == 1), "the failure's code alone");
    assert!(!json.contains("a-key-that") && !text.contains("a-key-that"));
    let out = dispatch(&host, &req, who, "f", &mut keys);
    assert_eq!(out.response.status, 401);
    assert!(out.response.headers.contains(&("WWW-Authenticate".to_string(), "Bearer".to_string())));
    assert!(!out.response.body.contains("auth.unknown_key"), "the reason is logged, never sent");
}

mod web_responses {
use super::*;
fortis_testkit::case_tests!("forms/responses.json", check;
    html_success, html_declared_failure, html_unexpected_failure, html_redirect,
    form_raw_body, form_bad_encoding, form_wrong_media, form_body_limit
);
}

mod page_binding {
use super::*;
fortis_testkit::case_tests!("http/page_binding.json", check;
    page_ignores_next,
    page_ignores_tracking,
    head_page_ignores_next,
    csrf_only_body,
    csrf_only_encoded_key,
    csrf_extra_field,
    csrf_other_field,
    csrf_duplicate,
    csrf_malformed,
    empty_form_body,
    json_endpoint_csrf_only,
    json_query_stays_strict,
    page_post_query_stays_strict,
    page_bad_query_stays_invalid,
    get_page_declared_query,
    get_page_invalid_query,
    get_page_repeated_query,
    get_page_missing_query,
    head_page_declared_query,
    head_page_invalid_query,
    head_page_repeated_query,
    head_page_missing_query,
    get_page_form_type_body_ignored,
);
}

mod runtime_review {
use super::*;
fortis_testkit::case_tests!("http/runtime_review.json", check;
    body_unicode_00a0_absent,
    body_unicode_00a0_plain,
    body_unicode_3000_absent,
    body_unicode_3000_plain,
    body_unicode_2003_absent,
    body_unicode_2003_plain,
    body_unicode_000b_absent,
    body_unicode_000b_plain,
    body_unicode_000c_absent,
    body_unicode_000c_plain,
    body_unicode_0085_absent,
    body_unicode_0085_plain,
    body_unicode_2028_absent,
    body_unicode_2028_plain,
    body_json_space,
    body_json_tab,
    body_json_lf,
    body_json_cr,
    body_limit_post_empty,
    body_at_limit_post_empty,
    body_limit_post_bound,
    body_at_limit_post_bound,
    body_limit_put_empty,
    body_at_limit_put_empty,
    body_limit_put_bound,
    body_at_limit_put_bound,
    body_limit_patch_empty,
    body_at_limit_patch_empty,
    body_limit_patch_bound,
    body_at_limit_patch_bound,
    body_limit_before_invalid_json,
    ignored_body_limit_get,
    ignored_body_limit_head,
    ignored_body_limit_delete,
    explicit_head_precedes_get_page,
    head_falls_back_to_get_page,
    body_limit_utf8,
    body_at_limit_utf8
);
}

#[test]
fn expired_request_skips_authentication_and_bucket() {
    use fortis_runtime::request_limits::{self as limits, Buckets, Rate};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    let routes = vec![guarded("/test",true)];
    let registry = Registry::new();
    let mut keys = Keys { asked: vec![] };
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    let mut req=get("/test", &[("X-Api-Key","good")]);
    req.bucket=Some(Arc::new(Mutex::new(Buckets::default())));
    req.rates=vec![Rate { requests:1, per_ns:1_000_000_000 }];
    let _deadline=limits::activate(Some(Instant::now()-Duration::from_secs(1)));
    assert_eq!(authenticate(&host,&req,"r",&mut keys),(None,None));
    assert!(keys.asked.is_empty());
    let answer=preflight(&host,0,&routes[0],&req,Some(&"alice".to_string()),"r",&mut keys).unwrap();
    assert_eq!(answer.status,503);
    assert_eq!(req.bucket.unwrap().lock().unwrap().len(),0);
}

mod scopes {
use super::*;
// `scopes:` on the HTTP aspect (X-1417): the credential's scopes, the 403 naming the endpoint's, the issuer's 503, and
// a route without `scopes:` as in 1.0
fortis_testkit::case_tests!("http/scopes.json", check;
    scoped_credential_holds_the_scope,
    scoped_credential_lacks_the_scope,
    scoped_credential_holds_no_scopes,
    scoped_every_listed_scope_is_needed,
    scoped_every_listed_scope_held,
    scoped_scope_compared_whole_not_as_prefix,
    scoped_scope_compared_with_case,
    scoped_no_credential_is_401,
    scoped_without_authenticator_is_401,
    scoped_issuer_keys_unavailable_is_503,
    scope_then_rule_both_pass,
    scope_held_rule_refuses_as_in_1_0,
    scope_step_comes_before_the_rule,
    unscoped_rule_route_unchanged_401,
    unscoped_rule_route_unchanged_403,
    public_route_ignores_the_authentication_step,
);
}

// ---- the host's authentication step with scopes (X-1417) -------------------------------------------------------------

/// An authenticator whose key `good` names `alice` with the scope `orders:read`, whose key `gone` stands for an issuer
/// whose key set cannot be had, and which refuses any other.
struct Scoped;

impl Handlers for Scoped {
    type Value = String;
    type Identity = String;
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<String, String> {
        self.authenticate_scoped(credentials).map(|(who, _)| who)
    }
    fn authenticate_scoped(&mut self, credentials: &[(String, String)]) -> Result<(String, Vec<String>), String> {
        match credentials.iter().find(|(k, _)| k == "x-api-key").map(|(_, v)| v.as_str()) {
            Some("good") => Ok(("alice".into(), vec!["orders:read".into()])),
            Some("gone") => Err(KEYS_UNAVAILABLE.into()),
            Some(_) => Err("auth.unknown_key".into()),
            None => Err("auth.missing".into()),
        }
    }
    fn decode(&mut self, _route: usize, _param: usize, json: &str, _lenient: bool) -> Result<String, json::Invalid> {
        Ok(json.to_string())
    }
    fn granted(&mut self, _route: usize, _who: &String) -> bool {
        true
    }
    fn call(&mut self, _route: usize, _args: Vec<Arg<String, String>>, _request_id: &str, _template: &str) -> Result<Body, Failed> {
        Ok(Body { variant: None, json: Some("1".into()), ..Body::default() })
    }
    fn ready(&mut self) -> bool {
        true
    }
    fn now_ns(&mut self) -> i128 {
        0
    }
}

fn scoped(template: &str, scopes: &[&str]) -> Route {
    Route { scopes: scopes.iter().map(|s| s.to_string()).collect(), ..guarded(template, false) }
}

#[test]
fn a_route_with_scopes_alone_asks_the_authenticator_and_keeps_the_credentials_scopes() {
    let routes = vec![scoped("/orders", &["orders:read"]), scoped("/reports", &["reports:read"]), guarded("/about", false)];
    let registry = Registry::new();
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    assert!(needs_caller(&routes, "GET", "/orders") && !needs_caller(&routes, "GET", "/about"));
    let mut req = get("/orders", &[("X-Api-Key", "good")]);
    let (who, refused) = authenticate_request(&host, &mut req, "f", &mut Scoped);
    assert_eq!((who.as_deref(), refused), (Some("alice"), None));
    assert_eq!((req.scopes.clone(), req.unavailable), (vec!["orders:read".to_string()], false));
    let out = dispatch(&host, &req, who, "f", &mut Scoped);
    assert_eq!((out.response.status, out.log), (200, None));
    let mut req = get("/reports", &[("X-Api-Key", "good")]);
    let (who, _) = authenticate_request(&host, &mut req, "f", &mut Scoped);
    let out = dispatch(&host, &req, who, "f", &mut Scoped);
    assert_eq!(out.response.status, 403);
    let (json, _) = out.log.expect("the refusal's record");
    assert!(json.contains("\"message\":\"authorisation refused\"") && json.contains("\"scopes\":\"reports:read\""), "{json}");
    assert!(!json.contains("orders:read"), "the record names the endpoint's scopes, never the credential's: {json}");
}

#[test]
fn an_issuers_keys_that_cannot_be_had_are_an_error_record_and_a_503() {
    let routes = vec![scoped("/orders", &["orders:read"]), guarded("/staff", true)];
    let registry = Registry::new();
    let host = Host { routes: &routes, phase: Phase::Serving, authenticator: true, metrics: &registry };
    for target in ["/orders", "/staff"] {
        let mut req = get(target, &[("X-Api-Key", "gone"), ("X-Request-Id", "r-9")]);
        let (who, refused) = authenticate_request(&host, &mut req, "f", &mut Scoped);
        assert!(who.is_none() && req.unavailable && req.scopes.is_empty());
        let (json, _) = refused.expect("the record");
        let record = Json::parse(&json).unwrap();
        assert_eq!(record.get("level").and_then(Json::as_str), Some("error"));
        assert_eq!(record.get("message").and_then(Json::as_str), Some(UNAVAILABLE));
        assert_eq!(record.get("fields").and_then(|f| f.get("reason")).and_then(Json::as_str), Some(KEYS_UNAVAILABLE));
        assert_eq!(record.get("route").and_then(Json::as_str), Some(target));
        let out = dispatch(&host, &req, who, "f", &mut Scoped);
        assert_eq!((out.response.status, out.failure.as_deref()), (503, Some(KEYS_UNAVAILABLE)));
        assert!(!out.response.headers.iter().any(|(k, _)| k == "WWW-Authenticate"));
    }
    // any other refusal is the `warn` record and the 401, as in 1.0
    let mut req = get("/orders", &[("X-Api-Key", "bad")]);
    let (who, refused) = authenticate_request(&host, &mut req, "f", &mut Scoped);
    assert!(!req.unavailable);
    assert!(refused.unwrap().0.contains(&format!("\"message\":\"{REFUSED}\"")));
    assert_eq!(dispatch(&host, &req, who, "f", &mut Scoped).response.status, 401);
}
