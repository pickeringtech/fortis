//! The HTTP kit's request dispatcher (Platform 4.1, 4.2, 4.5; v0.3 R5, R10, R11, R20; X-920 to X-922): a function
//! from a request to a response, implemented once for the VM and native code. It normalises the path, matches the
//! route table the application head lists (404 and 405 problems), answers `/health`, `/ready` and `/metrics`, runs the
//! `auth:` step (401 and 403), binds the path, the query string and the body to the handler's parameters (422 for a
//! value that does not decode), calls the handler, maps its failure through `failures:` (500 for any other) and encodes
//! the result. It keeps the request ID, feeds the metric registry and gives the access record. The server loop reads
//! requests off sockets and calls it; each backend supplies the values through `Handlers`. The Python peer is
//! `interpreter/dispatch.py`, and the case table `tests/cases/http/dispatch.json` drives both.

use crate::json;
use crate::metrics::Registry;

/// Where a handler parameter is bound from (Platform 4.1's one-place rule).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// minted by the server: `RequestContext`, its `Logger`, a capability
    Context,
    /// the caller an `auth:` rule grants to (`who`)
    Who,
    Path,
    Query,
    Body,
}

/// The JSON form a path segment's or query value's text takes before it is decoded by the parameter's type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scalar {
    /// canonical integer text, written by the wire rule
    Int,
    /// `true` or `false`
    Bool,
    /// a variant name or any text, as a JSON string
    Text,
    /// the text is JSON already (a structured query value)
    Json,
    /// the parameter's type holds an authority, which no request supplies (LR 11.6; D-2346): whatever it sends is refused
    Never,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub place: Place,
    pub scalar: Scalar,
    pub optional: bool,
    /// the handler's one body-bound parameter of a class type takes the whole body (X-904)
    pub whole: bool,
    /// the `http` property `lenient`: keys its type does not declare are ignored
    pub lenient: bool,
}

/// The path-type domain of a parameter segment (Platform 4.1).
#[derive(Clone, Debug, PartialEq)]
pub enum Domain {
    Int(Option<i128>, Option<i128>),
    Bool,
    Enum(Vec<String>),
    Str(Option<i128>, Option<i128>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Literal(String),
    Param(String, Domain),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Handler,
    Health,
    Ready,
    Metrics,
}

#[derive(Clone, Debug)]
pub struct Route {
    pub limits: crate::request_limits::Limits,
    pub page: bool,
    pub method: String,
    /// the template, the route's label in metrics and records (never the raw path)
    pub template: String,
    pub segments: Vec<Segment>,
    pub kind: Kind,
    pub params: Vec<Param>,
    /// `status:`, the success status of a body type
    pub status: u16,
    /// `responses:`, an envelope's statuses by variant
    pub responses: Vec<(String, u16)>,
    /// `failures:`, by the failure's code
    pub failures: Vec<(String, u16)>,
    /// the endpoint has an `auth:` rule
    pub auth: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Request {
    /// Set only at the handler call, after authentication and binding.
    pub handler_started: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub client: String,
    pub prechecked: bool,
    pub managed_metrics: bool,
    pub limits: crate::request_limits::Limits,
    pub rates: Vec<crate::request_limits::Rate>,
    pub bucket: Option<std::sync::Arc<std::sync::Mutex<crate::request_limits::Buckets>>>,
    pub deadline: Option<std::time::Instant>,
    pub secure: bool,
    pub method: String,
    /// the request target: the path and the query string
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// Where the host is in its lifecycle (Platform 2.3): `/ready` answers 200 only while serving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Starting,
    Serving,
    Stopping,
}

/// One argument of a handler call, in the handler's parameter order.
pub enum Arg<V, I> {
    /// a server-context parameter the backend mints (`RequestContext`, `Logger`)
    Context,
    /// the verified caller
    Who(I),
    Value(V),
    /// an optional parameter the request leaves out
    Absent,
}

/// What a handler returned: an envelope's variant, if it has `responses:`, and the body's JSON wire text (None for
/// an empty body).
#[derive(Default)]
pub struct Body {
    pub problem: bool,
    pub html: bool,
    pub location: Option<String>,
    pub variant: Option<String>,
    pub json: Option<String>,
}

/// The values of one backend (the VM's or native code's): it asks its authenticator for a caller, decodes a
/// parameter, asks a rule, calls a handler and runs the head's readiness checks.
pub trait Handlers {
    fn service_name(&self) -> &str { "Fortis" }
    type Value;
    type Identity;
    fn identity_key(&self, _who: &Self::Identity) -> String { String::new() }
    fn body_limit(&self, _route: usize) -> usize { usize::MAX }
    fn page(&self, _route: usize) -> bool { false }
    fn form(&self, _route: usize, _param: usize) -> bool { false }
    fn session_config(&self) -> Option<String> { None }
    fn prepare_session(&mut self, _req: &Request) {
        #[cfg(all(feature = "http", feature = "data"))]
        { let config = self.session_config(); let now = self.session_now(); crate::sessions::begin(config.as_deref(), &_req.headers, now); }
    }
    fn session_now(&mut self) -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }
    fn page_endpoint(&mut self, _route: usize) -> bool { false }
    /// the caller the authenticator `run` was given names for a request's `Credentials` (`credential_headers`), at the
    /// time the clock `run` was given reads, or the failure's code (R19; X-929); see `authenticate`
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<Self::Identity, String>;
    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<Self::Value, json::Invalid>;
    /// the endpoint's `auth:` rule's `grantedTo(who)`
    fn granted(&mut self, route: usize, who: &Self::Identity) -> bool;
    /// the handler's result, or its failure's code
    fn call(&mut self, route: usize, args: Vec<Arg<Self::Value, Self::Identity>>, request_id: &str, template: &str) -> Result<Body, String>;
    /// Entry is checked on the program thread, after any relay wait and argument decoding.
    fn call_live(&mut self, route: usize, args: Vec<Arg<Self::Value, Self::Identity>>, request_id: &str, template: &str,
        started: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Result<Body, String> {
        if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) { return Err("http.timeout".into()); }
        started.store(true, std::sync::atomic::Ordering::Relaxed);
        self.call(route, args, request_id, template)
    }

