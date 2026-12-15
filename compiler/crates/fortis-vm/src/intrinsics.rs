//! The intrinsics of the core library (trusted members without a Fortis body), each honouring the contract
//! written above its signature in library/fortis/*.ft and agreeing with interpreter/intrinsics.py. A fallible
//! intrinsic returns a failure value (the dynamic form of `Outcome`).

use crate::sync::{Cell, RefCell};
use std::collections::HashMap;
use crate::sync::Rc;

use fortis_runtime::{Decimal, Rounding};

use crate::machine::*;
use crate::value::*;

const INT_MIN: i128 = i64::MIN as i128;
const INT_MAX: i128 = i64::MAX as i128;

/// Arguments in source order, without their parameter names.
pub fn gather(vals: Vec<(String, Value)>) -> Vec<Value> {
    vals.into_iter().map(|(_, v)| v.deref()).collect()
}

/// A log statement (13, LANG-13-04): one `log` record on the diagnostic plane, never the program's output. `vals`
/// are the message, then each named field (Q8, X-889) in source order; the record carries `fields` only when the
/// statement names some, each field's text being its canonical text (6.10), a JSON string as its own content. The
/// flat record keeps `fields` as its JSON object (keys sorted, as every record's JSON line), and `field_order` as
/// the names in source order, which the text rendering follows.
pub fn log(vm: &mut Vm, name: &str, vals: Vec<(String, Value)>) -> R<Value> {
    // the writing function by its source name: a lambda's is its enclosing function's, as native names it
    let function = vm.stack.last().map(|n| n.split('#').next().unwrap_or("").to_string()).unwrap_or_else(|| "main".into());
    let mut vals = vals.into_iter().map(|(k, v)| (k, v.deref()));
    let message = vals.next().map(|(_, v)| display(&v)).unwrap_or_default();
    let mut fields: Vec<(String, String)> = Vec::new();
    for (k, v) in vals {
        let canonical = crate::codec::to_text(vm.prog, &v)?;
        fields.push((k, field_text(canonical)));
    }
    let mut rec: Record = vec![("kind".into(), "log".into()), ("level".into(), name[4..].to_string()), ("message".into(), message), ("function".into(), function)];
    if !fields.is_empty() {
        let obj = fortis_diag::Json::obj(fields.iter().map(|(k, v)| (k.as_str(), fortis_diag::Json::str(v.as_str()))));
        rec.push(("fields".into(), obj.to_line()));
        rec.push(("field_order".into(), fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(",")));
    }
    vm.emit(rec);
    Ok(Value::Void)
}

/// A log field's text (13, Q8; X-889): its value's canonical text (6.10), a JSON string as its own content.
pub fn field_text(canonical: String) -> String {
    if canonical.starts_with('"') {
        if let Ok(fortis_diag::Json::Str(s)) = fortis_diag::Json::parse(&canonical) {
            return s;
        }
    }
    canonical
}

pub fn builtin_type(v: &Value) -> &'static str {
    match v {
        Value::Array(_) => "Array",
        Value::FixedList(_, _) => "FixedList",
        Value::List(_) => "List",
        Value::Future(_) => "Future",
        Value::Task(_) => "Task",
        Value::Scope(_) => "Scope",
        Value::Bool(_) => "Bool",
        Value::Int(_) => "Int",
        Value::Str(_) => "String",
        Value::Builder(_) => "Builder",
        Value::Map(_) => "Map",
        Value::Set(_) => "Set",
        Value::Cursor(_) => "ListCursor",
        Value::Atomic(k, _) => {
            if &**k == "AtomicInt" {
                "AtomicInt"
            } else {
                "AtomicBool"
            }
        }
        Value::Mutex(_) => "Mutex",
        Value::Time(_) => "Timestamp",
        Value::Bytes(_) => "BytesView",
        Value::Dec(_) => "Decimal",
        Value::Dur(_) => "Duration",
        Value::Failure(_) => "Failure",
        Value::Cap(c) => cap_type(&c.kind),
        Value::Path(_) => "Path",
        Value::Secret(_) => "Secret",
        #[cfg(feature = "data")]
        Value::Database(_) => "Database",
        #[cfg(feature = "data")]
        Value::Db(_) => "Db",
        #[cfg(feature = "data")]
        Value::Tx(_) => "Tx",
        Value::File(_) => "File",
        Value::Scalar(_) => "Scalar",
        Value::SharedRef(_) => "Shared",
        Value::WeakRef(_) => "Weak",
        Value::Float(_) => "Float",
        Value::F32(_) => "Float32",
        _ => "?",
    }
}

fn cap_type(kind: &str) -> &'static str {
    match kind {
        "fileSystem" => "FileSystem",
        "network" => "Network",
        "clock" => "Clock",
        "random" => "Random",
        "environment" => "Environment",
        "process" => "Process",
        "supervisor" => "Supervisor",
        "console" => "Console",
        "secretAccess" => "SecretAccess",
        "rawSql" => "RawSql",
        _ => "?",
    }
}

/// The capability kind a host passes for a parameter of this type (a development session's handlers).
pub(crate) fn cap_kind(type_name: &str) -> Option<&'static str> {
    ["fileSystem", "network", "clock", "random", "environment", "process", "supervisor", "console", "secretAccess", "rawSql"].into_iter().find(|k| cap_type(k) == type_name)
}

/// Whether an intrinsic's result is a new value its caller owns, not a loan: `start`'s running server, which stops
/// when its owner destroys it, and the HTTP client's values (Platform 2.3; R13, X-932).
pub fn owned_result(name: &str) -> bool {
    crate::mail::handles(name) && name != "Mailer.send" || matches!(name, "LocalPath.parse" | "Passwords.hash" | "Sessions.cookie" | "SafeUrl.parse" | "Page.html" | "Page.redirect" | "Shown.blank" | "Shown.text" | "Shown.error" | "Shown.input" | "start" | "RunningServer.client" | "RunningServer.runJobs" | "RunningServer.advance" | "Header.of" | "kit:fortis.http.client:Header" | "kit:fortis.http.client:Client" | "kit:fortis.runtime:Tls" | "Response.text" | "Response.header" | "Upload.detectedType" | "FormPart.text" | "FormPart.file" | "Download.of") || name.starts_with("Client.")
        // an issuer, a test's issuer and its claims are values their caller owns (X-1417)
        || name.starts_with("Issuer.") || name.starts_with("TestClaims.") || name.starts_with("TestIssuer.")
}

/// A field of a kit object (`Client`, `Response`, `Header`) by name.
pub(crate) fn obj_field(v: &Value, field: &str) -> R<Value> {
    match v.deref() {
        Value::Obj(o) => o.borrow().fields.iter().find(|(k, _)| &**k == field).map(|(_, v)| v.clone()).map_or_else(|| dynamic(format!("no field `{field}`")), Ok),
        other => dynamic(format!("`{field}` of {}", display(&other))),
    }
}

fn header_value(name: &str, value: &str) -> Value {
    Value::Obj(shared(Obj::new(Rc::from("Header"), vec![(Rc::from("name"), Value::str(name)), (Rc::from("value"), Value::str(value))])))
}

/// A `Client` (Platform 4.6; v0.3 R6, R13; X-932, X-940): an object holding fortis-runtime's client settings, its
/// `base` (a running server's, or null), whether its `Network` reaches loopback only, its limits, the PEM texts it
/// trusts and the hosts its `Network` was narrowed to (or null).
fn client_value(s: &fortis_runtime::client::Settings) -> Value {
    let trust: Vec<Value> = s.trust.iter().map(|t| Value::str(t)).collect();
    Value::Obj(shared(Obj::new(Rc::from("Client"), vec![
        (Rc::from("base"), s.base.as_deref().map_or(Value::Null, Value::str)),
        (Rc::from("loopback"), Value::Bool(s.loopback)),
        (Rc::from("timeout"), Value::Int(s.timeout_ns)),
        (Rc::from("maxBody"), Value::Int(s.max_body as i128)),
        (Rc::from("maxRedirects"), Value::Int(s.max_redirects as i128)),
        (Rc::from("trust"), Value::List(shared(trust))),
        (Rc::from("hosts"), hosts_value(s.hosts.as_ref())),
        (Rc::from("maxConnections"), Value::Int(s.max_connections as i128)),
        (Rc::from("idleTimeout"), Value::Int(s.idle_timeout_ns)),
    ])))
}

/// The hosts a `Network` was narrowed to (`allowHosts`; D-1061, X-1359) as a value: their texts, or null for one that
/// was not narrowed. A capability, a running server and a client each keep them.
pub(crate) fn hosts_value(hosts: Option<&fortis_runtime::egress::Hosts>) -> Value {
    hosts.map_or(Value::Null, |h| Value::List(shared(h.texts().iter().map(|t| Value::str(t)).collect())))
}

/// What `hosts_value` kept. Anything else stops the run, so a list is never lost on the way to a connection.
fn kept_hosts(v: &Value) -> R<Option<fortis_runtime::egress::Hosts>> {
    if matches!(v, Value::Null) {
        return Ok(None);
    }
    let texts = items(v)?.borrow().iter().map(|t| text(t).map(|t| t.to_string())).collect::<R<Vec<_>>>()?;
    fortis_runtime::egress::Hosts::narrow(None, &texts).map(Some).or_else(|_| dynamic("a `Network`'s hosts"))
}

/// The hosts this `Network` value was narrowed to.
pub(crate) fn network_hosts(v: &Value) -> R<Option<fortis_runtime::egress::Hosts>> {
    match v.deref() {
        Value::Cap(c) => kept_hosts(c.state.borrow().get("hosts").unwrap_or(&Value::Null)),
        other => dynamic(format!("expected a Network, got {}", other.type_name())),
    }
}

/// `network.allowHosts(hosts)` and `network.resolve(host)`.
fn network_call(name: &str, network: &Value, arg: &Value) -> R<Value> {
    use fortis_runtime::egress::{self, BadHost, Hosts};
    let hosts = network_hosts(network)?;
    if name == "Network.allowHosts" {
        let texts = items(arg)?.borrow().iter().map(|t| text(t).map(|t| t.to_string())).collect::<R<Vec<_>>>()?;
        let narrowed = match Hosts::narrow(hosts.as_ref(), &texts) {
            Ok(h) => h,
            Err(BadHost(i)) => return Ok(failure(egress::BAD_HOST, vec![("index", Value::Int(i as i128))])),
        };
        // a test's `Network` stays a test's, limited to loopback (LR 14)
        let made = cap("network");
        if let (Value::Cap(to), Value::Cap(from)) = (&made, network.deref()) {
            let mut state = from.state.borrow().clone();
            state.insert("hosts".into(), hosts_value(Some(&narrowed)));
            *to.state.borrow_mut() = state;
        }
        return Ok(made);
    }
    // the system's resolver on a helper thread, within 10 seconds or the request's deadline (D-1062, X-1420)
    let h = text(arg)?;
    let loopback = match network.deref() {
        Value::Cap(c) => matches!(c.state.borrow().get("loopback"), Some(Value::Bool(true))),
        _ => false,
    };
    let timeout = fortis_runtime::request_limits::remaining().map_or(fortis_runtime::connect::RESOLVE_TIMEOUT, |left| left.min(fortis_runtime::connect::RESOLVE_TIMEOUT));
    Ok(match fortis_runtime::connect::resolve(hosts.as_ref(), loopback, &h, timeout) {
        Ok(address) => Value::str(&address),
        Err((code, host)) => failure(code, vec![("host", Value::str(&host))]),
    })
}

pub(crate) fn client_settings(v: &Value) -> R<fortis_runtime::client::Settings> {
    let int = |f: &str| -> R<i128> {
        match obj_field(v, f)? {
            Value::Int(n) => Ok(n),
            _ => dynamic(format!("a client's `{f}`")),
        }
    };
    let trust = match obj_field(v, "trust")?.deref() {
        Value::List(l) => l.borrow().iter().map(|t| text(t).map(|t| t.to_string())).collect::<R<Vec<_>>>()?,
        _ => return dynamic("a client's `trust`"),
    };
    Ok(fortis_runtime::client::Settings {
        base: match obj_field(v, "base")? {
            Value::Null => None,
            b => Some(text(&b)?.to_string()),
        },
        loopback: matches!(obj_field(v, "loopback")?, Value::Bool(true)),
        timeout_ns: int("timeout")?,
        max_body: int("maxBody")?.clamp(0, u64::MAX as i128) as u64,
        max_redirects: int("maxRedirects")?.clamp(0, u32::MAX as i128) as u32,
        trust,
        hosts: kept_hosts(&obj_field(v, "hosts")?)?,
        max_connections: int("maxConnections")?.clamp(1, u32::MAX as i128) as u32,
        idle_timeout_ns: int("idleTimeout")?,
    })
}

