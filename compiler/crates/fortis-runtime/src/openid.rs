//! OpenID Connect sign-in for `fortis.security.openid` (Platform 8.4; design-auth 1.3; X-1418), for the VM and native
//! code, as `interpreter/openid.py` implements it for the interpreter: the provider, the flow table (data/openid.rs),
//! `begin`, `complete`, `signOut` and `verifiedEmail`. The case tables tests/cases/auth/openid.json and
//! openid_setup.json are the arbiter (fortis-runtime/tests/openid.rs runs them with the Python harness's rules).
//!
//! Nothing secret reaches a record, a response, a page or a failure (design-auth 0.7): the client secret goes only into
//! the token request; the PKCE verifier, the code and the tokens are never returned; and the state, the nonce and the
//! binding value leave only where the protocol puts them, `begin`'s redirect to the issuer and its binding cookie
//! (D-2877). A refusal of `complete` is one of the kit's two declared errors, and its reason, one fixed code, goes to the
//! request's `warn` record `sign-in refused`.
//!
//! `begin` and `complete` read the request a handler runs for (its `Cookie` headers, its target, the application's
//! clock), which no handler parameter carries: the dispatcher activates it around a handler's call (`activate`), and the
//! relay carries it to the program's thread, where the application's clock stamps it, as it carries the session.
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::auth::{self, array, get, object};
use crate::client;
use crate::data::openid::Flow;
use crate::data::{DataError, Database, ErrorKind};
use crate::issuers::{self, Issuer};
use crate::json;

pub use crate::data::openid::TABLE;

/// The cookie that binds a sign-in to the browser that began it.
pub const BINDING: &str = "__Host-fortis-openid";
pub const BINDING_ATTRS: &str = "; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=600";
/// Seconds a sign-in in progress lives.
pub const FLOW_LIFETIME: i64 = 600;
/// Characters of an authorisation code.
pub const CODE_MAX: usize = 2048;
/// Bytes read of the token endpoint's answer.
pub const TOKEN_BODY_MAX: u64 = 64 * 1024;
/// The message of the request's record of a refused sign-in.
pub const REFUSED: &str = "sign-in refused";
pub const CANCELLED: &str = "auth.cancelled";
pub const FAILED: &str = "auth.sign_in";

// ---- small pieces ---------------------------------------------------------------------------------------------------

fn b64u(raw: &[u8]) -> String {
    json::base64url_encode(raw)
}