    /// every check the head's `readiness:` names passes
    fn ready(&mut self) -> bool;
    fn now_ns(&mut self) -> i128;
}

/// The host's side of a dispatch: its routes, its phase, whether `run` was given an authenticator, and its registry.
pub struct Host<'a> {
    pub routes: &'a [Route],
    pub phase: Phase,
    pub authenticator: bool,
    pub metrics: &'a Registry,
}

/// A dispatched request: the response, the route's label, the failure code of a problem, and the access record (its
/// JSON line and its text line).
pub struct Dispatched {
    pub response: Response,
    pub route: String,
    pub failure: Option<String>,
    pub access: (String, String),
}

/// The label of a request no route matched (X-921).
pub const UNMATCHED: &str = "unmatched";

/// A request ID kept from the request: 1 to 64 visible ASCII characters (X-887).
pub fn request_id(headers: &[(String, String)], fresh: &str) -> String {
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("x-request-id") {
            if !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
                return v.clone();
            }
            break;
        }
    }
    fresh.to_string()
}

/// The headers a request's `Credentials` hold (`fortis.security`, R19; X-929), which a backend gives the
/// authenticator before it calls `dispatch` with the caller: each name in ASCII lower case, in first-seen order, and a
/// name sent more than once with its values joined by ", " (RFC 9110 5.3), so that no key or token matches it.
pub fn credential_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in headers {
        let k = k.to_ascii_lowercase();
        match out.iter_mut().find(|(n, _)| *n == k) {
            Some((_, joined)) => {
                joined.push_str(", ");
                joined.push_str(v);
            }
            None => out.push((k, v.clone())),
        }
    }
    out
}

/// Whether a request matches a route with `auth:`, so that a backend asks its authenticator for the caller (R19;
/// X-929): only then, so a public endpoint never logs a refused credential.
pub fn needs_caller(routes: &[Route], method: &str, target: &str) -> bool {
    let path = target.split('#').next().unwrap_or("").split('?').next().unwrap_or("");
    let Some(segs) = normalise(if path.is_empty() { "/" } else { path }) else { return false };
    matches!(route_for(routes, method, &segs, ""), Ok((_, r)) if r.auth)
}