/// `Client.create(network)` and its `with...` and `trusting` copies (R6, X-940).
fn client_make(name: &str, a: &[Value]) -> R<Value> {
    use fortis_runtime::client::{self, Settings};
    let arg = |i: usize| -> Value { a.get(i).cloned().unwrap_or(Value::Void) };
    if name == "kit:fortis.http.client:Client" || name == "Client.create" {
        let loopback = match arg(0).deref() {
            Value::Cap(c) => matches!(c.state.borrow().get("loopback"), Some(Value::Bool(true))),
            _ => false,
        };
        return Ok(client_value(&Settings { loopback, hosts: network_hosts(&arg(0))?, ..Settings::default() }));
    }
    let mut s = client_settings(&arg(0))?;
    match name {
        "Client.withTimeout" => match arg(1) {
            Value::Dur(ns) => s.timeout_ns = ns as i128,
            _ => return dynamic("withTimeout of a non-duration"),
        },
        "Client.withMaxBody" => match arg(1) {
            Value::Int(n) => s.max_body = n.clamp(0, u64::MAX as i128) as u64,
            _ => return dynamic("withMaxBody of a non-integer"),
        },
        "Client.withMaxRedirects" => match arg(1) {
            Value::Int(n) => s.max_redirects = n.clamp(0, u32::MAX as i128) as u32,
            _ => return dynamic("withMaxRedirects of a non-integer"),
        },
        // the connections a client keeps (Platform 4.6.1; X-1420)
        "Client.withIdleTimeout" => match arg(1) {
            Value::Dur(ns) => s.idle_timeout_ns = ns as i128,
            _ => return dynamic("withIdleTimeout of a non-duration"),
        },
        "Client.withMaxConnections" => match arg(1) {
            Value::Int(n) => s.max_connections = n.clamp(1, u32::MAX as i128) as u32,
            _ => return dynamic("withMaxConnections of a non-integer"),
        },
        _ => {
            let pem = text(&arg(1))?.to_string();
            if let Err(e) = client::check_trust(&pem) {
                return Ok(failure(e.code, e.payload.iter().map(|(k, v)| (*k, Value::str(v))).collect()));
            }
            s.trust.push(pem);
        }
    }
    Ok(client_value(&s))
}

/// A client's request (v0.3 R6, R13; X-932, X-940): `send(method, target, headers, body)`, or a verb with no body or
/// a JSON one; a `Response`, or the client's failure.
fn client_request(name: &str, a: &[Value]) -> R<Value> {
    use fortis_runtime::client;
    let arg = |i: usize| -> Value { a.get(i).cloned().unwrap_or(Value::Void) };
    let settings = client_settings(&arg(0))?;
    let verb = name.trim_start_matches("Client.");
    if verb == "postForm" {
        // POST with a multipart form body, the same bytes on every backend (Platform 4.6; X-1408)
        let bytes = |v: &Value| -> R<Vec<u8>> { match v.deref() { Value::Bytes(b) => Ok(b.to_vec()), other => dynamic(format!("expected bytes, got {}", other.type_name())) } };
        let parts = match arg(2).deref() {
            Value::List(l) => l.borrow().iter().map(|p| Ok(fortis_runtime::multipart::Outgoing {
                name: text(&obj_field(p, "name")?)?.to_string(),
                file_name: match obj_field(p, "fileName")?.deref() { Value::Null => None, f => Some(text(&f)?.to_string()) },
                media_type: text(&obj_field(p, "mediaType")?)?.to_string(),
                data: bytes(&obj_field(p, "bytes")?)?,
            })).collect::<R<Vec<_>>>()?,
            _ => vec![],
        };
        return Ok(response(client::post_form(&settings, &text(&arg(1))?, &parts)));
    }
    let (method, path, headers, body): (String, Rc<str>, Vec<(String, String)>, String) = match verb {
        "send" => {
            let hs = match arg(3).deref() {
                Value::List(l) => l.borrow().iter().map(|h| Ok((text(&obj_field(h, "name")?)?.to_string(), text(&obj_field(h, "value")?)?.to_string()))).collect::<R<Vec<_>>>()?,
                _ => vec![],
            };
            (text(&arg(1))?.to_string(), text(&arg(2))?, hs, text(&arg(4))?.to_string())
        }
        "get" | "delete" => (verb.to_uppercase(), text(&arg(1))?, vec![], String::new()),
        _ => (verb.to_uppercase(), text(&arg(1))?, vec![("Content-Type".to_string(), "application/json".to_string())], text(&arg(2))?.to_string()),
    };
    Ok(response(client::request(&settings, &method, &path, &headers, &body)))
}

/// A client's `Response`, or its failure.
pub(crate) fn response(got: Result<fortis_runtime::client::Response, fortis_runtime::client::Refused>) -> Value {
    match got {
        Ok(r) => {
            let hs: Vec<Value> = r.headers.iter().map(|(k, v)| header_value(k, v)).collect();
            Value::Obj(shared(Obj::new(Rc::from("Response"), vec![
                (Rc::from("status"), Value::Int(r.status as i128)),
                (Rc::from("headers"), Value::List(shared(hs))),
                (Rc::from("body"), Value::str(&r.body)),
            ])))
        }
        Err(e) => failure(e.code, e.payload.iter().map(|(k, v)| (*k, Value::str(v))).collect()),
    }
}

pub fn failure(code: &str, payload: Vec<(&str, Value)>) -> Value {
    Value::Failure(shared(FailureVal { identity: Rc::from(""),
        code: Rc::from(code),
        payload: payload.into_iter().map(|(k, v)| (Rc::from(k), v)).collect(),
        origin: Rc::from(""),
        module: Rc::from(""),
        line: 0,
        message: Rc::from(""),
        cause: None,
        annotations: vec![],
    }))
}

fn int(v: &Value) -> R<i128> {
    v.as_int().ok_or(Exit::Halt(Halt::Dynamic(format!("expected an integer, got {}", v.type_name()))))
}
pub(crate) fn text(v: &Value) -> R<Rc<str>> {
    match v.deref() {
        Value::Str(s) | Value::Scalar(s) => Ok(s),
        other => dynamic(format!("expected a string, got {}", other.type_name())),
    }
}
/// `fortis.security`'s `Tokens` (v0.3 R19; X-926 to X-929): fortis-runtime's auth core, ring's signatures. An absent
/// optional is null; a failure carries its code alone, never the token, the key or a claim.
fn tokens(name: &str, a: &[Value]) -> R<Value> {
    use fortis_runtime::auth;
    let arg = |i: usize| -> Value { a.get(i).map(Value::deref).unwrap_or(Value::Void) };
    let secret = |i: usize| -> R<Rc<str>> {
        match arg(i) {
            Value::Secret(v) => text(&v),
            other => dynamic(format!("expected a secret, got {}", other.type_name())),
        }
    };
    let optional = |i: usize| -> R<Option<Rc<str>>> {
        match arg(i) {
            Value::Null => Ok(None),
            v => text(&v).map(Some),
        }
    };
    let opt = |v: Option<Value>| v.unwrap_or(Value::Null);
    Ok(match name {
        "Tokens.checkKey" => match auth::check_key(&text(&arg(0))?, &secret(1)?) {
            None => Value::Void,
            Some(code) => failure(code, vec![]),
        },
        "Tokens.verify" => {
            let now = match arg(5) {
                Value::Time(ns) => (ns as i128).div_euclid(1_000_000_000),
                other => return dynamic(format!("expected a Timestamp, got {}", other.type_name())),
            };
            let (issuer, audience) = (optional(3)?, optional(4)?);
            match auth::verify_with(crate::auth_ring::verify_signature, &text(&arg(0))?, &text(&arg(1))?, &secret(2)?, issuer.as_deref(), audience.as_deref(), now) {
                Ok(payload) => Value::str(&payload),
                Err(code) => failure(code, vec![]),
            }
        }
        "Tokens.claimText" | "Tokens.claimInteger" | "Tokens.claimFlag" => {
            let kind = match name {
                "Tokens.claimText" => "text",
                "Tokens.claimInteger" => "integer",
                _ => "flag",
            };
            opt(auth::claim(&text(&arg(0))?, &text(&arg(1))?, kind).map(|c| match c {
                auth::Claim::Text(t) => Value::str(&t),
                auth::Claim::Integer(n) => Value::Int(n as i128),
                auth::Claim::Flag(b) => Value::Bool(b),
            }))
        }
        "Tokens.bearer" => opt(auth::bearer(Some(&text(&arg(0))?)).map(Value::str)),
        // an array claim's strings and a token's scopes (X-1417)
        "Tokens.claimTexts" => texts(auth::claim_texts(&text(&arg(0))?, &text(&arg(1))?)),
        "Tokens.claimScopes" => texts(auth::claim_scopes(&text(&arg(0))?)),
        _ => Value::Bool(auth::same_key(&text(&arg(0))?, &secret(1)?)),
    })
}

/// A `List[String]` of texts.
pub(crate) fn texts(items: Vec<String>) -> Value {
    Value::List(shared(items.iter().map(|t| Value::str(t)).collect()))
}

/// The integer types that declare the checked, wrapping and saturating families, each with its width and whether it
/// is signed (6.4; X-1377). Every value is an `i128` whichever its type, so each operation is computed exactly and
/// judged against its own type's bounds; the table generating their declarations is
/// conformance/tools/integer_families.py.
const INTEGER_FAMILIES: &[(&str, u32, bool)] = &[
    ("Int", 64, true),
    ("Int8", 8, true),
    ("Int16", 16, true),
    ("Int32", 32, true),
    ("Int64", 64, true),
    ("UInt8", 8, false),
    ("UInt16", 16, false),
    ("UInt32", 32, false),
    ("UInt64", 64, false),
    ("UInt", 64, false),
];

/// `T.op(a, b)` of an integer family, or an integer function of `T` (X-1378), or `None` when `name` names no such
/// operation.
fn integer_family(name: &str, a: &[Value]) -> Option<R<Value>> {
    let (ty, op) = name.split_once('.')?;
    let &(_, width, signed) = INTEGER_FAMILIES.iter().find(|(n, _, _)| *n == ty)?;
    let arity = match op {
        "add" | "sub" | "mul" | "div" | "rem" | "shiftLeft" | "shiftRight" | "wrappingAdd" | "wrappingSub" | "wrappingMul" | "saturatingAdd" | "saturatingSub" | "saturatingMul" | "min" | "max" | "pow" => 2,
        "abs" if signed => 1,
        "clamp" => 3,
        _ => return None,
    };
    let (lo, hi) = if signed { (-(1i128 << (width - 1)), (1i128 << (width - 1)) - 1) } else { (0, (1i128 << width) - 1) };
    let mut n = Vec::with_capacity(arity);
    for i in 0..arity {
        match a.get(i).map(int) {
            Some(Ok(v)) => n.push(v),
            Some(Err(e)) => return Some(Err(e)),
            None => return Some(dynamic("missing argument")),
        }
    }
    let overflow = |what: &str| failure("numeric.overflow", vec![("operation", Value::str(what))]);
    match op {
        "abs" => return Some(Ok(if n[0].abs() > hi { overflow("abs") } else { Value::Int(n[0].abs()) })),
        "min" => return Some(Ok(Value::Int(n[0].min(n[1])))),
        "max" => return Some(Ok(Value::Int(n[0].max(n[1])))),
        // the checker proves low <= high; otherwise the nearer bound, as the interpreter and native code give
        "clamp" => return Some(Ok(Value::Int(n[0].max(n[1]).min(n[2])))),
        "pow" => {
            let (base, exponent) = (n[0], n[1]);
            // the refined exponent rules out a negative one; |base|^exponent >= 2^width past the bounds, so at most
            // width - 1 exact multiplications remain, each judged against the bounds
            if exponent < 0 || (base.abs() >= 2 && exponent >= width as i128) {
                return Some(Ok(overflow("pow")));
            }
            if base.abs() <= 1 {
                let one_or = if base == -1 && exponent % 2 == 1 { -1 } else { 1 };
                return Some(Ok(Value::Int(if base == 0 { if exponent == 0 { 1 } else { 0 } } else { one_or })));
            }
            let mut r: i128 = 1;
            for _ in 0..exponent {
                match r.checked_mul(base) {
                    Some(v) if (lo..=hi).contains(&v) => r = v,
                    _ => return Some(Ok(overflow("pow"))),
                }
            }
            return Some(Ok(Value::Int(r)));
        }
        _ => {}
    }
    let (x, y) = (n[0], n[1]);
    // an exact result: no operand exceeds 2^64 in magnitude, so a sum or difference fits an i128, and a product that
    // does not fit one is past every type's bounds
    let checked = |r: Option<i128>, what: &str| match r {
        Some(r) if (lo..=hi).contains(&r) => Value::Int(r),
        _ => failure("numeric.overflow", vec![("operation", Value::str(what))]),
    };
    let wrap = |r: i128| {
        let m = r.rem_euclid(1i128 << width);
        if m > hi { m - (1i128 << width) } else { m }
    };
    let sat = |r: Option<i128>, positive: bool| r.map_or(if positive { hi } else { lo }, |r| r.clamp(lo, hi));
    Some(Ok(match op {
        "add" => checked(Some(x + y), "add"),
        "sub" => checked(Some(x - y), "sub"),
        "mul" => checked(x.checked_mul(y), "mul"),
        "div" | "rem" if y == 0 => failure("numeric.divide_by_zero", vec![]),
        "div" => {
            let q = x.abs() / y.abs();
            checked(Some(if (x >= 0) == (y >= 0) { q } else { -q }), "div")
        }
        "rem" => {
            let r = x.abs() % y.abs();
            Value::Int(if x >= 0 { r } else { -r })
        }
        "shiftLeft" | "shiftRight" if !(0..width as i128).contains(&y) => failure("numeric.shift_range", vec![("bits", Value::Int(y))]),
        // |x| < 2^64 and y < 64, so the shifted value fits an i128 exactly
        "shiftLeft" => checked(Some(x << y), "shiftLeft"),
        "shiftRight" => Value::Int(x >> y),
        "wrappingAdd" => Value::Int(wrap(x + y)),
        "wrappingSub" => Value::Int(wrap(x - y)),
        // the product modulo 2^128 is the product modulo 2^width too
        "wrappingMul" => Value::Int(wrap(x.wrapping_mul(y))),
        "saturatingAdd" => Value::Int(sat(Some(x + y), true)),
        "saturatingSub" => Value::Int(sat(Some(x - y), true)),
        _ => Value::Int(sat(x.checked_mul(y), (x < 0) == (y < 0))),
    }))
}
fn dec(v: &Value) -> R<Decimal> {
    match v.deref() {
        Value::Dec(d) => Ok(d),
        other => dynamic(format!("expected a Decimal, got {}", other.type_name())),
    }
}
fn dec_result(r: Result<Decimal, fortis_runtime::DecError>, op: &str) -> Value {
    match r {
        Ok(d) => Value::Dec(d),
        Err(e) => {
            let payload = if e == fortis_runtime::DecError::Overflow { vec![("operation", Value::str(op))] } else { vec![] };
            failure(e.code(), payload)
        }
    }
}
fn variant_name(v: &Value) -> R<String> {
    match v.deref() {
        Value::Enum(e) => Ok(e.variant.to_string()),
        other => dynamic(format!("expected an enum variant, got {}", other.type_name())),
    }
}
fn items(v: &Value) -> R<Shared<Vec<Value>>> {
    match v.deref() {
        Value::List(x) | Value::Array(x) | Value::FixedList(x, _) => Ok(x),
        other => dynamic(format!("expected a list, got {}", other.type_name())),
    }
}
/// `fortis.regex`'s intrinsics (16.2; X-1405): fortis-runtime's engine, which native code runs too. A slot is a scalar
/// offset, -1 for a group that took no part; the checker proved every pattern, so a refusal here is a defect.
fn regex(name: &str, a: &[Value]) -> R<Value> {
    use fortis_runtime::regex as engine;
    let arg = |i: usize| -> Value { a.get(i).map(Value::deref).unwrap_or(Value::Void) };
    let ints = |v: Value| -> R<Vec<i64>> { items(&v)?.borrow().iter().map(|x| int(x).map(|n| n as i64)).collect() };
    let slots = |m: Vec<i64>| Value::list(m.into_iter().map(|x| Value::Int(x as i128)).collect());
    let chars = |i: usize| -> R<Vec<char>> { Ok(text(&arg(i))?.chars().collect()) };
    let program = || -> R<std::sync::Arc<engine::Program>> {
        let holes: Vec<String> = items(&arg(1))?.borrow().iter().map(|h| text(h).map(|t| t.to_string())).collect::<R<_>>()?;
        engine::try_program(&text(&arg(0))?, &holes).or_else(|e| dynamic(format!("defect: {e}")))
    };
    let group = || -> R<Option<String>> { Ok(engine::group(&text(&arg(0))?, &ints(arg(1))?, int(&arg(2))? as i64)) };
    Ok(match name {
        "Regex.search" => match engine::search(&*program()?, &chars(2)?, 0, matches!(arg(3), Value::Bool(true))) {
            Some(m) => slots(m),
            None => Value::Null,
        },
        "Regex.searchAll" => Value::list(engine::find_all(&*program()?, &chars(2)?).into_iter().map(slots).collect()),
        "Regex.splitText" => Value::list(engine::split(&*program()?, &chars(2)?).iter().map(|p| Value::str(p)).collect()),
        "Regex.replaceText" => Value::str(&engine::replace(&*program()?, &chars(2)?, &text(&arg(3))?)),
        "Regex.fortisGroup" => match group()? {
            Some(g) => Value::str(&g),
            None => return dynamic("defect: a group the checker proved present took no part"),
        },
        "Regex.fortisOptionalGroup" => group()?.map_or(Value::Null, |g| Value::str(&g)),
        "Regex.fortisDigits" => match engine::digits(&text(&arg(0))?, &ints(arg(1))?, int(&arg(2))? as i64) {
            Some(n) => Value::Int(n as i128),
            None => return dynamic("defect: a digit group the checker proved present took no part"),
        },
        "Regex.fortisOptionalDigits" => engine::digits(&text(&arg(0))?, &ints(arg(1))?, int(&arg(2))? as i64).map_or(Value::Null, |n| Value::Int(n as i128)),
        "Regex.fortisOffset" => match ints(arg(0))?.get(int(&arg(1))? as usize) {
            Some(&n) if n >= 0 => Value::Int(n as i128),
            _ => return dynamic("defect: a slot outside the match"),
        },
        other => return dynamic(format!("no intrinsic {other}")),
    })
}