fn sha256_hex(text: &str) -> String {
    crate::telemetry::sha256(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Standard base64 with padding (RFC 4648 4), for the token request's `Authorization: Basic`.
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

/// 32 bytes from the operating system, in unpadded base64url: 43 characters.
pub fn draw() -> Result<String, DataError> {
    use ring::rand::SecureRandom;
    let mut raw = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| DataError { kind: ErrorKind::Unavailable, detail: "sign-in random source unavailable".into(), column: String::new() })?;
    Ok(b64u(&raw))
}

/// Percent-encoding with RFC 3986's unreserved characters kept, as Python's `quote(text, safe="-._~")` writes it.
pub fn pct(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Text as Python's `str.strip()` leaves it: without leading and trailing whitespace by `str.isspace` (Unicode's
/// White_Space and the four separators U+001C to U+001F).
fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// 43 characters of base64url: the form `begin` writes a state and a binding value in.
fn b64_43(text: &str) -> bool {
    text.len() == 43 && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// A scope token (RFC 6749 3.3): one or more of `!`, `#` to `[` and `]` to `~`.
fn is_scope(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c == '!' || ('#'..='[').contains(&c) || (']'..='~').contains(&c))
}

/// A member's text when it is a JSON string.
fn text_of(v: &str) -> Option<String> {
    if v.starts_with('"') { json::string_value(v) } else { None }
}

// ---- the provider -----------------------------------------------------------------------------------------------------

/// An origin: `https://` and a host, with a port or not, or `http://` and a loopback host; nothing after it.
pub fn site_ok(site: &str) -> bool {
    let Some((scheme, host, path, query)) = issuers::split_url(site) else { return false };
    if site.chars().count() > issuers::URL_MAX {
        return false;
    }
    path.is_empty() && query.is_none() && (scheme == "https" || issuers::LOOPBACK.contains(&host.as_str()))
}

/// This application as a client of one issuer: what `OpenIdProvider.create` settled on.
pub struct Provider {
    pub issuer: Arc<Issuer>,
    pub database: Database,
    pub client_id: String,
    client_secret: String,
    pub site: String,
    pub scopes: Vec<String>,
    /// the ID token's algorithms, narrowed to those the issuer lists
    pub algorithms: Vec<String>,
    /// `client_secret_basic`, else `client_secret_post`
    pub basic: bool,
    /// the issuer's client, for the token request
    pub settings: client::Settings,
}

/// A refusal of `create`: its code and payload (`auth.client`, or `network.not_allowed` with the host).
pub type Refusal = (&'static str, Vec<(&'static str, String)>);

/// `OpenIdProvider.create`: the provider of the issuer held as `issuer_handle`, or its refusal, checked in
/// `openid.py`'s order. `settings` are the issuer's client's: the token endpoint's host is checked against its egress
/// list, and nothing is sent.
#[allow(clippy::too_many_arguments)]
pub fn create(issuer_handle: &str, settings: &client::Settings, database: Database, client_id: &str, client_secret: &str, site: &str, scopes: &[String], algorithms: &[String]) -> Result<Provider, Refusal> {
    let issuer = issuers::held(issuer_handle).ok_or(("auth.missing", vec![]))?;
    let refuse = || ("auth.client", vec![]);
    let meta = &issuer.meta;
    if issuers::blank(client_id) || !site_ok(site) {
        return Err(refuse());
    }
    if !scopes.iter().any(|s| s == "openid") || !scopes.iter().all(|s| is_scope(s)) {
        return Err(refuse());
    }
    if algorithms.is_empty() || algorithms.iter().any(|a| a.starts_with("HS")) {
        return Err(refuse());
    }
    let (Some(_), Some(token_endpoint)) = (&meta.authorization_endpoint, &meta.token_endpoint) else { return Err(refuse()) };
    if meta.code_challenge_methods.as_ref().is_some_and(|m| !m.iter().any(|x| x == "S256")) {
        return Err(refuse());
    }
    let basic = match &meta.token_auth_methods {
        None => true,
        Some(m) if m.iter().any(|x| x == "client_secret_basic") => true,
        Some(m) if m.iter().any(|x| x == "client_secret_post") => false,
        Some(_) => return Err(refuse()),
    };
    let mut chosen = algorithms.to_vec();
    if let Some(listed) = &meta.id_token_algorithms {
        chosen.retain(|a| listed.contains(a));
        if chosen.is_empty() {
            return Err(refuse());
        }
    }
    let host = issuers::split_url(token_endpoint).map(|(_, h, _, _)| h).unwrap_or_default();
    if !crate::egress::permits(settings.hosts.as_ref(), &host) {
        return Err((crate::egress::NOT_ALLOWED, vec![("host", crate::egress::shown(&host).to_string())]));
    }
    Ok(Provider {
        issuer,
        database,
        client_id: client_id.to_string(),
        client_secret: client_secret.to_string(),
        site: site.to_string(),
        scopes: scopes.to_vec(),
        algorithms: chosen,
        basic,
        settings: settings.clone(),
    })
}

// ---- begin ------------------------------------------------------------------------------------------------------------

/// `next` kept when it is a local path (`LocalPath`'s rule), else dropped.
pub fn local_next(text: Option<&str>) -> Option<String> {
    text.filter(|t| crate::web::local_path(t)).map(str::to_string)
}

/// The one `__Host-fortis-openid` cookie of the right form the request's `Cookie` headers carry, or None.
pub fn binding_of(cookie_headers: &[String]) -> Option<String> {
    let mut found = Vec::new();
    for value in cookie_headers {
        for part in value.split(';') {
            if let Some((k, v)) = py_strip(part).split_once('=') {
                if k == BINDING {
                    found.push(py_strip(v).to_string());
                }
            }
        }
    }
    (found.len() == 1 && b64_43(&found[0])).then(|| found.remove(0))
}

/// (Location, the binding cookie to set): records the flow in one write transaction that also deletes the expired ones
/// (design-auth 1.3.2). `session_id` is the request's session identifier, when it has a session. The cookie keeps the
/// value of the one the request carries, so that a second click of "sign in" does not spoil the first, and is set
/// every time, so that its `Max-Age` is this flow's: a cookie kept from a sign-in begun nearly 10 minutes before would
/// expire before this one returns (D-3146).
pub fn begin(p: &Provider, cookies: &[String], session_id: Option<&str>, return_to: &str, next: Option<&str>, now: i64) -> Result<(String, String), DataError> {
    let (state, nonce, verifier) = (draw()?, draw()?, draw()?);
    let challenge = b64u(&crate::telemetry::sha256(verifier.as_bytes()));
    let binding = match binding_of(cookies) {
        Some(b) => b,
        None => draw()?,
    };
    let set_cookie = format!("{BINDING}={binding}{BINDING_ATTRS}");
    let redirect_uri = format!("{}{return_to}", p.site);
    let flow = Flow {
        state_hash: sha256_hex(&state),
        binding_hash: sha256_hex(&binding),
        nonce: nonce.clone(),
        verifier,
        issuer: p.issuer.meta.issuer.clone(),
        client_id: p.client_id.clone(),
        redirect_uri: redirect_uri.clone(),
        next: local_next(next),
        session_hash: session_id.filter(|s| !s.is_empty()).map(sha256_hex),
        expires: now.saturating_add(FLOW_LIFETIME),
    };
    p.database.openid_begin(&flow, now)?;
    let query = [
        ("response_type", "code".to_string()),
        ("client_id", p.client_id.clone()),
        ("redirect_uri", redirect_uri),
        ("scope", p.scopes.join(" ")),
        ("state", state),
        ("nonce", nonce),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".to_string()),
    ];
    let joined: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", pct(v))).collect();
    let endpoint = p.issuer.meta.authorization_endpoint.clone().unwrap_or_default();
    let joiner = if endpoint.contains('?') { "&" } else { "?" };
    // `Location` is ASCII on the wire, as `Page.redirect`'s is (Platform 4.2; D-2873)
    Ok((crate::web::location(&format!("{endpoint}{joiner}{}", joined.join("&"))), set_cookie))
}

// ---- complete ---------------------------------------------------------------------------------------------------------

/// A redirect URI without its query and fragment: the route a return arrives at.
pub fn route_of(redirect_uri: &str) -> &str {
    let end = redirect_uri.find(['?', '#']).unwrap_or(redirect_uri.len());
    &redirect_uri[..end]
}

/// Whether a return at `path` with `query` comes back to the flow's `redirect_uri`, all of it: its route (`site` joined
/// with the path, D-2876), and each key of its query with exactly the values it has there, in order, which the issuer
/// keeps while it appends its own (RFC 6749 3.1.2; D-3146). A key the redirect URI does not name is the issuer's.
pub fn returns_to(redirect_uri: &str, site: &str, path: &str, query: &[(String, String)]) -> bool {
    if route_of(redirect_uri) != format!("{site}{path}") {
        return false;
    }
    let own = redirect_uri.split('#').next().unwrap_or("").split_once('?').map_or("", |(_, q)| q);
    let Some(expected) = crate::dispatch::query_pairs(own) else { return false };
    let values = |pairs: &[(String, String)], key: &str| -> Vec<String> { pairs.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect() };
    expected.iter().all(|(key, _)| values(query, key) == values(&expected, key))
}

/// A completed sign-in: the issuer, the subject, the ID token's payload (its JSON text) and the flow's `next`.
#[derive(Clone, Debug, PartialEq)]
pub struct Completed {
    pub issuer: String,
    pub subject: String,
    pub payload: String,
    pub next: Option<String>,
}

/// Why `complete` gave no sign-in: a refusal (`auth.cancelled` or `auth.sign_in`, and the reason the request's record
/// names), or the data kit's failure.
#[derive(Clone, Debug, PartialEq)]
pub enum Failed {
    Refused { code: &'static str, reason: String },
    Data(DataError),
}

impl From<DataError> for Failed {
    fn from(e: DataError) -> Failed {
        Failed::Data(e)
    }
}

fn refuse<T>(reason: &str) -> Result<T, Failed> {
    Err(Failed::Refused { code: FAILED, reason: reason.to_string() })
}

/// (well formed, the value): a key given twice is not well formed.
fn query_once<'q>(query: &'q [(String, String)], name: &str) -> (bool, Option<&'q str>) {
    let values: Vec<&str> = query.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect();
    if values.len() > 1 {
        return (false, None);
    }
    (true, values.first().copied())
}

/// What the token request posts and gives back: `exchange(form, headers)` is (status, body), or the client's failure
/// code.
pub type Exchange<'e> = &'e mut dyn FnMut(&str, &[(String, String)]) -> Result<(u16, String), String>;

/// The return from the issuer (design-auth 1.3.3), each step refused on its own and in `openid.py`'s order: the query's
/// `state`, the flow it names (taken once), this browser, this provider and route, this session, the issuer's `error`,
/// `iss`, the `code`, the token request, then the ID token.
pub fn complete(p: &Provider, query: &[(String, String)], path: &str, cookies: &[String], session_id: Option<&str>, now: i64, exchange: Exchange) -> Result<Completed, Failed> {
    let meta = &p.issuer.meta;
    let state = match query_once(query, "state") {
        (true, Some(s)) if b64_43(s) => s,
        _ => return refuse("auth.state"),
    };
    let row = p.database.openid_take(&sha256_hex(state))?;
    let Some(flow) = row.filter(|f| f.expires > now) else { return refuse("auth.state") };
    match binding_of(cookies) {
        Some(binding) if auth::same_key(&sha256_hex(&binding), &flow.binding_hash) => {}
        _ => return refuse("auth.state"),
    }
    // the return: the flow's redirect URI, its route and the values of its own query, which the issuer returns with
    // the code and state appended (RFC 6749 3.1.2; D-2876, D-3146)
    if flow.issuer != meta.issuer || flow.client_id != p.client_id || !returns_to(&flow.redirect_uri, &p.site, path, query) {
        return refuse("auth.state");
    }
    if let Some(hash) = &flow.session_hash {
        if !session_id.is_some_and(|s| auth::same_key(&sha256_hex(s), hash)) {
            return refuse("auth.state");
        }
    }
    match query_once(query, "error") {
        (false, _) => return refuse("auth.provider"),
        (true, Some("access_denied")) => return Err(Failed::Refused { code: CANCELLED, reason: CANCELLED.to_string() }),
        (true, Some(_)) => return refuse("auth.provider"),
        (true, None) => {}
    }
    match query_once(query, "iss") {
        (true, Some(iss)) if iss == meta.issuer => {}
        (true, None) if !meta.iss_parameter => {}
        _ => return refuse("auth.issuer"),
    }
    let code = match query_once(query, "code") {
        (true, Some(c)) if (1..=CODE_MAX).contains(&c.chars().count()) && c.chars().all(|ch| ('\u{21}'..='\u{7e}').contains(&ch)) => c,
        _ => return refuse("auth.provider"),
    };
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", flow.redirect_uri.clone()),
        ("code_verifier", flow.verifier.clone()),
    ];
    let mut headers = vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()), ("Accept".to_string(), "application/json".to_string())];
    if p.basic {
        // RFC 6749 2.3.1: each form-encoded, then Basic
        let pair = format!("{}:{}", pct(&p.client_id), pct(&p.client_secret));
        headers.push(("Authorization".to_string(), format!("Basic {}", b64_std(pair.as_bytes()))));
    } else {
        form.push(("client_id", p.client_id.clone()));
        form.push(("client_secret", p.client_secret.clone()));
    }
    let body: Vec<String> = form.iter().map(|(k, v)| format!("{k}={}", pct(v))).collect();
    let (status, answer) = exchange(&body.join("&"), &headers).map_err(|code| Failed::Refused { code: FAILED, reason: code })?;
    let answer = if status == 200 { object(answer.as_bytes()) } else { None };
    let token_type = answer.as_ref().and_then(|a| get(a, "token_type")).and_then(text_of);
    let id_token = answer.as_ref().and_then(|a| get(a, "id_token")).and_then(text_of);
    let (Some(token_type), Some(id_token)) = (token_type, id_token) else { return refuse("auth.provider") };
    if token_type.to_lowercase() != "bearer" {
        return refuse("auth.provider");
    }
    if let Some(unavailable) = p.issuer.refresh(&id_token, auth::MAX_ISSUED_TOKEN) {
        return refuse(unavailable);
    }
    let payload = match p.issuer.verify_id_token(crate::auth_ring::verify_signature, &id_token, &p.client_id, &p.algorithms, now as i128) {
        Ok(payload) => payload,
        Err(code) => return refuse(code),
    };
    let claims = object(payload.as_bytes()).unwrap_or_default();
    let others = get(&claims, "aud").filter(|a| a.starts_with('[')).and_then(array).is_some_and(|members| members.iter().any(|m| text_of(m).as_deref() != Some(p.client_id.as_str())));
    let azp = get(&claims, "azp");
    if (others && azp.is_none()) || azp.is_some_and(|a| text_of(a).as_deref() != Some(p.client_id.as_str())) {
        return refuse("auth.audience");
    }
    match get(&claims, "iat").and_then(auth::numeric_date) {
        Some(iat) if iat <= now as i128 + auth::LEEWAY => {}
        _ => return refuse("auth.claims"),
    }
    match get(&claims, "nonce").and_then(text_of) {
        Some(got) if auth::same_key(&got, &flow.nonce) => {}
        _ => return refuse("auth.nonce"),
    }
    let subject = match get(&claims, "sub").and_then(text_of) {
        Some(s) if (1..=255).contains(&s.chars().count()) => s,
        _ => return refuse("auth.claims"),
    };
    Ok(Completed { issuer: meta.issuer.clone(), subject, payload, next: flow.next })
}