/// The message of the record a refused credential writes.
pub const REFUSED: &str = "authentication refused";

/// The caller a host passes to `dispatch` for a request (R19; X-929), as interpreter/http_host.py finds it: the
/// backend's authenticator is asked only when `run` was given one and the request matches an endpoint with `auth:`
/// (`needs_caller`), with the request's `Credentials`. A refusal gives no caller, so the dispatcher answers 401 with
/// no reason, and gives the refusal's record for the host to write first: the request's `log` record at `warn`,
/// carrying its ID and route and the failure's code alone, never a key, a token or a claim (X-887). `fresh_id` is
/// the request ID the host drew, as for `dispatch`.
pub fn authenticate<H: Handlers>(host: &Host, req: &Request, fresh_id: &str, h: &mut H) -> (Option<H::Identity>, Option<(String, String)>) {
    if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) { return (None, None); }
    h.prepare_session(req);
    #[cfg(all(feature = "http", feature = "data"))]
    if crate::sessions::load_failed() {
        let rid = request_id(&req.headers, fresh_id);
        let route = label(host.routes, request_method(host.routes, req, h), &req.target);
        return (None, Some(crate::records::request_log("error", "session storage failed", "http", &[], &rid, &route)));
    }
    if !host.authenticator || !needs_caller(host.routes, request_method(host.routes, req, h), &req.target) {
        return (None, None);
    }
    match h.authenticate(&credential_headers(&req.headers)) {
        Ok(who) => (Some(who), None),
        Err(code) => {
            let rid = request_id(&req.headers, fresh_id);
            let route = label(host.routes, request_method(host.routes, req, h), &req.target);
            (None, Some(crate::records::request_log("warn", REFUSED, "host", &[("reason", &code)], &rid, &route)))
        }
    }
}

fn unhex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decoding (RFC 3986): `%XX` only; the text must be UTF-8 afterwards.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hi = unhex(*b.get(i + 1)?)?;
            let lo = unhex(*b.get(i + 2)?)?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A path's segments by Platform 4.1's rule: split on `/` first, then percent-decode each, then refuse a segment that
/// is empty, `.`, `..` or holds a decoded `/`, then NFC (Unicode 15.1, LR 6.6; D-1075). `/` alone has none. None for
/// a path that is not one.
pub fn normalise(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/') {
        return None;
    }
    if path == "/" {
        return Some(vec![]);
    }
    let mut out = Vec::new();
    for raw in path[1..].split('/') {
        let seg = percent_decode(raw)?;
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('/') {
            return None;
        }
        out.push(crate::normalise::nfc(&seg));
    }
    Some(out)
}

/// Does a template's literal segment match a request's normalised segment? The literal is compared in NFC too, so a
/// template written in another normal form matches the same requests (Platform 4.1; D-1075).
pub fn literal_matches(literal: &str, seg: &str) -> bool {
    literal == seg || (!literal.is_ascii() && crate::normalise::nfc(literal) == seg)
}

/// A query string's pairs, percent-decoded; None for one that does not decode.
pub fn query_pairs(q: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for part in q.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        out.push((percent_decode(k)?, percent_decode(v)?));
    }
    Some(out)
}

pub(crate) fn int_value(s: &str) -> Option<i128> {
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty() || !body.bytes().all(|c| c.is_ascii_digit()) || (body.len() > 1 && body.starts_with('0')) || s == "-0" {
        return None;
    }
    s.parse().ok()
}

fn within(v: i128, lo: Option<i128>, hi: Option<i128>) -> bool {
    lo.map_or(true, |l| v >= l) && hi.map_or(true, |h| v <= h)
}

/// Does the segment parse as a value of the domain (Platform 4.1)?
pub fn matches(d: &Domain, seg: &str) -> bool {
    match d {
        Domain::Int(lo, hi) => int_value(seg).map_or(false, |v| within(v, *lo, *hi)),
        Domain::Bool => seg == "true" || seg == "false",
        Domain::Enum(vs) => vs.iter().any(|v| v == seg),
        Domain::Str(lo, hi) => within(seg.chars().count() as i128, *lo, *hi),
    }
}

