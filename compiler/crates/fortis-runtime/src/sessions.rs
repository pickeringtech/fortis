//! Request-local sessions and signed double-submit cookies (Platform 8.2; X-1012).
#![forbid(unsafe_code)]
use crate::{data::{Database, DataError, ErrorKind}, dispatch::{Request, Answer}};
use ring::{hmac, rand::{SecureRandom, SystemRandom}};
use std::{cell::RefCell, collections::HashMap, sync::{Arc, Mutex, OnceLock}};

pub const SESSION: &str = "__Host-fortis-session";
pub const CSRF: &str = "__Host-fortis-csrf";
const ATTRS: &str = "; HttpOnly; Secure; SameSite=Lax; Path=/";
#[derive(Clone)]
struct Config { database: Database, key: Vec<u8>, lifetime: i64, login: String }
static CONFIGS: OnceLock<Mutex<HashMap<String, Config>>> = OnceLock::new();
pub type Context = Option<Arc<Mutex<State>>>;
thread_local! { static ACTIVE: RefCell<Context> = const { RefCell::new(None) }; }
pub fn set(context: Context) { ACTIVE.with(|a| *a.borrow_mut() = context); }
pub fn capture() -> Context { ACTIVE.with(|a| a.borrow().clone()) }
pub struct Guard(Context);
impl Drop for Guard { fn drop(&mut self) { ACTIVE.with(|a| *a.borrow_mut() = self.0.take()); } }
pub fn activate(context: Context) -> Guard { Guard(ACTIVE.with(|a| std::mem::replace(&mut *a.borrow_mut(), context))) }
fn with_state<T>(f: impl FnOnce(Option<&mut State>) -> T) -> T {
    let context = capture();
    let mut state = context.as_ref().map(|s| s.lock().unwrap_or_else(|e| e.into_inner()));
    f(state.as_deref_mut())
}
pub struct State {
    config: Config, handle: String, now: i64, id: Option<String>, secret: Option<String>,
    caller: Option<String>, token: String, valid: bool, cookies: Vec<String>, error: bool,
}
fn unavailable(message: &str) -> DataError { DataError { kind: ErrorKind::Unavailable, detail: message.into(), column: String::new() } }
fn random() -> Result<String, DataError> {
    let mut raw = [0;32]; SystemRandom::new().fill(&mut raw).map_err(|_| unavailable("session random source unavailable"))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}