/// The token request through the issuer's client (no redirect, 10 seconds or the client's shorter timeout, at most
/// 64 KiB read): (status, body), or the client's failure code.
pub fn token_request(p: &Provider, form: &str, headers: &[(String, String)]) -> Result<(u16, String), String> {
    let settings = client::Settings { max_body: TOKEN_BODY_MAX, ..issuers::fetch_settings(&p.settings) };
    let endpoint = p.issuer.meta.token_endpoint.clone().unwrap_or_default();
    client::request(&settings, "POST", &endpoint, headers, form).map(|r| (r.status, r.body)).map_err(|r| r.code.to_string())
}

/// Where `signOut(then)` sends the browser: the end-session endpoint with `client_id` and `post_logout_redirect_uri`,
/// or `then` when the issuer names none.
pub fn sign_out(p: &Provider, then: &str) -> String {
    match &p.issuer.meta.end_session_endpoint {
        // `Location` is ASCII on the wire, as `Page.redirect`'s is (Platform 4.2; D-2873)
        None => crate::web::location(then),
        Some(end) => {
            let joiner = if end.contains('?') { "&" } else { "?" };
            crate::web::location(&format!("{end}{joiner}client_id={}&post_logout_redirect_uri={}", pct(&p.client_id), pct(&format!("{}{then}", p.site))))
        }
    }
}