/// A path segment's or query value's text as the JSON its parameter's type decodes; None for text that is not one.
pub fn scalar_json(scalar: Scalar, text: &str) -> Option<String> {
    match scalar {
        Scalar::Int => int_value(text).map(json::int_text),
        Scalar::Bool => (text == "true" || text == "false").then(|| text.to_string()),
        Scalar::Text => Some(quote(text)),
        Scalar::Json => Some(text.to_string()),
        Scalar::Never => None,
    }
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

const JSON: &str = "application/json";
const PROBLEM: &str = "application/problem+json";
const METRICS: &str = "text/plain; version=0.0.4";

#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub content: Option<&'static str>,
    pub body: String,
    pub extra: Vec<(String, String)>,
    pub failure: Option<String>,
}

fn problem(status: u16, code: &str, request_id: &str, parameter: Option<&str>) -> Answer {
    Answer { status, content: Some(PROBLEM), body: json::problem(status, code, request_id, parameter), extra: vec![], failure: Some(code.to_string()) }
}

/// The route that matches the request, or the problem: 404 when no route's template matches the path, 405 (with
/// `Allow`) when one does but not for the method.
fn route_for<'r>(routes: &'r [Route], method: &str, segs: &[String], request_id: &str) -> Result<(usize, &'r Route), Answer> {
    let mut allowed: Vec<String> = Vec::new();
    for (i, r) in routes.iter().enumerate() {
        let fits = r.segments.len() == segs.len()
            && r.segments.iter().zip(segs).all(|(s, seg)| match s {
                Segment::Literal(l) => literal_matches(l, seg),
                Segment::Param(_, d) => matches(d, seg),
            });
        if fits {
            if r.method == method {
                return Ok((i, r));
            }
            if !allowed.contains(&r.method) {
                allowed.push(r.method.clone());
            }
        }
    }
    if allowed.is_empty() {
        return Err(problem(404, "http.not_found", request_id, None));
    }
    allowed.sort();
    let mut a = problem(405, "http.method_not_allowed", request_id, None);
    a.extra.push(("Allow".into(), allowed.join(", ")));
    Err(a)
}

pub fn preflight<H: Handlers>(host: &Host, index: usize, route: &Route, req: &Request, identity: Option<&H::Identity>, request_id: &str, h: &mut H) -> Option<Answer> {
    if route.kind != Kind::Handler { return None }
    if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) { return Some(limit_answer(route, 503, "http.timeout", request_id)); }
    #[cfg(all(feature = "http", feature = "data"))]
    if crate::sessions::load_failed() { return Some(crate::sessions::page(500, "http.internal_error")); }
    // authenticate and authorise before anything of the request is read (X-921)
    if route.auth {
        match identity {
            Some(i) if host.authenticator => {
                if !h.granted(index, &i) {
                    #[cfg(all(feature = "http", feature = "data"))]
                    if crate::sessions::enabled() && h.page_endpoint(index) { return Some(crate::sessions::auth_answer(req, 403)); }
                    return Some(problem(403, "http.forbidden", request_id, None));
                }

            }
            _ => {
                #[cfg(all(feature = "http", feature = "data"))]
                if crate::sessions::enabled() && h.page_endpoint(index) { return Some(crate::sessions::auth_answer(req, 401)); }
                let mut a = problem(401, "http.unauthorized", request_id, None);
                a.extra.push(("WWW-Authenticate".into(), "Bearer".into()));
                return Some(a);
            }
        }
    }
    if let Some(bucket) = &req.bucket {
        let key = if route.auth { format!("identity:{}", h.identity_key(identity.unwrap())) } else { format!("address:{}", crate::request_limits::address_key(&req.client)) };
        let retry = bucket.lock().unwrap_or_else(|e| e.into_inner()).take(&key, &req.rates, h.now_ns().max(0) as u64);
        if retry > 0 {
            let mut a = limit_answer(route, 429, "http.rate_limited", request_id);
            a.extra.push(("Retry-After".into(), retry.to_string()));
            return Some(a);
        }
    }
    #[cfg(all(feature = "http", feature = "data"))]
    if let Some(a) = crate::sessions::preflight(req) { return Some(a); }
    None
}

