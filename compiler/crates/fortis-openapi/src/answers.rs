//! Every status an operation can answer (Platform 4.1, 4.2, 4.4; PLAT-04-02), as fortis-runtime's dispatcher
//! (`dispatch.rs`, `sessions.rs`) writes it: the handler's success, its envelope's variants, its declared failures, and
//! the host's answers once the route is matched. The host's answers before any route is matched belong to no
//! operation: they are the components `host.NNN`.
//!
//! A response is the union of everything the operation can answer with that status: each media type's schemas (a
//! problem's `code` narrowed to the codes answered there, unless one of them is open), the variants and failure codes
//! behind it, and its headers. Every answer carries `X-Request-Id`.

use std::collections::{BTreeMap, BTreeSet};

use fortis_mir::model::{ExprKind, HttpRoute, Program, TypeKind};
use fortis_types::types::{strip, Type};

use crate::schema::{own_name, Schemas, REF};
use crate::security::Found;
use crate::write::J;
use crate::Operation;

const JSON: &str = "application/json";
const PROBLEM: &str = "application/problem+json";
const HTML: &str = "text/html";
const TEXT: &str = "text/plain";

pub struct Context<'a> {
    pub prog: &'a Program,
    pub found: &'a Found,
    /// the head serves a `files:` folder
    pub files: bool,
}

/// The reason phrase of a status (RFC 9110 15).
pub fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        _ => "Status",
    }
}