/// The `email` claim of a sign-in's payload when `email_verified` is `true`, else None.
pub fn verified_email(payload: &str) -> Option<String> {
    let claims = object(payload.as_bytes()).unwrap_or_default();
    let email = get(&claims, "email").and_then(text_of)?;
    (get(&claims, "email_verified") == Some("true")).then_some(email)
}

/// The request's record of a refused sign-in: `warn`, `sign-in refused`, the reason alone as its field.
pub fn refused(reason: &str, request: &str, route: &str) {
    let (json, text) = crate::records::request_log("warn", REFUSED, "host", &[("reason", reason)], request, route);
    crate::records::write(&json, &text);
}

// ---- the request a handler runs for -----------------------------------------------------------------------------------

/// The request a handler runs for, as `begin` and `complete` read it: its `Cookie` headers, its target and the
/// application's clock, in whole seconds, when the handler was called.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub cookies: Vec<String>,
    pub target: String,
    pub now: i64,
}

/// The request a thread's handler runs for, as the relay carries it.
pub type Context = Option<Arc<Request>>;

thread_local! { static ACTIVE: RefCell<Context> = const { RefCell::new(None) }; }

/// The request of the dispatcher's `req`, at `now`.
pub fn of(req: &crate::dispatch::Request, now: i64) -> Context {
    let cookies = req.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.clone()).collect();
    Some(Arc::new(Request { cookies, target: req.target.clone(), now }))
}