pub fn limit_answer(route: &Route, status: u16, code: &str, id: &str) -> Answer {
    if route.page { Answer { status, content: Some(crate::web::HTML), body: crate::web::error_document(status, code), extra: crate::web::HEADERS.iter().map(|(k,v)| (k.to_string(),v.to_string())).chain(std::iter::once(("Cache-Control".into(),"no-store".into()))).collect(), failure: Some(code.into()) } }
    else { problem(status, code, id, None) }
}

pub fn response(answer: Answer, id: &str) -> Response {
    let mut headers = answer.extra;
    if let Some(c) = answer.content { headers.insert(0,("Content-Type".into(),c.into())); }
    headers.push(("X-Request-Id".into(),id.into()));
    Response { status: answer.status, headers, body: answer.body }
}

fn handle<H: Handlers>(host: &Host, index: usize, route: &Route, req: &Request, segs: &[String], query: &str, identity: Option<H::Identity>, request_id: &str, h: &mut H) -> Answer {
    match route.kind {
        Kind::Health => return Answer { status: 200, content: Some(JSON), body: "\"ok\"".into(), extra: vec![], failure: None },
        Kind::Ready => {
            return if host.phase == Phase::Serving && h.ready() {
                Answer { status: 200, content: Some(JSON), body: "\"ready\"".into(), extra: vec![], failure: None }
            } else {
                problem(503, "http.not_ready", request_id, None)
            };
        }
        Kind::Metrics => return Answer { status: 200, content: Some(METRICS), body: host.metrics.exposition(), extra: vec![], failure: None },
        Kind::Handler => {}
    }
    if !req.prechecked {
        if let Some(a) = preflight(host, index, route, req, identity.as_ref(), request_id, h) { return a }
    }
    let mut who = if route.auth { identity } else { None };
    #[cfg(all(feature = "http", feature = "data"))]
    if let Some(a) = crate::sessions::refusal(req) { return a }
    // X-1022: bound every consumed body before request binding, including JSON without parameters.
    if matches!(route.method.as_str(), "POST" | "PUT" | "PATCH") && req.body.len() > req.limits.body_bytes.unwrap_or(usize::MAX).min(h.body_limit(index)) {
        return problem(413, "http.too_large", request_id, None);
    }
    let pairs = match query_pairs(query) {
        Some(p) => p,
        None => return problem(400, "http.bad_query", request_id, None),
    };
    let query_params: Vec<&Param> = route.params.iter().filter(|p| p.place == Place::Query).collect();
    let mut seen: Vec<&str> = Vec::new();
    for (k, _) in &pairs {
        if !query_params.iter().any(|p| p.name == *k) {
            if matches!(req.method.as_str(), "GET" | "HEAD") && h.page(index) { continue; }
            return problem(422, "codec.unknown_field", request_id, Some(k));
        }
        if seen.contains(&k.as_str()) {
            return problem(422, "codec.invalid", request_id, Some(k));
        }
        seen.push(k);
    }
    let body_params: Vec<json::BodyParam> = route.params.iter().filter(|p| p.place == Place::Body).map(|p| json::BodyParam { name: p.name.clone(), optional: p.optional, whole: p.whole }).collect();
    let form = route.params.iter().enumerate().find(|(pi, _)| h.form(index, *pi));
    let bodies = if let Some((_, p)) = form {
        if !crate::web::media_type(&req.headers) { return problem(415, "http.unsupported_media_type", request_id, None); }
        if crate::web::pairs(&req.body).is_none() { return problem(400, "http.bad_body", request_id, None); }
        vec![(p.name.clone(), Some(req.body.clone()))]
    } else if body_params.is_empty() && !matches!(route.method.as_str(), "POST" | "PUT" | "PATCH") {
        vec![]
    } else if body_params.is_empty() && crate::web::media_type(&req.headers) {
        // X-1018: a form with no fields, or only its CSRF field, to an endpoint that binds no body
        match crate::web::pairs(&req.body) {
            Some(fields) if fields.is_empty() || fields.len() == 1 && fields[0].0 == "_csrf" => vec![],
            _ => return problem(422, "codec.invalid", request_id, None),
        }
    } else {
        match json::bind_body(&req.body, &body_params) {
            Ok(b) => b,
            // an unknown member is named; a missing one or a body that is no object names nothing more
            Err(e) => return problem(422, e.code, request_id, (e.code == "codec.unknown_field").then_some(e.detail.as_str())),
        }
    };
    let mut args: Vec<Arg<H::Value, H::Identity>> = Vec::new();
    for (pi, p) in route.params.iter().enumerate() {
        let text: Option<String> = match p.place {
            Place::Context => {
                args.push(Arg::Context);
                continue;
            }
            Place::Who => {
                match who.take() {
                    Some(i) => args.push(Arg::Who(i)),
                    None => return problem(401, "http.unauthorized", request_id, None),
                }
                continue;
            }
            Place::Path => {
                let at = route.segments.iter().position(|s| matches!(s, Segment::Param(n, _) if *n == p.name));
                match at.and_then(|i| scalar_json(p.scalar, &segs[i])) {
                    Some(j) => Some(j),
                    None => return problem(422, "codec.invalid", request_id, Some(&p.name)),
                }
            }
            Place::Query => match pairs.iter().find(|(k, _)| *k == p.name) {
                Some((_, v)) => match scalar_json(p.scalar, v) {
                    Some(j) => Some(j),
                    None => return problem(422, "codec.invalid", request_id, Some(&p.name)),
                },
                None => None,
            },
            Place::Body => bodies.iter().find(|(n, _)| *n == p.name).and_then(|(_, v)| v.clone()),
        };
        match text {
            Some(_) if p.scalar == Scalar::Never => return problem(422, "codec.invalid", request_id, Some(&p.name)),
            Some(j) => match h.decode(index, pi, &j, p.lenient) {
                Ok(v) => args.push(Arg::Value(v)),
                Err(e) => return problem(422, e.code, request_id, Some(&p.name)),
            },
            None if p.optional => args.push(Arg::Absent),
            None => return problem(422, "codec.invalid", request_id, Some(&p.name)),
        }
    }
    if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) {
        return limit_answer(route, 503, "http.timeout", request_id);
    }
    match h.call_live(index, args, request_id, &route.template, req.handler_started.clone()) {
        Ok(body) => {
            let status = match &body.variant {
                Some(v) => route.responses.iter().find(|(n, _)| n == v).map_or(route.status, |(_, s)| *s),
                None => route.status,
            };
            if let Some(location) = body.location { return Answer { status: 303, content: None, body: String::new(), extra: vec![("Location".into(), location)], failure: None }; }
            match body.json {
                Some(j) => Answer { status, content: Some(if body.html { crate::web::HTML } else if body.problem { "application/problem+json" } else { JSON }), body: j,
                    extra: if body.html { crate::web::HEADERS.iter().map(|(k,v)| (k.to_string(), v.to_string())).collect() } else { vec![] }, failure: None },
                None => Answer { status, content: None, body: String::new(), extra: vec![], failure: None },
            }
        }
        Err(code) => {
            if code == "http.timeout" && !req.handler_started.load(std::sync::atomic::Ordering::Relaxed) {
                return limit_answer(route, 503, "http.timeout", request_id);
            }
            let status = route.failures.iter().find(|(c, _)| *c == code).map_or(500, |(_, s)| *s);
            if h.page(index) {
                let shown = if route.failures.iter().any(|(c, _)| c == &code) { code.as_str() } else { "http.internal_error" };
                Answer { status, content: Some(crate::web::HTML), body: crate::web::error_document(status, shown),
                    extra: crate::web::HEADERS.iter().map(|(k,v)| (k.to_string(), v.to_string())).collect(), failure: Some(code) }
            } else { problem(status, &code, request_id, None) }
        }
    }
}