/// The answers gathered for one status.
#[derive(Default)]
struct Answer {
    /// the envelope's variants answered here, each with its media type, or None for an empty body
    variants: Vec<(String, Option<&'static str>)>,
    /// the failure codes answered here
    codes: BTreeSet<String>,
    /// what the description adds for a code the document cannot list (an undeclared failure's, a decoder's)
    open: Option<&'static str>,
    /// a declared failure's code and its error type, for SDKs
    errors: BTreeMap<String, String>,
    /// each parameter whose coercion's failures are answered here, and the coercion (LR 8.5; `crate::Coercion`)
    coercions: BTreeMap<String, String>,
    /// JSON bodies other than problems
    json: Vec<J>,
    problem: bool,
    html: bool,
    text: bool,
    headers: Vec<&'static str>,
    /// headers written in place rather than as a component: one sent with only some of the status's answers
    inline: Vec<(&'static str, J)>,
}

impl Answer {
    fn header(&mut self, h: &'static str) {
        if !self.headers.contains(&h) {
            self.headers.push(h);
        }
    }

    fn code(&mut self, code: &str) {
        self.codes.insert(code.to_string());
    }

    fn json(&mut self, s: J) {
        if !self.json.contains(&s) {
            self.json.push(s);
        }
    }

    fn write(self, status: u16) -> J {
        let mut parts: Vec<String> = self.variants.iter().map(|(v, _)| v.clone()).collect();
        parts.extend(self.codes.iter().cloned());
        let mut description = reason(status).to_string();
        match (parts.is_empty(), self.open) {
            (true, None) => {}
            (true, Some(o)) => description = format!("{description}: {o}"),
            (false, None) => description = format!("{description}: {}", parts.join(", ")),
            (false, Some(o)) => description = format!("{description}: {}, or {o}", parts.join(", ")),
        }
        let mut r = J::obj().with("description", J::str(description));
        let mut headers = J::obj().with("X-Request-Id", header_ref("RequestId"));
        for h in &self.headers {
            headers.set(h, header_ref(header_component(h)));
        }
        for (h, spec) in &self.inline {
            headers.set(h, spec.clone());
        }
        r.set("headers", headers);
        let mut content = J::obj();
        if !self.json.is_empty() {
            let schema = if self.json.len() == 1 { self.json[0].clone() } else { J::obj().with("oneOf", J::Arr(self.json)) };
            content.set(JSON, J::obj().with("schema", schema));
        }
        if self.problem {
            content.set(PROBLEM, J::obj().with("schema", problem(&self.codes, self.open.is_some())));
        }
        if self.html {
            content.set(HTML, J::obj().with("schema", J::obj().with("type", J::str("string"))));
        }
        if self.text {
            content.set(TEXT, J::obj().with("schema", J::obj().with("type", J::str("string"))));
        }
        if content != J::obj() {
            r.set("content", content);
        }
        if !self.variants.is_empty() {
            r.set("x-fortis-variants", J::Obj(self.variants.iter().map(|(v, m)| (v.clone(), m.map_or(J::Null, J::str))).collect()));
        }
        if !self.errors.is_empty() {
            r.set("x-fortis-errors", J::Obj(self.errors.iter().map(|(c, t)| (c.clone(), J::str(t))).collect()));
        }
        if !self.coercions.is_empty() {
            r.set("x-fortis-coercion", J::Obj(self.coercions.iter().map(|(p, f)| (p.clone(), J::str(f))).collect()));
        }
        r
    }
}

fn header_component(h: &str) -> &'static str {
    match h {
        "Retry-After" => "RetryAfter",
        "Location" => "Location",
        "Allow" => "Allow",
        "WWW-Authenticate" => "WwwAuthenticate",
        _ => "RequestId",
    }
}

fn header_ref(name: &str) -> J {
    J::obj().with("$ref", J::str(format!("#/components/headers/{name}")))
}

/// The problem body, its `code` narrowed to the codes answered at the status unless one is open.
fn problem(codes: &BTreeSet<String>, open: bool) -> J {
    let r = J::obj().with("$ref", J::str(format!("{REF}Problem")));
    if open || codes.is_empty() {
        return r;
    }
    r.with("properties", J::obj().with("code", J::obj().with("enum", J::Arr(codes.iter().map(J::str).collect()))))
}

/// The headers the responses name.
pub fn headers() -> J {
    let string = || J::obj().with("type", J::str("string"));
    J::obj()
        .with("RequestId", J::obj().with("description", J::str("The request's ID: the caller's, when it sends one the host keeps, else one the host draws (Platform 6.6)")).with("required", J::Bool(true)).with("schema", string()))
        .with("RetryAfter", J::obj().with("description", J::str("Seconds until the rate admits the caller again")).with("required", J::Bool(true)).with("schema", J::obj().with("type", J::str("integer")).with("minimum", J::Int(1))))
        .with("Location", J::obj().with("description", J::str("Where the answer redirects")).with("required", J::Bool(true)).with("schema", string()))
        .with("Allow", J::obj().with("description", J::str("The methods the path's routes take")).with("required", J::Bool(true)).with("schema", string()))
        .with("WwwAuthenticate", J::obj().with("description", J::str("The scheme the host asks for")).with("required", J::Bool(true)).with("schema", string()))
}

/// The host's answers before any route is matched (the request's framing, its path, its method, the host's load),
/// each a problem: (`host.NNN`, response).
pub fn host_responses(schemas: &mut Schemas, files: bool) -> Vec<(String, J)> {
    // the Problem component is reached from these as from any refusal
    let _ = schemas.problem();
    let table: [(u16, &[&str]); 9] = [
        (400, &["http.bad_path", "http.bad_request"]),
        (404, &["http.not_found"]),
        (405, &["http.method_not_allowed"]),
        (408, &["http.timeout"]),
        (411, &["http.length_required"]),
        (413, &["http.too_large"]),
        (414, &["http.uri_too_long"]),
        (431, &["http.headers_too_large"]),
        (503, &["http.overloaded", "http.stopping"]),
    ];
    table
        .iter()
        .map(|(status, codes)| {
            let mut a = Answer { problem: true, ..Answer::default() };
            for c in *codes {
                a.code(c);
            }
            if *status == 405 {
                a.header("Allow");
            }
            // a `files:` folder's own not-found page (Platform 4.2)
            if *status == 404 && files {
                a.html = true;
            }
            (format!("host.{status}"), a.write(*status))
        })
        .collect()
}

/// Whether the route needs a caller: it takes `auth:` or `scopes:` (Platform 4.1; X-1417).
pub fn needs_caller(route: &HttpRoute) -> bool {
    route.auth.is_some() || !route.scopes.is_empty()
}

/// The rule of `auth:` from the typed IR, when the source's text is not at hand: `OrderAccess.Read`.
pub fn rule_text(route: &HttpRoute) -> String {
    match route.auth.as_ref().map(|e| &e.kind) {
        Some(ExprKind::Variant { ty, variant, .. }) => format!("{}.{variant}", own_name(ty)),
        Some(ExprKind::Global(g)) => g.rsplit_once("::").map_or(g.clone(), |(_, n)| n.to_string()),
        _ => "auth".into(),
    }
}

/// The error type a failure code names, the program's own declaration first: `NoSuchOrder`, `Busy`.
fn error_type(prog: &Program, code: &str) -> Option<String> {
    let mut found: Vec<_> = prog.types.iter().filter(|t| matches!(&t.kind, TypeKind::Error { code: c, .. } if c == code)).collect();
    found.sort_by_key(|t| !fortis_mir::model::is_user_module(&t.module));
    found.first().map(|t| own_name(&t.name).to_string())
}

/// Whether `t` is the kit type `name` of `module` (a page's `Page`, a fallback's `PublicProblem`).
fn kit_type(prog: &Program, t: &Type, name: &str) -> bool {
    match strip(t) {
        Type::Named(n) if n.name == name => prog.type_def(name).is_none_or(|d| !fortis_mir::model::is_user_module(&d.module)) && !n.package.contains('/'),
        _ => false,
    }
}

fn is_void(t: &Type) -> bool {
    matches!(strip(t), Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Void" | "Never"))
}

/// The statuses whose answers carry no body (D-1295).
fn bodiless(status: u16) -> bool {
    status < 200 || status == 204 || status == 304
}

/// The responses of an operation, keyed by status in numeric order.
pub fn responses(ctx: &Context, o: &Operation, schemas: &mut Schemas) -> J {
    let route = o.route;
    let mut by: BTreeMap<u16, Answer> = BTreeMap::new();
    match route.kind.as_str() {
        "health" | "ready" => {
            let word = if route.kind == "health" { "ok" } else { "ready" };
            by.entry(200).or_default().json(J::obj().with("const", J::str(word)));
            if route.kind == "ready" {
                let a = by.entry(503).or_default();
                a.problem = true;
                a.code("http.not_ready");
            }
        }
        "metrics" => by.entry(200).or_default().text = true,
        _ => handler(ctx, o, schemas, &mut by),
    }
    J::Obj(by.into_iter().map(|(s, a)| (s.to_string(), a.write(s))).collect())
}

fn handler(ctx: &Context, o: &Operation, schemas: &mut Schemas, by: &mut BTreeMap<u16, Answer>) {
    let prog = ctx.prog;
    let route = o.route;
    let page = route.page;
    let ret = prog.function(&route.function).map(|f| f.ret.clone()).unwrap_or_else(|| fortis_types::types::named("Void"));
    let ret = match strip(&ret) {
        // an async handler's result is its future's value
        Type::Named(n) if n.package.is_empty() && n.name == "Future" && n.args.len() == 1 => n.args[0].clone(),
        t => t.clone(),
    };
    // 1. the success
    if !route.responses.is_empty() {
        let variants = match strip(&ret) {
            Type::Named(n) => crate::type_def_of(prog, n).and_then(|d| match &d.kind { TypeKind::Enum { variants } => Some(variants.clone()), _ => None }),
            _ => None,
        };
        for v in variants.unwrap_or_default() {
            let status = route.responses.iter().find(|(n, _)| *n == v.name).map_or(route.status, |(_, s)| *s);
            let a = by.entry(status).or_default();
            let fallback = route.fallback.as_deref() == Some(v.name.as_str()) || (v.fields.len() == 1 && kit_type(prog, &v.fields[0].1, "PublicProblem"));
            if fallback {
                a.problem = true;
                a.open = Some("an undeclared failure's own code");
                a.variants.push((v.name.clone(), Some(PROBLEM)));
            } else if v.fields.is_empty() || bodiless(status) {
                a.variants.push((v.name.clone(), None));
            } else if v.fields.len() == 1 {
                let s = schemas.schema(&v.fields[0].1, false);
                a.json(s);
                a.variants.push((v.name.clone(), Some(JSON)));
            } else {
                let members: Vec<(String, J)> = v.fields.iter().map(|(n, t)| (n.clone(), schemas.schema(t, false))).collect();
                let required = v.fields.iter().filter(|(_, t)| !matches!(strip(t), Type::Optional(_))).map(|(n, _)| n.clone()).collect();
                a.json(crate::schema::object(members, required));
                a.variants.push((v.name.clone(), Some(JSON)));
            }
        }
    } else if page {
        by.entry(route.status).or_default().html = true;
        if kit_type(prog, &ret, "Page") {
            by.entry(303).or_default().header("Location");
        }
    } else if is_void(&ret) || bodiless(route.status) {
        by.entry(route.status).or_default();
    } else {
        let s = schemas.schema(&ret, false);
        by.entry(route.status).or_default().json(s);
    }
    // 2. the declared failures
    for (code, status) in &route.failures {
        let a = by.entry(*status).or_default();
        if page { a.html = true } else { a.problem = true }
        a.code(code);
        if let Some(t) = error_type(prog, code) {
            a.errors.insert(code.clone(), t);
        }
    }
    // 3. the host's answers once the route is matched
    let sessions = ctx.found.sessions;
    let unsafe_method = matches!(route.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE");
    let with_body = matches!(route.method.as_str(), "POST" | "PUT" | "PATCH");
    let form = route.params.iter().any(|p| p.place == "body" && crate::form_of(prog, &p.ty).is_some());
    let refuse = |by: &mut BTreeMap<u16, Answer>, status: u16, code: &str, html: bool| {
        let a = by.entry(status).or_default();
        if html { a.html = true } else { a.problem = true }
        a.code(code);
    };
    refuse(by, 400, "http.bad_query", false);
    if form {
        refuse(by, 400, "http.bad_body", false);
    }
    if needs_caller(route) {
        if page && sessions {
            // a page asks a browser to sign in: a GET or HEAD is sent to the login page (the kit's page with its body
            // left out, so `text/html` and empty), any other method refused
            if matches!(route.method.as_str(), "GET" | "HEAD") {
                let a = by.entry(303).or_default();
                a.header("Location");
                a.code("http.unauthorized");
                a.html = true;
            } else {
                refuse(by, 401, "http.unauthorized", true);
            }
            refuse(by, 403, "http.forbidden", true);
        } else {
            refuse(by, 401, "http.unauthorized", false);
            by.entry(401).or_default().header("WWW-Authenticate");
            refuse(by, 403, "http.forbidden", false);
            if !route.scopes.is_empty() {
                // the scope step's 403 names the endpoint's scopes (RFC 6750 3.1; design-auth 2.3.5; X-1417); a 403 of the
                // `auth:` rule or of a session's CSRF check comes without the header
                let a = by.entry(403).or_default();
                if route.auth.is_none() && !(sessions && unsafe_method) {
                    a.header("WWW-Authenticate");
                } else {
                    let scope = J::obj()
                        .with("description", J::str("Sent with a refusal for scope: `Bearer error=\"insufficient_scope\"` and the scopes the endpoint needs (RFC 6750 3.1)"))
                        .with("required", J::Bool(false))
                        .with("schema", J::obj().with("type", J::str("string")));
                    a.inline.push(("WWW-Authenticate", scope));
                }
            }
        }
        // an issuer's key set past its last use (design-auth 0.2, 2.3.3; X-1417)
        // a problem on every route, a page's too, as both dispatchers answer it (D-2879)
        if ctx.found.issuer {
            refuse(by, 503, "auth.keys_unavailable", false);
        }
    }
    if sessions && unsafe_method {
        // the session's CSRF check, on every unsafe method, writes the kit's page
        refuse(by, 403, "http.forbidden", true);
    }
    if with_body {
        refuse(by, 413, "http.too_large", false);
    }
    if form {
        refuse(by, 415, "http.unsupported_media_type", false);
    }
    let reads_request = !(page && matches!(route.method.as_str(), "GET" | "HEAD") && route.params.iter().all(|p| !matches!(p.place.as_str(), "path" | "query" | "body")));
    if reads_request {
        let a = by.entry(422).or_default();
        a.problem = true;
        a.code("codec.invalid");
        a.code("codec.unknown_field");
        for p in &route.params {
            if let Some(c) = crate::coercion_of(route, p) {
                for code in &c.codes {
                    a.code(code);
                }
                a.coercions.insert(p.name.clone(), c.function);
            }
        }
        a.open = Some("a refinement's or a type's own failure");
    }
    refuse(by, 429, "http.rate_limited", page);
    by.entry(429).or_default().header("Retry-After");
    if page {
        refuse(by, 500, "http.internal_error", true);
    } else {
        let a = by.entry(500).or_default();
        a.problem = true;
        a.open = Some("an undeclared failure's own code");
    }
    if sessions {
        // a session the host cannot load is the kit's error page, on any route
        refuse(by, 500, "http.internal_error", true);
    }
    refuse(by, 503, "http.timeout", page);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_of<'a>(r: &'a J, media: &str) -> Option<&'a J> {
        r.get("content").and_then(|c| c.get(media)).and_then(|m| m.get("schema"))
    }

    #[test]
    fn a_status_lists_its_variants_then_its_codes_and_an_open_code_last() {
        let mut a = Answer::default();
        a.variants.push(("Unavailable".into(), Some(PROBLEM)));
        a.problem = true;
        a.code("http.timeout");
        a.code("data.busy");
        a.open = Some("an undeclared failure's own code");
        let r = a.write(503);
        assert_eq!(r.get("description").and_then(J::as_str), Some("Service Unavailable: Unavailable, data.busy, http.timeout, or an undeclared failure's own code"));
        // an open code leaves the problem's `code` as the component has it
        assert_eq!(schema_of(&r, PROBLEM).map(J::line), Some("{\"$ref\": \"#/components/schemas/Problem\"}".to_string()));
        assert_eq!(r.get("x-fortis-variants").map(J::line), Some("{\"Unavailable\": \"application/problem+json\"}".to_string()));
    }

    #[test]
    fn a_closed_status_narrows_the_problem_code_to_its_codes() {
        let mut a = Answer { problem: true, ..Answer::default() };
        a.code("orders.no_such_order");
        a.code("data.gone");
        a.errors.insert("orders.no_such_order".into(), "NoSuchOrder".into());
        let r = a.write(404);
        let code = schema_of(&r, PROBLEM).and_then(|s| s.get("properties")).and_then(|p| p.get("code")).unwrap();
        assert_eq!(code.line(), "{\"enum\": [\"data.gone\", \"orders.no_such_order\"]}");
        assert_eq!(r.get("x-fortis-errors").map(J::line), Some("{\"orders.no_such_order\": \"NoSuchOrder\"}".to_string()));
    }

    #[test]
    fn every_answer_carries_its_request_id_and_its_own_headers() {
        let mut a = Answer::default();
        a.header("Retry-After");
        a.header("Retry-After");
        let r = a.write(429);
        assert_eq!(r.get("headers").map(J::line), Some("{\"X-Request-Id\": {\"$ref\": \"#/components/headers/RequestId\"}, \"Retry-After\": {\"$ref\": \"#/components/headers/RetryAfter\"}}".to_string()));
        // nothing answered with a body: no `content`
        assert!(r.get("content").is_none());
    }

    #[test]
    fn several_bodies_at_one_status_are_one_of_them() {
        let mut a = Answer::default();
        a.json(J::obj().with("type", J::str("string")));
        a.json(J::obj().with("type", J::str("string")));
        a.json(J::obj().with("type", J::str("boolean")));
        let r = a.write(200);
        assert_eq!(schema_of(&r, JSON).map(J::line), Some("{\"oneOf\": [{\"type\": \"string\"}, {\"type\": \"boolean\"}]}".to_string()));
        assert!(bodiless(204) && bodiless(304) && bodiless(101) && !bodiless(200));
        assert_eq!(reason(422), "Unprocessable Content");
    }
}