fn dur(ns: i128) -> Value {
    if ns < INT_MIN || ns > INT_MAX {
        failure("numeric.overflow", vec![("operation", Value::str("duration"))])
    } else {
        Value::Dur(ns as i64)
    }
}

thread_local! {
    /// The run's development root and whether the run made it (D-1298).
    static DEV_ROOT: RefCell<Option<(Option<String>, bool)>> = const { RefCell::new(None) };
}

/// `FORTIS_DEV_ROOT`, or a fresh directory that only its owner can enter, as the interpreter's is; none if that
/// cannot be made, and then every path is outside the file system (D-1297).
fn dev_root() -> Option<String> {
    DEV_ROOT.with(|r| {
        r.borrow_mut()
            .get_or_insert_with(|| {
                let (root, ours) = fortis_runtime::test_capabilities::development_root();
                (root.map(|p| p.to_string_lossy().into_owned()), ours)
            })
            .0
            .clone()
    })
}

/// At the end of a run: remove the development root if this run made it (never a `FORTIS_DEV_ROOT`), as native
/// code does, and forget it, so the next run on this thread makes its own (D-1298).
pub(crate) fn release_dev_root() {
    if let Some((Some(root), true)) = DEV_ROOT.with(|r| r.borrow_mut().take()) {
        let _ = std::fs::remove_dir_all(root);
    }
}

pub(crate) fn cap(kind: &str) -> Value {
    Value::Cap(Rc::new(CapVal { kind: Rc::from(kind), state: RefCell::new(HashMap::new()) }))
}

/// The path below the capability's root, for the data kit, which opens it through SQLite (Platform 5).
#[cfg_attr(not(feature = "data"), allow(dead_code))]
pub(crate) fn fs_resolve(c: &CapVal, path: &str) -> Result<String, Value> {
    let root = match c.state.borrow().get("root") {
        Some(Value::Str(r)) => r.to_string(),
        _ => return Err(failure("fs.outside_root", vec![("path", Value::str(path))])),
    };
    fortis_runtime::test_capabilities::confined(std::path::Path::new(&root), path)
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| failure("fs.outside_root", vec![("path", Value::str(path))]))
}

fn splitmix(state: u64) -> (u64, u64) {
    let state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (state, z ^ (z >> 31))
}

/// The enum type was checked before execution; omitted arguments keep the legacy seqcst default.
fn atomic_order(value: &Value) -> std::sync::atomic::Ordering {
    use std::sync::atomic::Ordering;
    match value {
        Value::Enum(e) if &*e.variant == "Acquire" => Ordering::Acquire,
        Value::Enum(e) if &*e.variant == "Release" => Ordering::Release,
        _ => Ordering::SeqCst,
    }
}

fn atomic_number(value: &Value) -> R<i64> {
    match value { Value::Bool(b) => Ok(i64::from(*b)), _ => int(value).map(|n| n as i64) }
}