/// The label a request is counted and recorded under, as `dispatch` finds it: the template of the route that matches
/// its method and path, or `unmatched`. The host names a request still running at the shutdown deadline by it (R3).
pub fn label(routes: &[Route], method: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or("");
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    match normalise(if path.is_empty() { "/" } else { path }) {
        Some(segs) => route_for(routes, method, &segs, "").map_or(UNMATCHED.to_string(), |(_, r)| r.template.clone()),
        None => UNMATCHED.to_string(),
    }
}

/// Answer one request (see the module's comment). `identity` is the caller the host's authenticator verified, None
/// when the request has no credential it accepts; `fresh_id` is the request ID the host drew, used when the request
/// brings none it keeps.
fn request_method<'a, H: Handlers>(routes: &[Route], req: &'a Request, h: &mut H) -> &'a str {
    if req.method == "HEAD" {
        let path = req.target.split(['?', '#']).next().unwrap_or("/");
        if let Some(segs) = normalise(path) {
            if route_for(routes, "HEAD", &segs, "").is_ok() { return "HEAD"; }
            if let Ok((i, _)) = route_for(routes, "GET", &segs, "") {
                if h.page_endpoint(i) { return "GET"; }
            }
        }
    }
    &req.method
}

pub fn matched(routes: &[Route], method: &str, target: &str) -> Option<usize> {
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let segs = normalise(path)?;
    route_for(routes, method, &segs, "").ok().map(|(i,_)| i).or_else(|| {
        if method == "HEAD" { route_for(routes,"GET",&segs,"").ok().filter(|(_,r)| r.page).map(|(i,_)| i) } else { None }
    })
}