/// The same request at `now`, the application's clock on the thread that runs its handler.
pub fn at(context: Context, now: i64) -> Context {
    context.map(|r| Arc::new(Request { now, ..(*r).clone() }))
}

/// The request this thread's handler runs for.
pub fn capture() -> Context {
    ACTIVE.with(|a| a.borrow().clone())
}

/// The previous request, restored when this is dropped.
pub struct Guard(Context);

impl Drop for Guard {
    fn drop(&mut self) {
        ACTIVE.with(|a| *a.borrow_mut() = self.0.take());
    }
}

/// `context` is this thread's request until the guard is dropped.
pub fn activate(context: Context) -> Guard {
    Guard(ACTIVE.with(|a| std::mem::replace(&mut *a.borrow_mut(), context)))
}

/// What `begin` and `complete` read of the request a handler runs for: its cookies, its path and query, its session's
/// identifier when it has one, and the application's clock.
#[derive(Clone, Debug)]
pub struct Here {
    pub cookies: Vec<String>,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub session: Option<String>,
    pub now: i64,
}

/// The request this thread's handler runs for, or None outside a handler.
pub fn here() -> Option<Here> {
    let r = capture()?;
    let target = r.target.split('#').next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Some(Here {
        cookies: r.cookies.clone(),
        path: path.to_string(),
        query: crate::dispatch::query_pairs(query).unwrap_or_default(),
        session: crate::sessions::id(),
        now: r.now,
    })
}