pub fn call(vm: &mut Vm, name: &str, a: Vec<Value>) -> R<Value> {
    if name.starts_with("FixedList.") || name.starts_with("FixedMap.") { return crate::fixed::call(vm, name, a); }
    if matches!(name, "LocalPath.parse" | "SafeUrl.parse" | "Page.html" | "Page.redirect" | "Shown.text" | "Shown.error" | "Shown.input" | "Upload.size" | "Upload.detectedType" | "FormPart.text" | "FormPart.file" | "Download.of") { return crate::web::call(name, &a); }
    if matches!(name, "Sqlite.open" | "kit:fortis.data.sqlite:Sqlite" | "Postgres.open" | "Database.migrate" | "Database.connect" | "Database.reachable" | "Db.transaction" | "Tx.commit" | "Tx.rollback" | "Tx.abandon" | "fortis.data.execute" | "fortis.data.query") {
        #[cfg(feature = "data")]
        return crate::data::call(vm, name, &a);
        #[cfg(not(feature = "data"))]
        return dynamic("data kit unavailable: this VM was built without the data feature");
    }
    if crate::mail::handles(name) { return crate::mail::call(vm, name, &a); }
    if let Some(value) = crate::test_capabilities::call(name, &a) { return value; }
    // `fortis.security.issuers` and `fortis.security.testing`, and the tokens an issuer's set checks (X-1417)
    if let Some(value) = crate::issuers::call(vm, name, &a) { return value; }
    // `fortis.security.openid`: sign-in through an OpenID Connect issuer (X-1418)
    if let Some(value) = crate::openid::call(vm, name, &a) { return value; }
    if name.starts_with("Regex.") { return regex(name, &a); }
    let arg = |i: usize| -> Value { a.get(i).cloned().unwrap_or(Value::Void) };
    if let Some(target) = name.strip_prefix("enum_parse:") {
        let value = text(&arg(0))?;
        let Some(def) = vm.types.get(target) else { return dynamic("enum parse target missing") };
        let fortis_mir::model::TypeKind::Enum { variants } = &def.kind else { return dynamic("enum parse target is not an enum") };
        for variant in variants {
            if value.eq_ignore_ascii_case(&variant.name) {
                return Ok(Value::Enum(Rc::new(EnumVal { ty: Rc::from(target), variant: Rc::from(variant.name.as_str()), fields: vec![] })));
            }
        }
        let names = variants.iter().map(|v| v.name.as_str()).collect::<Vec<_>>().join(", ");
        let failed = failure("conversion.parse", vec![("text", Value::Str(value)), ("variants", Value::str(&names))]);
        if let Value::Failure(f) = &failed {
            f.borrow_mut().origin = Rc::from(vm.stack.last().map(String::as_str).unwrap_or("main"));
        }
        return Ok(failed);
    }
    // `x as T` (6.13, X-475): a row of the built-in conversion table, named `as:<kind>:<source>:<target>`
    if let Some(row) = name.strip_prefix("as:") {
        let value = crate::convert::convert(row, arg(0))?;
        if let Value::Failure(f) = &value {
            f.borrow_mut().origin = Rc::from(vm.stack.last().map(String::as_str).unwrap_or("main"));
        }
        return Ok(value);
    }
    // ---- Int and the sized integer types (6.4; X-1377)
    if let Some(value) = integer_family(name, &a) {
        return value;
    }
    Ok(match name {
        // ---- Int (6.4)
        "Int.validate" => arg(0),
        // ---- floats (6.5)
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "sinh" | "cosh" | "tanh" | "exp" | "ln" | "log2" | "log10" | "pow" | "hypot" | "cbrt" => {
            let Value::Float(x) = arg(0) else { return dynamic("math argument is not Float"); };
            let y = if matches!(name, "atan2" | "pow" | "hypot") {
                let Value::Float(y) = arg(1) else { return dynamic("math argument is not Float"); };
                y
            } else { 0.0 };
            Value::Float(fortis_runtime::float::math(name, x, y))
        },
        "Float.sqrt" => match arg(0) {
            Value::Float(x) => Value::Float(fortis_runtime::float::sqrt(x)),
            v => return dynamic(format!("Float.sqrt of {}", v.type_name())),
        },
        "Float.isNaN" => Value::Bool(matches!(arg(0), Value::Float(x) if x.is_nan())),
        "Float.totalOrder" => match arg(0) {
            Value::Float(x) => Value::Int(fortis_runtime::float::total_order(x) as i128),
            _ => return dynamic("Float.totalOrder"),
        },
        "Float.bitsEqual" => match (arg(0), arg(1)) {
            (Value::Float(x), Value::Float(y)) => Value::Bool(x.to_bits() == y.to_bits()),
            _ => return dynamic("Float.bitsEqual"),
        },
        "Float32.sqrt" => match arg(0) {
            Value::F32(x) => Value::F32(fortis_runtime::float::canon32(fortis_runtime::float::sqrt(x as f64) as f32)),
            _ => return dynamic("Float32.sqrt"),
        },
        "Float32.isNaN" => Value::Bool(matches!(arg(0), Value::F32(x) if x.is_nan())),
        // ---- Decimal (6.4)
        "Decimal.add" => dec_result(dec(&arg(0))?.add(&dec(&arg(1))?), "decimal"),
        "Decimal.sub" => dec_result(dec(&arg(0))?.sub(&dec(&arg(1))?), "decimal"),
        "Decimal.mul" => dec_result(dec(&arg(0))?.mul(&dec(&arg(1))?), "decimal"),
        "Decimal.div" => dec_result(dec(&arg(0))?.div(&dec(&arg(1))?), "decimal"),
        "Decimal.rem" => dec_result(dec(&arg(0))?.rem(&dec(&arg(1))?), "decimal"),
        "Decimal.round" => {
            let mode = Rounding::from_name(&variant_name(&arg(2))?).ok_or(Exit::Halt(Halt::Dynamic("rounding mode".into())))?;
            dec_result(dec(&arg(0))?.round(int(&arg(1))?, mode), "round")
        }
        "Decimal.fromFloat" => {
            let mode = Rounding::from_name(&variant_name(&arg(2))?).ok_or(Exit::Halt(Halt::Dynamic("rounding mode".into())))?;
            let x = match arg(0) {
                Value::Float(x) => x,
                _ => return dynamic("Decimal.fromFloat of a non-float"),
            };
            dec_result(Decimal::from_float(x, int(&arg(1))?, mode), "fromFloat")
        }
        "Decimal.scale" => Value::Int(dec(&arg(0))?.scale as i128),
        // ---- text (6.6)
        "String.from" => Value::Str(Rc::from(display(&arg(0)))),
        "String.scalarCount" | "StringView.scalarCount" => Value::Int(text(&arg(0))?.chars().count() as i128),
        "String.byteCount" | "StringView.byteCount" => Value::Int(text(&arg(0))?.len() as i128),
        "String.slice" | "StringView.slice" => {
            let s = text(&arg(0))?;
            let (x, y) = (int(&arg(1))?, int(&arg(2))?);
            let cs: Vec<char> = s.chars().collect();
            if 0 <= x && x <= y && y as usize <= cs.len() {
                Value::Str(Rc::from(cs[x as usize..y as usize].iter().collect::<String>()))
            } else {
                failure("text.slice_bounds", vec![("start", Value::Int(x)), ("end", Value::Int(y))])
            }
        }
        "String.scalarAt" | "StringView.scalarAt" => {
            let s = text(&arg(0))?;
            let i = int(&arg(1))?;
            match (i >= 0).then(|| s.chars().nth(i as usize)).flatten() {
                Some(c) => Value::Scalar(Rc::from(c.to_string())),
                None => failure("text.index", vec![("index", Value::Int(i))]),
            }
        }
        "Bytes.byteCount" | "BytesView.byteCount" | "BytesView.count" | "Bytes.count" => match arg(0) {
            Value::Bytes(b) => Value::Int(b.len() as i128),
            _ => return dynamic("byteCount of non-bytes"),
        },
        "Bytes.get" | "BytesView.get" => match arg(0) {
            Value::Bytes(b) => {
                let i = int(&arg(1))?;
                if i >= 0 && (i as usize) < b.len() {
                    Value::Int(b[i as usize] as i128)
                } else {
                    Value::Null
                }
            }
            _ => return dynamic("get of non-bytes"),
        },
        "Scalar.of" => {
            let s = text(&arg(0))?;
            if s.chars().count() != 1 {
                return dynamic("Scalar.of of a view that is not one scalar");
            }
            Value::Scalar(s)
        }
        "Scalar.digitValue" => {
            let s = text(&arg(0))?;
            match s.chars().collect::<Vec<_>>().as_slice() {
                [c] if c.is_ascii_digit() => Value::Int(c.to_digit(10).unwrap() as i128),
                _ => Value::Null,
            }
        }
        "Scalar.hexValue" => {
            let s = text(&arg(0))?;
            match s.chars().collect::<Vec<_>>().as_slice() {
                [c] if c.is_ascii_hexdigit() => Value::Int(c.to_digit(16).unwrap() as i128),
                _ => Value::Null,
            }
        }
        "Builder.create" => Value::Builder(shared(String::new())),
        "Builder.append" | "Builder.appendLine" | "Builder.appendScalar" => match arg(0) {
            Value::Builder(b) => {
                let s = display(&arg(1));
                b.borrow_mut().push_str(&s);
                if name == "Builder.appendLine" {
                    b.borrow_mut().push('\n');
                }
                Value::Void
            }
            _ => return dynamic("append to a non-builder"),
        },
        "Builder.finish" => match arg(0) {
            Value::Builder(b) => Value::Str(Rc::from(b.borrow().as_str())),
            _ => return dynamic("finish of a non-builder"),
        },
        "Text.words" => Value::list(text(&arg(0))?.split_whitespace().map(Value::str).collect()),
        // the everyday text operations (6.6, X-479), implemented once in fortis-runtime for the VM and native code
        "String.trim" | "StringView.trim" => Value::str(fortis_runtime::text::trim(&text(&arg(0))?)),
        "String.trimStart" | "StringView.trimStart" => Value::str(fortis_runtime::text::trim_start(&text(&arg(0))?)),
        "String.trimEnd" | "StringView.trimEnd" => Value::str(fortis_runtime::text::trim_end(&text(&arg(0))?)),
        "String.find" | "StringView.find" => match fortis_runtime::text::find(&text(&arg(0))?, &text(&arg(1))?) {
            Some(offset) => Value::Int(offset as i128),
            None => Value::Null,
        },
        "String.startsWith" | "StringView.startsWith" => Value::Bool(text(&arg(0))?.starts_with(&*text(&arg(1))?)),
        "String.endsWith" | "StringView.endsWith" => Value::Bool(text(&arg(0))?.ends_with(&*text(&arg(1))?)),
        "String.split" | "StringView.split" => Value::list(fortis_runtime::text::split(&text(&arg(0))?, &text(&arg(1))?).iter().map(|p| Value::str(p)).collect()),
        "String.splitOnce" | "StringView.splitOnce" => fortis_runtime::text::split_once(&text(&arg(0))?, &text(&arg(1))?)
            .map(|(a, b)| Value::Tuple(Rc::new(vec![Value::str(&a), Value::str(&b)].into()))).unwrap_or(Value::Null),
        "String.lines" | "StringView.lines" => Value::list(fortis_runtime::text::lines(&text(&arg(0))?).iter().map(|p| Value::str(p)).collect()),
        "String.replace" | "StringView.replace" => Value::str(&fortis_runtime::text::replace(&text(&arg(0))?, &text(&arg(1))?, &text(&arg(2))?)),
        "String.asciiUpper" | "StringView.asciiUpper" => Value::str(&fortis_runtime::text::ascii_upper(&text(&arg(0))?)),
        "String.asciiLower" | "StringView.asciiLower" => Value::str(&fortis_runtime::text::ascii_lower(&text(&arg(0))?)),
        "graphemes" => Value::Int(graphemes(&text(&arg(0))?)),
        // Unicode 15.1 case mapping and normalisation (6.6; v0.8 R2 to R4): the runtime's tables, as native code's
        "Text.upper" => Value::str(&fortis_runtime::case::upper(&text(&arg(0))?)),
        "Text.lower" => Value::str(&fortis_runtime::case::lower(&text(&arg(0))?)),
        "Text.nfc" => Value::str(&fortis_runtime::normalise::nfc(&text(&arg(0))?)),
        "Text.nfd" => Value::str(&fortis_runtime::normalise::nfd(&text(&arg(0))?)),
        // `Text.trim`, a coercion (8.5, X-1413): the view without leading and trailing White_Space, as the method
        "Text.trim" => Value::str(fortis_runtime::text::trim(&text(&arg(0))?)),
        // ---- time
        // the unit constructors are total and saturate: a count whose nanoseconds leave the signed 64-bit range gives
        // the largest `Duration` (the smallest below it), as natively (`rt::Duration::saturating`) and in the
        // interpreter (15; the owner's decision of 10 December 2026, review Q8; D-1684)
        "Duration.days" | "Duration.hours" | "Duration.minutes" | "Duration.seconds" | "Duration.milliseconds" => {
            let unit: i128 = match name {
                "Duration.days" => 86_400_000_000_000,
                "Duration.hours" => 3_600_000_000_000,
                "Duration.minutes" => 60_000_000_000,
                "Duration.seconds" => 1_000_000_000,
                _ => 1_000_000,
            };
            let ns = int(&arg(0))?.saturating_mul(unit);
            Value::Dur(ns.clamp(INT_MIN, INT_MAX) as i64)
        }
        "Duration.add" | "Duration.sub" | "Duration.multiply" => match (arg(0), arg(1)) {
            (Value::Dur(x), Value::Dur(y)) if name == "Duration.add" => dur(x as i128 + y as i128),
            (Value::Dur(x), Value::Dur(y)) if name == "Duration.sub" => dur(x as i128 - y as i128),
            (Value::Dur(x), Value::Int(k)) => dur(x as i128 * k),
            _ => return dynamic(format!("{name} operands")),
        },
        "Duration.nanoseconds" => match arg(0) {
            Value::Dur(ns) => Value::Int(ns as i128),
            _ => return dynamic("nanoseconds"),
        },
        "Timestamp.epoch" => Value::Time(0),
        "Timestamp.add" => match (arg(0), arg(1)) {
            (Value::Time(t), Value::Dur(d)) => {
                let r = t as i128 + d as i128;
                if !(INT_MIN..=INT_MAX).contains(&r) {
                    failure("numeric.overflow", vec![("operation", Value::str("Timestamp.add"))])
                } else {
                    Value::Time(r as i64)
                }
            }
            _ => return dynamic("Timestamp.add"),
        },
        "Timestamp.after" | "Timestamp.before" => match (arg(0), arg(1)) {
            (Value::Time(x), Value::Time(y)) => Value::Bool(if name.ends_with("after") { x > y } else { x < y }),
            _ => return dynamic(name.to_string()),
        },
        // ---- money
        "Money.multiply" | "Money.divide" => {
            let m = match arg(0) {
                Value::Obj(o) => o,
                _ => return dynamic("Money operand"),
            };
            let (cur, amount) = {
                let o = m.borrow();
                (o.get("currency").cloned().unwrap_or(Value::Null), o.get("amount").cloned().unwrap_or(Value::Null))
            };
            let k = Decimal::from_int(int(&arg(1))?).map_err(|_| Exit::Halt(Halt::Dynamic("Money factor".into())))?;
            let r = if name == "Money.multiply" { dec(&amount)?.mul(&k) } else { dec(&amount)?.div(&k) };
            match r {
                Ok(d) => Value::Obj(shared(Obj::new(Rc::from("Money"), vec![(Rc::from("currency"), cur), (Rc::from("amount"), Value::Dec(d))]))),
                Err(e) => dec_result(Err(e), "decimal"),
            }
        }
        // ---- collections (6.7)
        "List.default" => Value::list(vec![]),
        "List.of" => Value::list(a.clone()),
        "List.count" | "ListView.count" | "Array.count" => Value::Int(items(&arg(0))?.borrow().len() as i128),
        // a view reads the array's own elements (X-578)
        "Array.asView" => arg(0),
        "List.get" | "ListView.get" | "Array.get" => {
            let xs = items(&arg(0))?;
            let i = int(&arg(1))?;
            let b = xs.borrow();
            if i >= 0 && (i as usize) < b.len() {
                b[i as usize].clone().present()
            } else {
                Value::Null
            }
        }
        "List.push" => {
            items(&arg(0))?.borrow_mut().push(arg(1));
            Value::Void
        }
        "List.pop" => items(&arg(0))?.borrow_mut().pop().map(Value::present).unwrap_or(Value::Null),
        "List.at" => {
            let xs = items(&arg(0))?;
            let i = int(&arg(1))?;
            let b = xs.borrow();
            if i >= 0 && (i as usize) < b.len() {
                deep_copy(&b[i as usize]) // a copy, never the element itself (6.11; D-2980), as natively
            } else {
                failure("collection.index", vec![("index", Value::Int(i))])
            }
        }
        "List.set" | "Array.set" => {
            let xs = items(&arg(0))?;
            let i = int(&arg(1))?;
            let len = xs.borrow().len();
            if i < 0 || i as usize >= len {
                if name == "Array.set" {
                    return dynamic(format!("Array.set index {i} outside 0..{len} (proof-required)"));
                }
                // the owned value is not stored, so it is destroyed, as `FixedList.set` and the other backends do (D-1682)
                vm.destroy(arg(2))?;
                failure("collection.index", vec![("index", Value::Int(i))])
            } else {
                let old = std::mem::replace(&mut xs.borrow_mut()[i as usize], arg(2));
                vm.destroy(old)?;
                Value::Void
            }
        }
        "List.clear" => {
            let xs = items(&arg(0))?;
            let old = std::mem::take(&mut *xs.borrow_mut());
            for v in old {
                vm.destroy(v)?;
            }
            Value::Void
        }
        "List.iterate" => Value::Cursor(shared((items(&arg(0))?.borrow().clone(), 0))),
        // `Deque.iterate` (X-576): the library class keeps `front`, the first item last, and `back`, the last item last;
        // the cursor walks them from the front to the back
        "Deque.iterate" => {
            let o = match arg(0).deref() {
                Value::Obj(o) => o,
                _ => return dynamic("Deque receiver"),
            };
            let o = o.borrow();
            let mut all: Vec<Value> = Vec::new();
            if let Some(f) = o.get("front") {
                all.extend(items(f)?.borrow().iter().rev().cloned());
            }
            if let Some(b) = o.get("back") {
                all.extend(items(b)?.borrow().iter().cloned());
            }
            Value::Cursor(shared((all, 0)))
        }
        "ListCursor.next" => match arg(0) {
            Value::Cursor(c) => {
                let mut c = c.borrow_mut();
                if c.1 >= c.0.len() {
                    Value::Null
                } else {
                    c.1 += 1;
                    c.0[c.1 - 1].clone().present()
                }
            }
            _ => return dynamic("next of a non-cursor"),
        },
        "List.consumeEach" => {
            let xs = items(&arg(0))?;
            let all = std::mem::take(&mut *xs.borrow_mut());
            let f = arg(1);
            for x in all {
                vm.call_value(&f, vec![x])?;
            }
            Value::Void
        }
        "Array.filled" => {
            let n = int(&arg(1))?;
            Value::Array(shared((0..n.max(0)).map(|_| deep_copy(&arg(0))).collect()))
        }
        "Map.default" => Value::Map(shared(OrderedMap::default())),
        "Map.get" => match arg(0) {
            Value::Map(m) => {
                let key = arg(1);
                if vm.custom_equality(&key) {
                    // a key whose type writes its own `equals`/`hash`: found by that equality, not a structural key
                    let entries = m.borrow().entries.clone();
                    let mut found = Value::Null;
                    for (k, v) in entries {
                        if vm.equal(&k, &key)? {
                            found = v.present();
                            break;
                        }
                    }
                    found
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    m.borrow().get(&k).map(|(_, v)| v.clone().present()).unwrap_or(Value::Null)
                }
            }
            _ => return dynamic("Map.get"),
        },
        "Map.set" => match arg(0) {
            Value::Map(m) => {
                let (key, val) = (arg(1), arg(2));
                if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    let mut hit = None;
                    for (i, (k, _)) in entries.iter().enumerate() {
                        if vm.equal(k, &key)? {
                            hit = Some(i);
                            break;
                        }
                    }
                    match hit {
                        Some(i) => {
                            let old = std::mem::replace(&mut m.borrow_mut().entries[i].1, val);
                            vm.destroy(old)?;               // replacing keeps the first insertion's position
                            vm.destroy(key)?;               // and its key: the one given is not stored (D-1001)
                        }
                        None => m.borrow_mut().entries.push((key, val)),
                    }
                    Value::Void
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    let present = m.borrow().get(&k).is_some();
                    if present {
                        let old = m.borrow_mut().insert(k, Value::Void, val);
                        if let Some(o) = old {
                            vm.destroy(o)?;
                        }
                        vm.destroy(key)?;                   // the key given is not stored (D-1001)
                    } else {
                        m.borrow_mut().insert(k, key, val);
                    }
                    Value::Void
                }
            }
            _ => return dynamic("Map.set"),
        },
        // a map's `add` (6.7; X-1160): a key already present fails `collection.duplicate_key` (no payload), the value
        // abandoned when linear and Abandonable, else destroyed, and the key dropped; the map is unchanged
        "Map.add" | "OrderedMap.add" => {
            let present = call(vm, if name == "Map.add" { "Map.containsKey" } else { "OrderedMap.containsKey" }, vec![arg(0), arg(1)])?;
            if matches!(present, Value::Bool(true)) {
                let duplicate = failure("collection.duplicate_key", vec![]);
                if let (Value::Failure(d), Value::Failure(f)) = (&duplicate, arg(2).deref()) {
                    d.borrow_mut().cause = Some(f);           // an outcome's failure is handed on as the cause (10.6)
                } else if !vm.abandon_value(&arg(2))? {
                    vm.destroy(arg(2))?;
                }
                vm.destroy(arg(1))?;
                duplicate
            } else {
                call(vm, if name == "Map.add" { "Map.set" } else { "OrderedMap.set" }, vec![arg(0), arg(1), arg(2)])?;
                Value::Void
            }
        }
        // the entries in argument order (an `OrderedMap` in key order), as `default()` followed by `set` of each: a key
        // given twice keeps its first position and its last value (6.7; X-1160)
        "Map.of" | "OrderedMap.of" => {
            let map = call(vm, if name == "Map.of" { "Map.default" } else { "OrderedMap.default" }, vec![])?;
            let set = if name == "Map.of" { "Map.set" } else { "OrderedMap.set" };
            for entry in a.iter() {
                let (k, v) = match entry.deref() {
                    Value::Tuple(t) if t.items.len() == 2 => (t.items[0].clone(), t.items[1].clone()),
                    _ => return dynamic(format!("{name}: an entry that is not a (key, value) tuple")),
                };
                call(vm, set, vec![map.clone(), k, v])?;
            }
            map
        }
        // puts the value under the key and hands back the one it replaced, now the caller's, or null when the key had no
        // entry; replacing keeps the stored key and its position and drops the key given, as `set` does (6.7; X-1160)
        "Map.replace" => match arg(0) {
            Value::Map(m) => {
                let (key, val) = (arg(1), arg(2));
                // the entry's position, and the structural key a new entry is indexed by (none for a key whose type
                // writes its own `equals`/`hash`, which is found by that equality, as `set` finds it)
                let (hit, frozen) = if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    let mut hit = None;
                    for (i, (k, _)) in entries.iter().enumerate() {
                        if vm.equal(k, &key)? {
                            hit = Some(i);
                            break;
                        }
                    }
                    (hit, None)
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    (m.borrow().index.get(&k).copied(), Some(k))
                };
                match (hit, frozen) {
                    (Some(i), _) => {
                        let old = std::mem::replace(&mut m.borrow_mut().entries[i].1, val);
                        vm.destroy(key)?;               // the key given is not stored (D-1001)
                        old.present()
                    }
                    (None, Some(k)) => {
                        m.borrow_mut().insert(k, key, val);
                        Value::Null
                    }
                    (None, None) => {
                        m.borrow_mut().entries.push((key, val));
                        Value::Null
                    }
                }
            }
            _ => return dynamic("Map.replace"),
        },
        "Map.containsKey" => match arg(0) {
            Value::Map(m) => {
                let key = arg(1);
                if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    let mut found = false;
                    for (k, _) in entries.iter() {
                        if vm.equal(k, &key)? {
                            found = true;
                            break;
                        }
                    }
                    Value::Bool(found)
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    Value::Bool(m.borrow().get(&k).is_some())
                }
            }
            _ => return dynamic("Map.containsKey"),
        },
        // `Map.remove` gives the removed value to the caller (null when absent); `Set.remove` says whether the item was
        // there, and `Set.take` gives the removed member (6.7; X-1160)
        "Map.remove" | "Set.remove" | "Set.take" => match arg(0) {
            Value::Map(m) | Value::Set(m) => {
                let key = arg(1);
                let pos = if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    let mut hit = None;
                    for (i, (k, _)) in entries.iter().enumerate() {
                        if vm.equal(k, &key)? {
                            hit = Some(i);
                            break;
                        }
                    }
                    hit
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    m.borrow().index.get(&k).copied()
                };
                let is_set = name == "Set.remove";
                match pos {
                    None => {
                        if is_set {
                            Value::Bool(false)
                        } else {
                            Value::Null
                        }
                    }
                    Some(i) => {
                        let (k, v) = m.borrow_mut().remove_at(i);
                        if name == "Set.take" {
                            k.present()
                        } else {
                            vm.destroy(k)?;
                            if is_set {
                                Value::Bool(true)
                            } else {
                                v.present()
                            }
                        }
                    }
                }
            }
            _ => return dynamic(name.to_string()),
        },
        "Map.count" | "Set.count" => match arg(0) {
            Value::Map(m) | Value::Set(m) => Value::Int(m.borrow().len() as i128),
            _ => return dynamic("count"),
        },
        // ---- ordered and variant maps (LR 6.7, 6.9; stream O, X-1173, X-1174)
        "OrderedMap.default" => Value::Map(shared(OrderedMap { sorted: true, ..OrderedMap::default() })),
        "OrderedMap.count" => match arg(0) {
            Value::Map(m) => Value::Int(m.borrow().len() as i128),
            _ => return dynamic("OrderedMap.count"),
        },
        "OrderedMap.get" | "OrderedMap.containsKey" => match arg(0) {
            Value::Map(m) => {
                let found = ordered_find(vm, &m, &arg(1))?;
                match (name, found) {
                    ("OrderedMap.get", Ok(i)) => m.borrow().entries[i].1.clone().present(),
                    ("OrderedMap.get", Err(_)) => Value::Null,
                    (_, found) => Value::Bool(found.is_ok()),
                }
            }
            _ => return dynamic(name.to_string()),
        },
        // inserts or replaces: replacing drops the old value and the key given, keeping the stored key (D-1001); a new
        // key takes its place in key order, the entries after it moving up one
        "OrderedMap.set" => match arg(0) {
            Value::Map(m) => {
                let (key, val) = (arg(1), arg(2));
                match ordered_find(vm, &m, &key)? {
                    Ok(i) => {
                        let old = std::mem::replace(&mut m.borrow_mut().entries[i].1, val);
                        vm.destroy(old)?;
                        vm.destroy(key)?;
                    }
                    Err(i) => m.borrow_mut().entries.insert(i, (key, val)),
                }
                Value::Void
            }
            _ => return dynamic("OrderedMap.set"),
        },
        // as `Map.replace`, in key order: the replaced value, now the caller's, or null for a new key (6.7; X-1160)
        "OrderedMap.replace" => match arg(0) {
            Value::Map(m) => {
                let (key, val) = (arg(1), arg(2));
                match ordered_find(vm, &m, &key)? {
                    Ok(i) => {
                        let old = std::mem::replace(&mut m.borrow_mut().entries[i].1, val);
                        vm.destroy(key)?;
                        old.present()
                    }
                    Err(i) => {
                        m.borrow_mut().entries.insert(i, (key, val));
                        Value::Null
                    }
                }
            }
            _ => return dynamic("OrderedMap.replace"),
        },
        "OrderedMap.remove" => match arg(0) {
            Value::Map(m) => match ordered_find(vm, &m, &arg(1))? {
                Ok(i) => {
                    let (k, v) = m.borrow_mut().entries.remove(i);
                    vm.destroy(k)?;
                    v.present()
                }
                Err(_) => Value::Null,
            },
            _ => return dynamic("OrderedMap.remove"),
        },
        // `VariantMap.get`: the entry for a variant, by its name; the literal has one for every variant (X-1173, D-1643)
        "VariantMap.get" => match (arg(0), arg(1)) {
            (Value::Record(r), Value::Enum(e)) => match r.borrow().fields.iter().find(|(k, _)| **k == *e.variant) {
                Some((_, v)) => v.clone(),
                None => return dynamic(format!("VariantMap.get: no entry for {}, which the checker proves cannot happen", e.variant)),
            },
            _ => return dynamic("VariantMap.get"),
        },
        "Set.default" => Value::Set(shared(OrderedMap::default())),
        // the items in argument order, as `default()` followed by `add` of each: an item given twice keeps the first
        // (6.7; X-1160)
        "Set.of" => {
            let set = Value::Set(shared(OrderedMap::default()));
            for item in a.iter() {
                call(vm, "Set.add", vec![set.clone(), item.clone()])?;
            }
            set
        }
        "Set.add" => match arg(0) {
            Value::Set(m) => {
                let key = arg(1);
                if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    for (k, _) in entries.iter() {
                        if vm.equal(k, &key)? {
                            vm.destroy(key)?;           // a duplicate is not stored, so it is destroyed (D-1001)
                            return Ok(Value::Bool(false));
                        }
                    }
                    m.borrow_mut().entries.push((key, Value::Void));
                    Value::Bool(true)
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    if m.borrow().get(&k).is_some() {
                        vm.destroy(key)?;               // a duplicate is not stored, so it is destroyed (D-1001)
                        Value::Bool(false)
                    } else {
                        m.borrow_mut().insert(k, key, Value::Void);
                        Value::Bool(true)
                    }
                }
            }
            _ => return dynamic("Set.add"),
        },
        // puts the item in and hands back the equal member it replaced, now the caller's, or null; the new member takes
        // the old one's place in first-insertion order (6.7; X-1160)
        "Set.replace" => match arg(0) {
            Value::Set(m) => {
                let item = arg(1);
                let (hit, frozen) = if vm.custom_equality(&item) {
                    let entries = m.borrow().entries.clone();
                    let mut hit = None;
                    for (i, (k, _)) in entries.iter().enumerate() {
                        if vm.equal(k, &item)? {
                            hit = Some(i);
                            break;
                        }
                    }
                    (hit, None)
                } else {
                    let k = freeze(&item).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    (m.borrow().index.get(&k).copied(), Some(k))
                };
                match (hit, frozen) {
                    (Some(i), _) => std::mem::replace(&mut m.borrow_mut().entries[i].0, item).present(),
                    (None, Some(k)) => {
                        m.borrow_mut().insert(k, item, Value::Void);
                        Value::Null
                    }
                    (None, None) => {
                        m.borrow_mut().entries.push((item, Value::Void));
                        Value::Null
                    }
                }
            }
            _ => return dynamic("Set.replace"),
        },
        "Set.contains" => match arg(0) {
            Value::Set(m) => {
                let key = arg(1);
                if vm.custom_equality(&key) {
                    let entries = m.borrow().entries.clone();
                    let mut found = false;
                    for (k, _) in entries.iter() {
                        if vm.equal(k, &key)? {
                            found = true;
                            break;
                        }
                    }
                    Value::Bool(found)
                } else {
                    let k = freeze(&key).map_err(|e| Exit::Halt(Halt::Dynamic(e)))?;
                    Value::Bool(m.borrow().get(&k).is_some())
                }
            }
            _ => return dynamic("Set.contains"),
        },
        // ---- outcomes (10)
        "Must.create" | "Must.discharge" => Value::Void,
        "Outcome.success" => arg(0).success(),
        "Outcome.failure" => arg(0),
        "Outcome.collect" => {
            let list = items(&arg(0))?;
            let failed = list.borrow().iter().position(|x| x.is_failure());
            match failed {
                // the first failure is the result; the call owns every other element and destroys each in index
                // order, a success's value with its cleanup (7.9, 10.7; D-1682)
                Some(i) => {
                    let xs = std::mem::take(&mut *list.borrow_mut());
                    let mut first = Value::Null;
                    for (j, x) in xs.into_iter().enumerate() {
                        if j == i {
                            first = x;
                        } else if !x.is_failure() {
                            vm.destroy(x.outcome_value())?;
                        }
                    }
                    first
                }
                None => {
                    let xs = list.borrow().clone();
                    Value::list(xs.into_iter().map(Value::outcome_value).collect())
                }
            }
        }
        "Failures.aggregate" => {
            let fs: Vec<Shared<FailureVal>> = items(&arg(0))?.borrow().iter().filter_map(|x| if let Value::Failure(f) = x { Some(f.clone()) } else { None }).collect();
            let origin = vm.stack.last().cloned().unwrap_or_else(|| "main".into());
            let agg = shared(FailureVal { identity: Rc::from(""), code: Rc::from("failure.aggregate"), payload: vec![(Rc::from("count"), Value::Int(fs.len() as i128))], origin: Rc::from(origin), module: Rc::from(""), line: 0, message: Rc::from(""), cause: None, annotations: vec![] });
            let mut prev = agg.clone();
            for f in fs {
                prev.borrow_mut().cause = Some(f.clone());
                prev = f;
            }
            Value::Failure(agg)
        }
        "annotate" => match arg(0) {
            Value::Failure(f) => {
                f.borrow_mut().annotations.push(arg(1));
                Value::Failure(f)
            }
            _ => return dynamic("annotate of a non-failure"),
        },
        // ---- shared ownership and synchronisation (7.8, 12)
        "Shared.create" => Value::SharedRef(Rc::new(SharedBox { value: RefCell::new(arg(0)), strong: Cell::new(1) })),
        "Shared.retain" => match arg(0) {
            Value::SharedRef(b) => {
                b.strong.set(b.strong.get() + 1);
                Value::SharedRef(b)
            }
            _ => return dynamic("retain"),
        },
        "Shared.downgrade" => match arg(0) {
            Value::SharedRef(b) => Value::WeakRef(b),
            _ => return dynamic("downgrade"),
        },
        "Weak.upgrade" => match arg(0) {
            Value::WeakRef(b) => {
                if b.strong.get() == 0 {
                    Value::Null
                } else {
                    b.strong.set(b.strong.get() + 1);
                    Value::SharedRef(b)
                }
            }
            _ => return dynamic("upgrade"),
        },
        "Weak.retain" => match arg(0) {
            Value::WeakRef(b) => Value::WeakRef(b),
            _ => return dynamic("Weak.retain"),
        },
        "Mutex.create" => Value::Mutex(shared(MutexVal { value: arg(0), held: false, poisoned: false, holder: (0, 0) })),
        // ---- structured concurrency (12.3–12.6; the executor in executor.rs)
        "Scope.launch" | "Scope.launchParallel" | "Scope.launchBlocking" => {
            let sc = match arg(0).deref() {
                Value::Scope(s) => s,
                other => return dynamic(format!("{name} on {}", display(&other))),
            };
            let executor = match name {
                "Scope.launch" => "cooperative",
                "Scope.launchParallel" => "parallel",
                _ => "blocking",
            };
            match arg(1).deref() {
                Value::Future(f) => vm.launch_future(&f, Some(&sc), executor)?,
                join @ Value::Join(_) => vm.launch(crate::executor::Work::Join(join), "join", Some(&sc), executor)?,
                c @ (Value::Closure(_) | Value::Func(_)) => vm.launch(crate::executor::Work::Closure(c), "work", Some(&sc), executor)?,
                other => return dynamic(format!("{name} of {}, which is not a future", display(&other))),
            }
        }
        "Scope.detach" => match (arg(0).deref(), arg(1).deref()) {
            (Value::Scope(sc), Value::Task(t)) => {
                vm.detach(&sc, t.id)?;
                Value::Void
            }
            _ => return dynamic("Scope.detach takes a task"),
        },
        "Task.abandon" => match arg(0).deref() {
            Value::Task(t) => {
                vm.cancel(t.id);
                vm.join_task(t.id)?;
                Value::Void
            }
            _ => return dynamic("Task.abandon"),
        },
        "join" => Value::Join(Rc::new(a.iter().map(|v| v.deref()).collect())),
        "checkpoint" => {
            vm.checkpoint()?;
            Value::Void
        }
        "injectDefect" => {
            let kind = match arg(0).deref() {
                Value::Str(s) => s.to_string(),
                other => display(&other),
            };
            return defect(kind);
        }
        "Clock.sleep" => match arg(1).deref() {
            Value::Dur(ns) => Value::Future(Rc::new(FutureVal::new("Clock.sleep", crate::executor::Work::Intrinsic { name: "Clock.sleep", args: vec![Value::Sleep(ns)] }))),
            other => return dynamic(format!("Clock.sleep of {}", display(&other))),
        },
        // `await m.lock()` suspends until the lock is free: another task may hold it across a `checkpoint()` (12.7;
        // X-1153, D-1614)
        "Mutex.lock" => Value::Future(Rc::new(FutureVal::new("Mutex.lock", crate::executor::Work::Intrinsic { name: "Mutex.lock", args: a.clone() }))),
        "Mutex.lockBlocking" => match arg(0) {
            // a holder stopped on a defect while it held the lock (12.7, 10.8; X-952, D-1124)
            Value::Mutex(m) if m.borrow().poisoned => failure("concurrency.poisoned", vec![]),
            // the task already holds it: an expected condition, so an outcome, not a halt (12.7, 10.8; X-917, D-1066)
            Value::Mutex(m) if m.borrow().held => failure("mutex.deadlock", vec![]),
            Value::Mutex(m) => {
                let holder = vm.task_identity();
                {
                    let mut b = m.borrow_mut();
                    b.held = true;
                    b.holder = holder;
                }
                vm.held_guards.push(m.clone());
                Value::Guard(m)
            }
            _ => return dynamic("lockBlocking"),
        },
        // the protected value, through the exclusive guard (12.7; D-23)
        "MutexGuard.get" => match arg(0) {
            Value::Guard(m) => deep_copy(&m.borrow().value),
            _ => return dynamic("MutexGuard.get"),
        },
        "MutexGuard.set" => match arg(0) {
            Value::Guard(m) => {
                let old = std::mem::replace(&mut m.borrow_mut().value, arg(1));
                vm.destroy(old)?;
                Value::Void
            }
            _ => return dynamic("MutexGuard.set"),
        },
        "MutexGuard.replace" => match arg(0) {
            Value::Guard(m) => std::mem::replace(&mut m.borrow_mut().value, arg(1)),
            _ => return dynamic("MutexGuard.replace"),
        },
        "AtomicInt.create" => Value::Atomic(Rc::from("AtomicInt"), Rc::new(std::sync::atomic::AtomicI64::new(int(&arg(0))? as i64))),
        "AtomicBool.create" => Value::Atomic(Rc::from("AtomicBool"), Rc::new(std::sync::atomic::AtomicI64::new(if matches!(arg(0), Value::Bool(true)) { 1 } else { 0 }))),
        "AtomicInt.load" | "AtomicBool.load" => match arg(0) {
            Value::Atomic(kind, v) => {
                let n = v.load(atomic_order(&arg(1)));
                if &*kind == "AtomicBool" { Value::Bool(n != 0) } else { Value::Int(n as i128) }
            }
            _ => return dynamic("load"),
        },
        "AtomicInt.store" | "AtomicBool.store" => match arg(0) {
            Value::Atomic(_, v) => {
                v.store(atomic_number(&arg(1))?, atomic_order(&arg(2)));
                Value::Void
            }
            _ => return dynamic("store"),
        },
        "AtomicInt.fetchAdd" => match arg(0) {
            Value::Atomic(_, v) => Value::Int(v.fetch_add(int(&arg(1))? as i64, atomic_order(&arg(2))) as i128),
            _ => return dynamic("fetchAdd"),
        },
        "AtomicInt.compareExchange" | "AtomicBool.compareExchange" => match arg(0) {
            Value::Atomic(_, v) => {
                let order = atomic_order(&arg(3));
                let failure = if order == std::sync::atomic::Ordering::Release { std::sync::atomic::Ordering::Relaxed } else { order };
                Value::Bool(v.compare_exchange(atomic_number(&arg(1))?, atomic_number(&arg(2))?, order, failure).is_ok())
            }
            _ => return dynamic("compareExchange"),
        },
        // ---- host: development adapters (15, 11.6)
        "Host.capabilities" => {
            // the capabilities are created once per run (11.6): the checker admits one direct call, in the entry
            // `main`; a second creation means that guarantee is broken, the runtime-invariant defect (10.8; D-110)
            if vm.caps_made.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return defect("runtime_invariant");
            }
            let kinds = ["fileSystem", "network", "clock", "random", "environment", "process", "supervisor", "console", "secretAccess", "rawSql"];
            let mut fields = Vec::new();
            for k in kinds {
                let c = cap(k);
                if let Value::Cap(cv) = &c {
                    if let ("fileSystem", Some(root)) = (k, dev_root()) {
                        cv.state.borrow_mut().insert("root".into(), Value::str(&root));
                    }
                    if k == "random" {
                        let seed: i128 = std::env::var("FORTIS_DEV_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                        cv.state.borrow_mut().insert("seed".into(), Value::Int(seed));
                    }
                }
                fields.push((Rc::from(k), c));
            }
            Value::Obj(shared(Obj::new(Rc::from("Capabilities"), fields)))
        }
        "Path.parse" => {
            let t = text(&arg(0))?;
            if t.is_empty() || t.contains('\0') {
                failure("path.invalid", vec![("text", Value::Str(t))])
            } else {
                Value::Path(t)
            }
        }
        // the configuration class, loaded from its layers (Platform 10.1, X-905)
        "Config.load" => return crate::config::load(vm, &a),
        // the Runtime host kit's `serve` and `start`, which the `application` head's `run` and `start` call (X-923)
        "serve" | "start" => return crate::http::intrinsic(vm, name, &a),
        // `fortis.runtime`'s `Tls.load` (X-942), the kit class's one associated function, which the IR names by its class
        "kit:fortis.runtime:Tls" | "Tls.load" => return crate::http::tls_load(&a),
        // jobs and schedules (`fortis.jobs`; Platform 5.5, X-1410)
        "Queue.enqueue" | "RunningServer.runJobs" | "RunningServer.advance" => return crate::http::jobs_intrinsic(vm, name, &a),
        "RunningServer.port" => match arg(0).deref() {
            Value::Obj(o) => o.borrow().fields.iter().find(|(k, _)| &**k == "port").map(|(_, v)| v.clone()).unwrap_or(Value::Int(0)),
            _ => return dynamic("RunningServer.port of a non-server"),
        },
        // `fortis.http.client` (v0.3 R6, R13; X-932): a running server's client sends to it over loopback, through
        // fortis-runtime's `client::exchange`
        "RunningServer.client" => match arg(0).deref() {
            Value::Obj(o) => {
                let port = o.borrow().fields.iter().find(|(k, _)| &**k == "port").map(|(_, v)| v.clone()).unwrap_or(Value::Int(0));
                let port = match port {
                    Value::Int(p) if (0..=65535).contains(&p) => p as u16,
                    _ => return dynamic("RunningServer.client of a server without a port"),
                };
                let tls = matches!(o.borrow().fields.iter().find(|(k, _)| &**k == "tls").map(|(_, v)| v.clone()), Some(Value::Bool(true)));
                let hosts = kept_hosts(&obj_field(&arg(0), "hosts")?)?;
                client_value(&fortis_runtime::client::Settings { hosts, ..fortis_runtime::client::Settings::server(port, tls) })
            }
            _ => return dynamic("RunningServer.client of a non-server"),
        },
        "Client.send" | "Client.get" | "Client.delete" | "Client.post" | "Client.put" | "Client.patch" | "Client.postForm" => {
            // the program and a started server's handlers take turns, and a request is where the turn passes (D-1153)
            let _outside = crate::http::outside(vm);
            return client_request(name, &a);
        }
        "kit:fortis.http.client:Client" | "Client.create" | "Client.withTimeout" | "Client.withMaxBody" | "Client.withMaxRedirects" | "Client.withIdleTimeout" | "Client.withMaxConnections" | "Client.trusting" => return client_make(name, &a),
        // `Header.of(name, value)`, the kit class's one associated function, which the IR names by its class
        "Header.of" | "kit:fortis.http.client:Header" => header_value(&text(&arg(0))?, &text(&arg(1))?),
        "Response.text" => obj_field(&arg(0), "body")?,
        "Response.header" => {
            let want = text(&arg(1))?;
            let headers = match obj_field(&arg(0), "headers")? {
                Value::List(l) => l.borrow().clone(),
                _ => return dynamic("Response.header of a response without headers"),
            };
            let mut found = Value::Null;
            for h in headers {
                if text(&obj_field(&h, "name")?)?.eq_ignore_ascii_case(&want) {
                    found = obj_field(&h, "value")?.present();
                    break;
                }
            }
            found
        }
        "reveal" => match arg(0) {
            Value::Secret(v) => {
                vm.emit(vec![("kind".into(), "audit".into()), ("event".into(), "secret.reveal".into()),
                    ("secret".into(), display(&Value::Secret(v.clone()))), ("at".into(), vm.intrinsic_at.clone())]);
                deep_copy(&v)
            },
            _ => return dynamic("reveal of a non-secret"),
        },
        // the token verifiers of `fortis.security` (v0.3 R19; X-926 to X-929): fortis-runtime's auth core on ring,
        // as natively; a failure carries its code alone
        "Tokens.checkKey" | "Tokens.verify" | "Tokens.claimText" | "Tokens.claimInteger" | "Tokens.claimFlag" | "Tokens.bearer" | "Tokens.sameKey"
        | "Tokens.claimTexts" | "Tokens.claimScopes" => return tokens(name, &a),
        // a log statement (13, LANG-13-04): one `log` record on the diagnostic plane, never the program's output
        "log.info" | "log.warn" | "log.error" => return log(vm, name, vec![(String::new(), arg(0))]),
        "Console.print" => {
            let s = display(&arg(1));
            // a session attributes each line to its root invocation and generation (SP-07 design 2)
            if let Some(g) = &vm.gen {
                // the driver's VM runs a synchronous invocation with its root set; a task's VM has its task's root
                let root = if vm.root != 0 { vm.root } else { vm.sched.as_ref().map(|sc| sc.lock().tasks[vm.task].root).unwrap_or(0) };
                vm.reports.push(vec![("kind".into(), "print".into()), ("root".into(), root.to_string()), ("gen".into(), g.id.to_string()), ("text".into(), s.clone())]);
            }
            // the live host writes the line now, before any record the program writes after it (LR 15; X-1296)
            match &vm.host {
                crate::Host::Live(live) => live.console(&s),
                crate::Host::Kept => vm.out.push(s),
            }
            Value::Void
        }
        "Network.resolve" | "Network.allowHosts" => return network_call(name, &arg(0), &arg(1)),
        "Clock.now" => match arg(0) {
            Value::Cap(c) => match c.state.borrow().get("frozen") {
                Some(v) => v.clone(),
                None => Value::Time(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0)),
            },
            _ => return dynamic("Clock.now"),
        },
        "Clock.frozen" => {
            let c = cap("clock");
            if let Value::Cap(cv) = &c {
                cv.state.borrow_mut().insert("frozen".into(), arg(1));
            }
            c
        }
        "Clock.elapsedSince" => {
            let now = call(vm, "Clock.now", vec![arg(0)])?;
            match (now, arg(1)) {
                (Value::Time(n), Value::Time(t)) => {
                    if t > n {
                        failure("clock.future", vec![])
                    } else {
                        dur(n as i128 - t as i128)
                    }
                }
                _ => return dynamic("elapsedSince"),
            }
        }
        "Random.below" => match arg(0) {
            Value::Cap(c) => {
                let bound = int(&arg(1))?;
                if bound < 1 {
                    return dynamic("Random.below needs bound >= 1 (proof-required)");
                }
                let b = bound as u128;
                let limit = ((1u128 << 64) / b) * b;
                loop {
                    let seed = c.state.borrow().get("seed").and_then(|v| v.as_int()).unwrap_or(0) as u64;
                    let (s, z) = splitmix(seed);
                    c.state.borrow_mut().insert("seed".into(), Value::Int(s as i128));
                    if (z as u128) < limit {
                        break Value::Int((z as u128 % b) as i128);
                    }
                }
            }
            _ => return dynamic("Random.below"),
        },
        "Random.seeded" => {
            let r = cap("random");
            if let Value::Cap(cv) = &r {
                cv.state.borrow_mut().insert("seed".into(), Value::Int(int(&arg(1))?.rem_euclid(1i128 << 64)));
            }
            r
        }
        "Environment.get" => {
            let n = text(&arg(1))?;
            if n.is_empty() || n.contains('=') {
                Value::Null
            } else {
                match std::env::var(&*n) {
                    Ok(v) => Value::Secret(Rc::new(Value::str(&v))),
                    Err(_) => Value::Null,
                }
            }
        }
        "Process.run" => {
            let p = text(&arg(1))?;
            match &*p {
                "true" => Value::Int(0),
                "false" => Value::Int(1),
                _ => failure("process.denied", vec![("program", Value::Str(p))]),
            }
        }
        "RawSql.execute" => failure("sql.unavailable", vec![]),
        "FileSystem.readText" | "FileSystem.readAll" | "FileSystem.writeAll" | "FileSystem.open" | "FileSystem.create" | "FileSystem.subtree" => {
            use fortis_runtime::test_capabilities::{self as confine, Refusal};
            let c = match arg(0) {
                Value::Cap(c) => c,
                _ => return dynamic(name.to_string()),
            };
            let p = match arg(1) {
                Value::Path(p) => p,
                _ => return dynamic("expected a Path"),
            };
            let root = match c.state.borrow().get("root") {
                Some(Value::Str(r)) => Some(r.to_string()),
                _ => None,
            };
            let pv = || vec![("path", Value::Path(p.clone()))];
            // every open is below the root and follows no link (D-1305); a host that cannot do that refuses loudly
            let refused = |r: Refusal, not_a_file: &str| -> R<Value> {
                Ok(match r {
                    Refusal::Outside => failure("fs.outside_root", pv()),
                    Refusal::NotFound => failure("fs.not_found", pv()),
                    Refusal::NotAFile => failure(not_a_file, pv()),
                    Refusal::Unsupported => return dynamic(confine::UNSUPPORTED),
                })
            };
            if name == "FileSystem.subtree" {
                let sub = cap("fileSystem");
                if let (Some(root), Value::Cap(sc)) = (&root, &sub) {
                    match confine::make_dir(std::path::Path::new(root), &p) {
                        Ok(full) => { sc.state.borrow_mut().insert("root".into(), Value::str(&full.to_string_lossy())); }
                        Err(Refusal::Unsupported) => return dynamic(confine::UNSUPPORTED),
                        Err(_) => {}
                    }
                }
                return Ok(sub);
            }
            let Some(root) = root else { return Ok(failure("fs.outside_root", pv())) };
            let root = std::path::Path::new(&root);
            match name {
                "FileSystem.readText" | "FileSystem.readAll" | "FileSystem.open" => {
                    let mut file = match confine::open_read(root, &p) {
                        Ok(f) => f,
                        Err(r) => return refused(r, if name == "FileSystem.open" { "fs.not_found" } else { "fs.not_a_file" }),
                    };
                    if name == "FileSystem.open" {
                        return Ok(Value::File(shared(FileVal { handle: Some(file), mode: 'r' })));
                    }
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    if file.read_to_end(&mut bytes).is_err() {
                        return Ok(failure("fs.not_found", pv()));
                    }
                    if name == "FileSystem.readAll" {
                        Value::Bytes(Rc::new(bytes))
                    } else {
                        match String::from_utf8(bytes) {
                            Ok(s) => Value::str(&s),
                            Err(_) => failure("fs.invalid_text", pv()),
                        }
                    }
                }
                _ => {
                    let mut file = match confine::open_write(root, &p) {
                        Ok(f) => f,
                        Err(r) => return refused(r, "fs.not_found"),
                    };
                    if name == "FileSystem.writeAll" {
                        use std::io::Write;
                        match file.write_all(text(&arg(2))?.as_bytes()) {
                            Ok(()) => Value::Void,
                            Err(_) => failure("fs.not_found", pv()),
                        }
                    } else {
                        Value::File(shared(FileVal { handle: Some(file), mode: 'w' }))
                    }
                }
            }
        }
        "File.readAll" | "File.writeAll" | "File.close" => {
            let f = match arg(0) {
                Value::File(f) => f,
                _ => return dynamic(name.to_string()),
            };
            let mut f = f.borrow_mut();
            if name == "File.close" {
                f.handle = None;
                return Ok(Value::Void);
            }
            let mode = f.mode;
            let Some(handle) = f.handle.as_mut() else { return Ok(failure("fs.closed", vec![])); };
            if name == "File.readAll" {
                if mode != 'r' { return Ok(failure("fs.wrong_mode", vec![])); }
                use std::io::Read;
                let mut rest = Vec::new();
                if handle.read_to_end(&mut rest).is_err() { return defect("runtime_invariant"); }
                Value::Bytes(Rc::new(rest))
            } else {
                if mode != 'w' { return Ok(failure("fs.wrong_mode", vec![])); }
                let bytes = match arg(1) {
                    Value::Bytes(b) => b,
                    _ => return dynamic("File.writeAll of non-bytes"),
                };
                use std::io::Write;
                if handle.write_all(&bytes).is_err() { return defect("runtime_invariant"); }
                Value::Void
            }
        }

        "CsrfToken.markup" => {
            let token = text(&obj_field(&arg(0), "value")?)?.to_string();
            Value::str(&fortis_runtime::csrf::markup(&token))
        },
        "Authenticators.requireApi" => {
            if !matches!(obj_field(&arg(0),"session")?, Value::Null) || !matches!(obj_field(&arg(1),"session")?, Value::Null) {
                return dynamic("a session authenticator cannot be combined");
            }
            Value::Void
        }
        "Session.start" | "Session.end" | "Sessions.cookie" | "Sessions.createTable" => {
            #[cfg(all(feature = "http", feature = "data"))]
            {
                match name {
                    "Sessions.cookie" => {
                        let Value::Database(db) = arg(0) else { return dynamic("session requires Database"); };
                        let Value::Secret(key) = arg(1) else { return dynamic("session requires Secret[String]"); };
                        let Value::Dur(lifetime) = arg(2) else { return dynamic("session requires Duration"); };
                        let handle = match fortis_runtime::sessions::configure(db, &text(&key)?, lifetime as i128, &text(&obj_field(&arg(3),"value")?)?) {
                            Ok(h) => h, Err(_) => return dynamic("invalid session configuration"),
                        };
                        Value::Obj(shared(Obj::new(Rc::from("Authenticator"), vec![(Rc::from("session"),Value::str(&handle)),
                            (Rc::from("token"),Value::Null), (Rc::from("identify"),Value::Null), (Rc::from("keys"),Value::List(shared(vec![]))),
                            (Rc::from("issuer"),Value::Null)])))
                    }
                    "Sessions.createTable" => {
                        let Value::Db(db) = arg(0) else { return dynamic("session table requires Db"); };
                        db.create_sessions().map_or_else(crate::data::error, |_| Value::Void)
                    }
                    _ => {
                        let handle = text(&obj_field(&arg(0),"handle")?)?;
                        if handle.is_empty() { return dynamic("session operation requires a session authenticator"); }
                        let result = if name == "Session.start" { fortis_runtime::sessions::start(&handle, &crate::codec::to_json(vm.prog, &arg(1))?) }
                            else { fortis_runtime::sessions::end(&handle) };
                        result.map_or_else(crate::data::error, |_| Value::Void)
                    }
                }
            }
            #[cfg(not(all(feature = "http", feature = "data")))]
            { return dynamic("sessions require HTTP and data runtimes"); }
        }
        "Passwords.hash" | "Passwords.dummyMatch" | "PasswordHash.matches" => {
            #[cfg(feature = "http")]
            {
                let secret = if name == "PasswordHash.matches" { arg(1) } else { arg(0) };
                let Value::Secret(v) = secret else { return dynamic("password requires Secret[String]"); };
                let password = text(&v)?;
                match name {
                    "Passwords.hash" => {
                        let hash = fortis_runtime::passwords::hash(&password).map_err(|e| Exit::Halt(Halt::Dynamic(e.into())))?;
                        Value::Obj(shared(Obj::new(Rc::from("PasswordHash"), vec![(Rc::from("value"), Value::str(&hash))])))
                    }
                    "Passwords.dummyMatch" => Value::Bool(fortis_runtime::passwords::dummy_match(&password)),
                    _ => Value::Bool(fortis_runtime::passwords::matches(&text(&obj_field(&arg(0), "value")?)?, &password)),
                }
            }
            #[cfg(not(feature = "http"))]
            { return dynamic("passwords require the security runtime"); }
        }
        "SafeUrl.parse" | "Page.html" | "Page.redirect"
        | "Shown.blank" | "Shown.text" | "Shown.error" | "Shown.input"
        => {
            let (owner, _) = name.split_once('.').unwrap();
            let module = match owner {
                "Passwords" | "PasswordHash" => "fortis.security",
                "Database" => "fortis.data",
                "LocalPath" | "Session" | "CsrfToken" => "fortis.http.server",
                "Shown" => "fortis.web.forms",
                "Sessions" => "fortis.security.sessions",
                _ => "fortis.web.ssr",
            };
            return dynamic(format!("kit not available: `{owner}` comes from {module}, which this kernel does not implement"));
        }
        other => {
            if let Some(rest) = other.strip_prefix("kit:") {
                let (module, tname) = rest.split_once(':').unwrap_or((rest, ""));
                return dynamic(format!("kit not available: `{tname}` comes from {module}, which this kernel does not implement"));
            }
            // a type's own `equals`/`compare` that its declaration does not provide: a core type's, or a derived
            // Equatable/Comparable's, run by the kernel (X-516; D-84, D-85). The checker proved the receiver's type
            // implements the interface; a program type is an object or enum, a core type names it in the table.
            if let Some((tname, m)) = other.rsplit_once('.') {
                // `display` of a core Displayable type (a container of Displayable items and a newtype over a
                // Displayable representation included), or a derived one's: the text interpolation shows, written
                // into the builder. The checker proved the receiver's type implements Displayable (6.10; D-930).
                if m == "display" && a.len() == 2 {
                    let text = vm.show(&arg(0).deref())?;
                    return match arg(1).deref() {
                        Value::Builder(b) => {
                            b.borrow_mut().push_str(&text);
                            Ok(Value::Void)
                        }
                        _ => dynamic("display into a non-builder"),
                    };
                }
                if (m == "equals" || m == "compare") && a.len() == 2 {
                    let recv = arg(0);
                    let core_ok = (m == "equals" && fortis_types::decls::builtin_implements(tname, "Equatable"))
                        || (m == "compare" && fortis_types::decls::builtin_implements(tname, "Comparable"));
                    if matches!(recv, Value::Obj(_) | Value::Enum(_)) || core_ok {
                        return if m == "equals" {
                            Ok(Value::Bool(vm.equal(&recv, &arg(1))?))
                        } else {
                            let variant = match vm.compare(&recv, &arg(1))? {
                                std::cmp::Ordering::Less => "Less",
                                std::cmp::Ordering::Equal => "Equal",
                                std::cmp::Ordering::Greater => "Greater",
                            };
                            Ok(Value::Enum(Rc::new(EnumVal { ty: Rc::from("Ordering"), variant: Rc::from(variant), fields: vec![] })))
                        };
                    }
                }
            }
            return dynamic(format!("`{other}` is not implemented in the VM"));
        }
    })
}