pub fn dispatch<H: Handlers>(host: &Host, req: &Request, identity: Option<H::Identity>, fresh_id: &str, h: &mut H) -> Dispatched {
    let request_id = request_id(&req.headers, fresh_id);
    let started = h.now_ns();
    let target = req.target.split('#').next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut label = UNMATCHED.to_string();
    let mut answer = match normalise(if path.is_empty() { "/" } else { path }) {
        None => problem(400, "http.bad_path", &request_id, None),
        Some(segs) => match route_for(host.routes, request_method(host.routes, req, h), &segs, &request_id) {
            Err(a) => a,
            Ok((i, r)) => {
                label = r.template.clone();
                if !req.managed_metrics { host.metrics.request_started(&label); }
                let a = handle(host, i, r, req, &segs, query, identity, &request_id, h);
                a
            }
        },
    };
    #[cfg(all(feature = "http", feature = "data"))]
    crate::sessions::finish(&mut answer);
    let duration = h.now_ns() - started;
    if label == UNMATCHED {
        if !req.managed_metrics { host.metrics.request_started(&label); }
    }
    if !req.managed_metrics { host.metrics.request_finished(&req.method, &label, answer.status, duration, answer.failure.as_deref()); }
    let access = crate::records::access(&request_id, &req.method, &label, answer.status, duration, answer.failure.as_deref());
    let mut headers = Vec::new();
    if let Some(c) = answer.content {
        headers.push(("Content-Type".to_string(), c.to_string()));
    }
    headers.extend(answer.extra);
    headers.push(("X-Request-Id".to_string(), request_id));
    Dispatched { response: Response { status: answer.status, headers, body: answer.body }, route: label, failure: answer.failure, access }
}

/// An unhandled handler failure mapped to the declared public response variant (Platform 4.1).
pub fn fallback_body(variant: &str, status: u16, code: &str, request_id: &str) -> Body {
    Body { problem: true, variant: Some(variant.into()), json: Some(problem(status, code, request_id, None).body), html: false, location: None }
}

#[cfg(test)]
mod fallback_tests {
    #[test]
    fn fallback_keeps_the_response_variant_and_public_problem() {
        let body = super::fallback_body("Unavailable", 503, "test.missing", "request-1");
        assert_eq!(body.variant.as_deref(), Some("Unavailable"));
        let json = body.json.unwrap();
        assert!(json.contains("\"status\":503"));
        assert!(json.contains("request-1"));
        assert!(json.contains("test.missing"));
    }
}