fn hex32(s: &str) -> bool { s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }
fn digest(s: &str) -> String { crate::telemetry::sha256(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() }
pub fn configure(database: Database, key: &str, lifetime_ns: i128, login: &str) -> Result<String, DataError> {
    if key.len() < 32 || lifetime_ns <= 0 { return Err(unavailable("session key requires 32 bytes and lifetime must be positive")); }
    let handle = random()?;
    CONFIGS.get_or_init(Default::default).lock().map_err(|_| unavailable("session configuration lock poisoned"))?.insert(handle.clone(), Config {
        database, key: key.as_bytes().to_vec(), lifetime: (lifetime_ns / 1_000_000_000).max(1) as i64, login: login.into(),
    });
    Ok(handle)
}
fn values<'a>(headers: &'a [(String,String)], name: &str) -> Vec<&'a str> { headers.iter().filter(|(k,_)| k.eq_ignore_ascii_case(name)).map(|(_,v)| v.as_str()).collect() }
fn one<'a>(headers: &'a [(String,String)], name: &str) -> Option<&'a str> { let v = values(headers,name); if v.len() == 1 { Some(v[0]) } else { None } }
fn cookie(headers: &[(String,String)], name: &str) -> Option<String> {
    let found: Vec<_> = values(headers, "cookie").into_iter().flat_map(|s| s.split(';')).filter_map(|s| s.trim().split_once('='))
        .filter(|(k,_)| *k == name).map(|(_,v)| v.trim().to_string()).collect();
    if found.len() == 1 { found.into_iter().next() } else { None }
}
impl State {
    fn signature(&self, nonce: &str) -> String {
        let message = format!("fortis.csrf.v1\n{}\n{}\n{nonce}", self.id.as_deref().unwrap_or(""), self.secret.as_deref().unwrap_or(""));
        hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &self.config.key), message.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
    fn new_token(&self) -> Result<String, DataError> { let n = random()?; Ok(format!("{n}.{}", self.signature(&n))) }
    fn valid_token(&self, value: &str) -> bool {
        let Some((nonce, signature)) = value.split_once('.') else { return false; };
        hex32(nonce) && hex32(signature) && crate::auth::same_key(signature, &self.signature(nonce))
    }
}
pub fn begin(config: Option<&str>, headers: &[(String,String)], now: i64) {
    ACTIVE.with(|a| *a.borrow_mut() = None);
    let Some(config) = config.and_then(|key| CONFIGS.get()?.lock().ok()?.get(key).cloned()) else { return; };
    let mut state = State { config, handle: random().unwrap_or_default(), now, id: None, secret: None, caller: None, token: String::new(), valid: false, cookies: Vec::new(), error: false };
    if let Some(id) = cookie(headers, SESSION).filter(|s| hex32(s)) {
        match state.config.database.session_load(&digest(&id), now) {
            Ok(Some((caller, secret))) if hex32(&secret) => { state.id = Some(id); state.secret = Some(secret); state.caller = Some(caller); }
            Ok(Some(_)) => state.error = true,
            Ok(None) => state.cookies.push(format!("{SESSION}={ATTRS}; Max-Age=0")),
            Err(_) => state.error = true,
        }
    }
    if let Some(token) = cookie(headers, CSRF).filter(|t| state.valid_token(t)) { state.token = token; state.valid = true; }
    else { match state.new_token() { Ok(t) => state.token = t, Err(_) => state.error = true } }
    ACTIVE.with(|a| *a.borrow_mut() = Some(Arc::new(Mutex::new(state))));
}
pub fn enabled() -> bool { ACTIVE.with(|a| a.borrow().is_some()) }
pub fn context() -> (String,String) { with_state(|s| s.map(|s| (s.handle.clone(),s.token.clone())).unwrap_or_default()) }
pub fn caller() -> Option<String> { with_state(|s| s.and_then(|s| s.caller.clone())) }
/// The identifier of the request's session, when it has one: what a sign-in begun in it is bound to (X-1418).
pub fn id() -> Option<String> { with_state(|s| s.and_then(|s| s.id.clone())) }
pub fn start(handle: &str, caller: &str) -> Result<(), DataError> {
    with_state(|state| {
        let s = state.filter(|s| s.handle == handle && !handle.is_empty()).ok_or_else(|| unavailable("session operation requires an active request with a session authenticator"))?;
        let id = random()?; let secret = random()?;
        let expiry = s.now.checked_add(s.config.lifetime).ok_or_else(|| unavailable("session expiry overflow"))?;
        s.config.database.session_start(s.id.as_deref().map(digest).as_deref(), &digest(&id), caller, &secret, expiry, s.now)?;
        s.id = Some(id.clone()); s.secret = Some(secret); s.caller = Some(caller.into()); s.token = s.new_token()?;
        s.cookies.retain(|c| !c.starts_with(&format!("{SESSION}=")));
        s.cookies.push(format!("{SESSION}={id}{ATTRS}")); Ok(())
    })
}
pub fn end(handle: &str) -> Result<(), DataError> {
    with_state(|state| {
        let s = state.filter(|s| s.handle == handle && !handle.is_empty()).ok_or_else(|| unavailable("session operation requires an active request with a session authenticator"))?;
        if let Some(id) = &s.id { s.config.database.session_end(&digest(id))?; }
        s.id = None; s.secret = None; s.caller = None; s.token = s.new_token()?;
        s.cookies.push(format!("{SESSION}={ATTRS}; Max-Age=0")); Ok(())
    })
}
pub fn load_failed() -> bool { with_state(|s| s.is_some_and(|s| s.error)) }
pub fn preflight(req: &Request) -> Option<Answer> { check(req, true) }
pub fn refusal(req: &Request) -> Option<Answer> { check(req, false) }
fn check(req: &Request, head_only: bool) -> Option<Answer> {
    with_state(|state| {
        let s = state?;
        if s.error { return Some(page(500, "http.internal_error")); }
        if !matches!(req.method.as_str(), "POST"|"PUT"|"PATCH"|"DELETE") { return None; }
        let sites = values(&req.headers,"sec-fetch-site");
        let origins = values(&req.headers,"origin");
        let origin_ok = if !sites.is_empty() { sites == ["same-origin"] } else {
            origins.is_empty() || origins.len() == 1 && same_origin(origins[0], one(&req.headers,"host").unwrap_or(""), req.secure)
        };
        let mut tokens: Vec<String> = values(&req.headers,"x-csrf-token").into_iter().map(str::to_string).collect();
        let kind = one(&req.headers,"content-type").unwrap_or("").split(';').next().unwrap_or("").trim();
        if kind.eq_ignore_ascii_case("multipart/form-data") {
            // an upload form's `_csrf` part, read as a URL-encoded field is (Platform 4.2, 8.2; X-1408)
            if head_only && tokens.is_empty() { return if origin_ok && s.valid { None } else { Some(page(403,"http.forbidden")) }; }
            let fields = crate::multipart::csrf_fields(&req.headers, req.bytes.as_deref().map_or(req.body.as_bytes(), Vec::as_slice)).unwrap_or_default();
            if fields.len() > 1 { return Some(page(403,"http.forbidden")); }
            if tokens.is_empty() { tokens = fields; }
        } else if kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            if head_only && tokens.is_empty() { return if origin_ok && s.valid { None } else { Some(page(403,"http.forbidden")) }; }
            if let Some(pairs) = crate::dispatch::query_pairs(&req.body.replace('+', " ")) {
                let fields: Vec<_> = pairs.into_iter().filter(|(k,_)| k == "_csrf").map(|(_,v)| v).collect();
                if fields.len() > 1 { return Some(page(403,"http.forbidden")); }
                if tokens.is_empty() { tokens = fields; }
            }
        }
        if !origin_ok || !s.valid || tokens.len() != 1 || !crate::auth::same_key(tokens.first().map(String::as_str).unwrap_or(""), &s.token) { Some(page(403,"http.forbidden")) } else { None }
    })
}
pub fn page(status: u16, code: &str) -> Answer {
    Answer { status, content: Some(crate::web::HTML), body: crate::web::error_document(status, code),
        failure: Some(code.into()), extra: crate::web::HEADERS.iter().map(|(k,v)| ((*k).into(),(*v).into())).collect(), log: None }
}
pub fn auth_answer(req: &Request, status: u16) -> Answer {
    let mut answer = page(status, if status == 401 { "http.unauthorized" } else { "http.forbidden" });
    if status == 401 && matches!(req.method.as_str(), "GET"|"HEAD") {
        with_state(|state| { if let Some(s) = state {
            let target = if req.target.starts_with('/') && !req.target.starts_with("//") && !req.target.contains('\\') && !req.target.chars().any(char::is_control) { req.target.as_str() } else { "/" };
            let encoded: String = target.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            let location = crate::web::location(&s.config.login);
            let (login, fragment) = location.split_once('#').map(|(a,b)| (a,format!("#{b}"))).unwrap_or((&location,String::new()));
            answer.status = 303; answer.body.clear(); answer.extra.push(("Location".into(), format!("{login}{}next={encoded}{fragment}", if login.contains('?') { "&" } else { "?" })));
        }});
    }
    answer
}
pub fn finish(answer: &mut Answer) {
    with_state(|state| { if let Some(s) = state {
        if answer.content.is_some_and(|c| c.starts_with("text/html")) {
            s.cookies.push(format!("{CSRF}={}{ATTRS}",s.token)); }
        // one `Cache-Control`, whoever adds it first (D-2878)
        let cached = answer.extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("cache-control"));
        if (!s.cookies.is_empty() || answer.extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))) && !cached {
            answer.extra.push(("Cache-Control".into(), "no-store".into()));
        }
        answer.extra.extend(std::mem::take(&mut s.cookies).into_iter().map(|c| ("Set-Cookie".into(),c)));
    }});
    set(None);
}


fn same_origin(origin: &str, host: &str, secure: bool) -> bool {
    let scheme = if secure { "https" } else { "http" };
    let Ok(expected) = crate::client::parse_url(&format!("{scheme}://{host}"), None) else { return false; };
    let Ok(given) = crate::client::parse_url(origin, None) else { return false; };
    !origin.contains(['?', '#']) && expected.target == "/" && given.target == "/" && !origin.ends_with('/')
        && (given.scheme, given.host, given.port) == (expected.scheme, expected.host, expected.port)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn origin_uses_connection_scheme_and_default_ports() {
        for (origin, host, secure, want) in [
            ("https://example.test", "example.test:443", true, true),
            ("http://example.test:80", "example.test", false, true),
            ("http://example.test", "example.test", true, false),
            ("https://example.test:444", "example.test", true, false),
            ("null", "example.test", true, false),
            ("https://evil.test@example.test", "example.test", true, false),
            ("https://example.test/", "example.test", true, false),
        ] { assert_eq!(same_origin(origin, host, secure), want, "{origin}"); }
    }
}