/// `begin` for the request `here`.
pub fn begin_here(p: &Provider, here: &Here, return_to: &str, next: Option<&str>) -> Result<(String, String), DataError> {
    begin(p, &here.cookies, here.session.as_deref(), return_to, next, here.now)
}

/// `complete` for the request `here`, its token request through the issuer's client.
pub fn complete_here(p: &Provider, here: &Here) -> Result<Completed, Failed> {
    complete(p, &here.query, &here.path, &here.cookies, here.session.as_deref(), here.now, &mut |form, headers| token_request(p, form, headers))
}

// ---- the backend's registry -------------------------------------------------------------------------------------------

fn registry() -> &'static Mutex<HashMap<String, Arc<Provider>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<Provider>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A fresh handle for `p`, by which an `OpenIdProvider` value finds it.
pub fn register(p: Provider) -> String {
    let handle = issuers::fresh_handle();
    registry().lock().unwrap_or_else(|e| e.into_inner()).insert(handle.clone(), Arc::new(p));
    handle
}

/// The provider held as `handle`.
pub fn held(handle: &str) -> Option<Arc<Provider>> {
    registry().lock().unwrap_or_else(|e| e.into_inner()).get(handle).cloned()
}

/// `OpenIdProvider.create` from the issuer's own client: the handle of the provider, or the refusal.
#[allow(clippy::too_many_arguments)]
pub fn create_held(issuer_handle: &str, database: Database, client_id: &str, client_secret: &str, site: &str, scopes: &[String], algorithms: &[String]) -> Result<String, Refusal> {
    let settings = issuers::held(issuer_handle).and_then(|i| i.settings.clone()).unwrap_or_default();
    create(issuer_handle, &settings, database, client_id, client_secret, site, scopes, algorithms).map(register)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_base64_pads_as_python_writes_it() {
        assert_eq!(b64_std(b"shop:client-secret-0123456789"), "c2hvcDpjbGllbnQtc2VjcmV0LTAxMjM0NTY3ODk=");
        assert_eq!(b64_std(b"ab"), "YWI=");
        assert_eq!(b64_std(b"abc"), "YWJj");
        assert_eq!(b64_std(b"a"), "YQ==");
    }

    #[test]
    fn percent_encoding_keeps_the_unreserved_characters() {
        assert_eq!(pct("https://shop.test/a b~_-.é"), "https%3A%2F%2Fshop.test%2Fa%20b~_-.%C3%A9");
    }

    #[test]
    fn the_binding_is_the_one_cookie_of_its_form() {
        let v = "K".repeat(43);
        assert_eq!(binding_of(&[format!("a=b; {BINDING}={v}")]), Some(v.clone()));
        assert_eq!(binding_of(&[format!("{BINDING}={v}"), format!("{BINDING}={v}")]), None);
        assert_eq!(binding_of(&[format!("{BINDING}=short")]), None);
        assert_eq!(binding_of(&[format!("\u{1c}{BINDING}= {v} ")]), Some(v));
    }

    #[test]
    fn a_return_comes_back_to_all_of_its_redirect_uri() {
        let q = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let uri = "https://shop.test/done?from=menu&tab=2";
        assert!(returns_to(uri, "https://shop.test", "/done", &q(&[("code", "c"), ("tab", "2"), ("from", "menu"), ("state", "s")])));
        assert!(!returns_to(uri, "https://shop.test", "/done", &q(&[("from", "menu"), ("code", "c")])));
        assert!(!returns_to(uri, "https://shop.test", "/done", &q(&[("from", "menu"), ("from", "menu"), ("tab", "2")])));
        assert!(!returns_to(uri, "https://shop.test", "/other", &q(&[("from", "menu"), ("tab", "2")])));
        assert!(returns_to("https://shop.test/done?q=a%20b", "https://shop.test", "/done", &q(&[("q", "a b")])));
        assert!(returns_to("https://shop.test/done", "https://shop.test", "/done", &q(&[("session_state", "x")])));
        assert!(!returns_to("https://shop.test/done?q=%zz", "https://shop.test", "/done", &q(&[("q", "%zz")])));
    }

    #[test]
    fn a_site_is_an_origin() {
        for (site, ok) in [("https://shop.test", true), ("https://shop.test:8443", true), ("http://127.0.0.1:8080", true), ("http://localhost", true),
            ("https://shop.test/", false), ("https://shop.test?x", false), ("http://shop.test", false), ("ftp://shop.test", false)] {
            assert_eq!(site_ok(site), ok, "{site}");
        }
    }
}