/// The position of the entry of an `OrderedMap` whose key `compare`s equal to `key` (`Ok`), or the position it would
/// take (`Err`): a binary search, O(log n) comparisons, each of which may run the key's own `compare` (6.7; X-1174).
pub(crate) fn ordered_find(vm: &mut Vm, m: &Shared<OrderedMap>, key: &Value) -> R<Result<usize, usize>> {
    let (mut lo, mut hi) = (0, m.borrow().entries.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let probe = m.borrow().entries[mid].0.clone();
        match vm.compare(&probe, key)? {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Ok(Ok(mid)),
        }
    }
    Ok(Err(lo))
}

/// The shared Unicode grapheme implementation (D-713).
fn graphemes(s: &str) -> i128 {
    fortis_runtime::graphemes::count(s) as i128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_records_its_fingerprint_and_call_site() {
        let prog = fortis_mir::Program::default();
        let mut vm = Vm::new(&prog, "audit.ft");
        vm.intrinsic_at = "audit.ft:12".into();
        let secret = Value::Secret(crate::sync::Rc::new(Value::str("never in records")));
        let fingerprint = display(&secret);
        assert_eq!(display(&call(&mut vm, "reveal", vec![secret]).unwrap()), "never in records");
        let r: std::collections::BTreeMap<_, _> = vm.reports[0].iter().cloned().collect();
        assert_eq!(r["kind"], "audit");
        assert_eq!(r["event"], "secret.reveal");
        assert_eq!(r["secret"], fingerprint);
        assert_eq!(r["at"], "audit.ft:12");
        assert!(!format!("{r:?}").contains("never in records"));
    }

    #[test]
    fn seed_calls_refuse_before_reading_placeholder_values() {
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "seed.ft");
        let request = crate::http::request_context("seed", "/");
        for field in ["session", "csrf"] {
            assert!(vm.field(&request, field).is_ok());
        }
        for name in [
            "kit:fortis.web.forms:Shown", "kit:fortis.web.ssr:Page",
        ] {
            match call(&mut vm, name, vec![]) {
                Err(Exit::Halt(Halt::Dynamic(message))) => assert!(message.starts_with("kit not available:"), "{name}: {message}"),
                other => panic!("{name}: expected unavailable kit, got {other:?}"),
            }
        }
    }

    /// D-110's backstop: the checker admits one creation of the capabilities per run; the VM refuses a second one
    /// with the runtime-invariant defect (10.8), shared by every VM of the run.
    #[test]
    fn a_second_creation_is_the_runtime_invariant_defect() {
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "t.ft");
        assert!(call(&mut vm, "Host.capabilities", vec![]).is_ok(), "the first creation is admitted");
        let mut task = Vm::new(&prog, "t.ft");
        task.caps_made = vm.caps_made.clone();
        match call(&mut task, "Host.capabilities", vec![]) {
            Err(Exit::Halt(Halt::Defect(k))) => assert_eq!(k, "runtime_invariant"),
            _ => panic!("a second creation in the run must be the runtime-invariant defect"),
        }
        assert!(call(&mut Vm::new(&prog, "t.ft"), "Host.capabilities", vec![]).is_ok(), "another run creates its own");
        release_dev_root();
    }

    fn code(v: &Value) -> Option<String> {
        match v {
            Value::Failure(f) => Some(f.borrow().code.to_string()),
            _ => None,
        }
    }

    #[test]
    fn files_keep_handles_and_report_io_defects() {
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let path = folder.path().join("probe");
        std::fs::write(&path, "keep").unwrap();
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "file.ft");
        let fs = cap("fileSystem");
        if let Value::Cap(c) = &fs { c.state.borrow_mut().insert("root".into(), Value::str(&folder.path().to_string_lossy())); }
        let file = call(&mut vm, "FileSystem.open", vec![fs, Value::Path(Rc::from("probe"))]).unwrap();
        // POSIX removes an open file's name and the handle reads on; Windows shares an open file for reading and
        // writing, never for deletion, so nothing removes or renames it while it is open (D-2106), and the handle reads
        // on there too (D-2229)
        let removed = std::fs::remove_file(&path);
        assert_eq!(removed.is_err(), cfg!(windows), "{removed:?}");
        match call(&mut vm, "File.readAll", vec![file.clone()]).unwrap() {
            Value::Bytes(bytes) => assert_eq!(&*bytes, b"keep"),
            other => panic!("expected retained file contents, got {other:?}"),
        }
        call(&mut vm, "File.close", vec![file.clone()]).unwrap();
        if cfg!(windows) {
            std::fs::remove_file(&path).unwrap();
        }
        assert_eq!(code(&call(&mut vm, "File.readAll", vec![file]).unwrap()).as_deref(), Some("fs.closed"));
        // A write-only OS handle tagged as readable injects an I/O error after open.
        let bad = Value::File(shared(FileVal { handle: Some(std::fs::File::create(folder.path().join("write")).unwrap()), mode: 'r' }));
        assert!(matches!(call(&mut vm, "File.readAll", vec![bad]), Err(Exit::Halt(Halt::Defect(k))) if k == "runtime_invariant"));
    }

    /// D-1305: each refusal of a confined open is its operation's contract failure (`fs.not_a_file` for a directory
    /// read, `fs.not_found` for a directory opened or written and for a missing parent, `fs.outside_root` for an
    /// escape), and a subtree made through the no-follow walk confines the operations below it.
    #[test]
    fn confined_opens_keep_each_contract_failure() {
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        std::fs::create_dir(folder.path().join("dir")).unwrap();
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "file.ft");
        let fs = cap("fileSystem");
        if let Value::Cap(c) = &fs { c.state.borrow_mut().insert("root".into(), Value::str(&folder.path().to_string_lossy())); }
        let mut run = |name: &str, path: &str, extra: Option<Value>| {
            let mut args = vec![fs.clone(), Value::Path(Rc::from(path))];
            args.extend(extra);
            call(&mut vm, name, args).unwrap()
        };
        assert_eq!(code(&run("FileSystem.readText", "dir", None)).as_deref(), Some("fs.not_a_file"));
        assert_eq!(code(&run("FileSystem.readAll", "dir", None)).as_deref(), Some("fs.not_a_file"));
        assert_eq!(code(&run("FileSystem.open", "dir", None)).as_deref(), Some("fs.not_found"));
        assert_eq!(code(&run("FileSystem.writeAll", "dir", Some(Value::str("x")))).as_deref(), Some("fs.not_found"));
        assert_eq!(code(&run("FileSystem.create", "missing/new", None)).as_deref(), Some("fs.not_found"));
        assert_eq!(code(&run("FileSystem.readText", "../escape", None)).as_deref(), Some("fs.outside_root"));
        assert_eq!(code(&run("FileSystem.writeAll", "dir/new", Some(Value::str("written")))), None);
        assert_eq!(std::fs::read_to_string(folder.path().join("dir/new")).unwrap(), "written");
        let sub = run("FileSystem.subtree", "made/deeper", None);
        assert!(folder.path().join("made/deeper").is_dir());
        assert_eq!(code(&call(&mut vm, "FileSystem.writeAll", vec![sub.clone(), Value::Path(Rc::from("inner")), Value::str("x")]).unwrap()), None);
        assert!(folder.path().join("made/deeper/inner").is_file());
        assert_eq!(code(&call(&mut vm, "FileSystem.readText", vec![sub, Value::Path(Rc::from("../../dir/new"))]).unwrap()).as_deref(), Some("fs.outside_root"));
    }

    /// D-1298: the development root a run made is removed when the run ends, with what was written there; a
    /// FORTIS_DEV_ROOT is kept. Each case runs in a child process, which owns its environment.
    #[test]
    fn a_made_development_root_is_released() {
        const CHILD: &str = "FORTIS_VM_RELEASE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let root = dev_root().expect("a development root");
            std::fs::write(std::path::Path::new(&root).join("written"), "x").unwrap();
            release_dev_root();
            println!("still there: {}", std::path::Path::new(&root).exists());
            return;
        }
        let parent = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let kept = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let run = |explicit: Option<&std::path::Path>| {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "intrinsics::tests::a_made_development_root_is_released", "--nocapture"]).env(CHILD, "1").env("TMPDIR", parent.path());
            match explicit { Some(p) => { child.env("FORTIS_DEV_ROOT", p); } None => { child.env_remove("FORTIS_DEV_ROOT"); } }
            let out = child.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert!(run(None).contains("still there: false"));
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0, "nothing left under TMPDIR");
        assert!(run(Some(kept.path())).contains("still there: true"));
        assert!(kept.path().join("written").is_file());
    }

    #[test]
    fn failed_test_folder_supplies_no_root() {
        const CHILD: &str = "FORTIS_VM_FOLDER_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let supplied = crate::test_capabilities::Supplied::new(&[("files".into(), "FileSystem".into())], 42).unwrap();
            let Value::Cap(c) = &supplied.args[0].1 else { panic!("file system"); };
            assert_eq!(code(&fs_resolve(c, "probe").unwrap_err()).as_deref(), Some("fs.outside_root"));
            return;
        }
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "intrinsics::tests::failed_test_folder_supplies_no_root", "--nocapture"])
            .env(CHILD, "1").env("TMPDIR", folder.path().join("missing")).output().unwrap();
        assert!(out.status.success(), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!folder.path().join("missing").exists());
    }

    /// X-952, D-1124: the guards a stopped task took (from the mark on) are released and their mutexes poisoned, so a
    /// later lock fails `concurrency.poisoned`; a guard taken before the mark keeps its lock, and a dropped guard
    /// leaves the list.
    #[test]
    fn a_stopped_task_poisons_the_mutexes_it_held() {
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "t.ft");
        let before = call(&mut vm, "Mutex.create", vec![Value::Int(1)]).unwrap();
        let during = call(&mut vm, "Mutex.create", vec![Value::Int(2)]).unwrap();
        let kept = call(&mut vm, "Mutex.lockBlocking", vec![before.clone()]).unwrap();
        let mark = vm.held_guards.len();
        let dropped = call(&mut vm, "Mutex.lockBlocking", vec![during.clone()]).unwrap();
        vm.destroy(dropped).unwrap();
        assert_eq!(vm.held_guards.len(), mark, "a dropped guard leaves the list");
        let _held = call(&mut vm, "Mutex.lockBlocking", vec![during.clone()]).unwrap();
        vm.poison_guards(mark);
        assert!(vm.held_guards.len() == mark);
        assert_eq!(code(&call(&mut vm, "Mutex.lockBlocking", vec![during.clone()]).unwrap()).as_deref(), Some("concurrency.poisoned"));
        assert_eq!(code(&call(&mut vm, "Mutex.lockBlocking", vec![before.clone()]).unwrap()).as_deref(), Some("mutex.deadlock"), "the guard taken before the mark still holds its lock");
        vm.destroy(kept).unwrap();
        assert!(code(&call(&mut vm, "Mutex.lockBlocking", vec![before]).unwrap()).is_none(), "released by its own guard, it locks again");
    }
    #[test]
    fn atomic_compare_exchange_reports_success_and_keeps_mismatch() {
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "atomic.ft");
        for kind in ["AtomicInt", "AtomicBool"] {
            let (before, after) = if kind == "AtomicInt" { (Value::Int(4), Value::Int(9)) } else { (Value::Bool(false), Value::Bool(true)) };
            let value = call(&mut vm, &format!("{kind}.create"), vec![before.clone()]).unwrap();
            assert!(matches!(call(&mut vm, &format!("{kind}.compareExchange"), vec![value.clone(), after.clone(), before.clone()]).unwrap(), Value::Bool(false)));
            assert!(matches!(call(&mut vm, &format!("{kind}.compareExchange"), vec![value.clone(), before, after]).unwrap(), Value::Bool(true)));
        }
    }

    #[test]
    fn atomic_ordered_load_store_fetch_add_and_failure_order() {
        use std::sync::atomic::Ordering;
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "atomic.ft");
        for (variant, wanted) in [("SeqCst", Ordering::SeqCst), ("Acquire", Ordering::Acquire), ("Release", Ordering::Release)] {
            let order = Value::Enum(Rc::new(EnumVal { ty: Rc::from("UpdateOrder"), variant: Rc::from(variant), fields: vec![] }));
            assert_eq!(atomic_order(&order), wanted);
            let value = call(&mut vm, "AtomicInt.create", vec![Value::Int(i64::MAX as i128)]).unwrap();
            assert!(matches!(call(&mut vm, "AtomicInt.fetchAdd", vec![value.clone(), Value::Int(1), order.clone()]).unwrap(), Value::Int(n) if n == i64::MAX as i128));
            assert!(matches!(call(&mut vm, "AtomicInt.load", vec![value.clone()]).unwrap(), Value::Int(n) if n == i64::MIN as i128));
            assert!(matches!(call(&mut vm, "AtomicInt.compareExchange", vec![value.clone(), Value::Int(0), Value::Int(1), order]).unwrap(), Value::Bool(false)));
            call(&mut vm, "AtomicInt.store", vec![value.clone(), Value::Int(7)]).unwrap();
            assert!(matches!(call(&mut vm, "AtomicInt.load", vec![value]).unwrap(), Value::Int(7)));
        }
        assert_eq!(atomic_order(&Value::Void), Ordering::SeqCst);
        assert_eq!(atomic_number(&Value::Bool(false)).unwrap(), 0);
        assert_eq!(atomic_number(&Value::Bool(true)).unwrap(), 1);
    }

}
