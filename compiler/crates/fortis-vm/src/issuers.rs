//! `fortis.security.issuers` and `fortis.security.testing` on the VM (Platform 8.2; design-auth 0.2, 0.6; X-1417), as
//! `interpreter/intrinsics.py` gives them: an `Issuer` is a handle to fortis-runtime's `issuers` registry, its verifier
//! an `Authenticator` whose `issuer` names that handle, and a test's issuer a handle to fortis-runtime's `test_issuer`.
//! Only the HTTP runtime has them, since an issuer is reached through the HTTP client; a VM built without it refuses
//! them loudly. A failure carries its code alone.

use crate::machine::{dynamic, Vm, R};
use crate::sync::Rc;
use crate::value::{shared, Obj, Value};

/// The intrinsic `name` when it is one of these kits' (or an issuer's token check), else None.
pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> Option<R<Value>> {
    let known = matches!(name, "Tokens.verifyIssued" | "Tokens.refreshIssued")
        || ["Issuer.", "TestClaims.", "TestIssuer."].iter().any(|p| name.starts_with(p))
        || ["kit:fortis.security.issuers:", "kit:fortis.security.testing:"].iter().any(|p| name.starts_with(p));
    if !known {
        return None;
    }
    #[cfg(feature = "http")]
    {
        Some(host::call(vm, name, a))
    }
    #[cfg(not(feature = "http"))]
    {
        let _ = (vm, a);
        Some(dynamic(format!("{name} needs the HTTP runtime: this VM was built without the http feature")))
    }
}

#[cfg_attr(not(feature = "http"), allow(dead_code))]
fn object(ty: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Obj(shared(Obj::new(Rc::from(ty), fields.into_iter().map(|(k, v)| (Rc::from(k), v)).collect())))
}

/// A test's issuer stops when its value is destroyed (X-1417).
pub fn stop_test_issuer(o: &Obj) {
    #[cfg(feature = "http")]
    if let Some((_, Value::Str(handle))) = o.fields.iter().find(|(k, _)| &**k == "handle") {
        host::CLOCKS.with(|c| c.borrow_mut().remove(&**handle));
        host::READINGS.with(|c| c.borrow_mut().remove(&**handle));
        fortis_runtime::test_issuer::stop(handle);
    }
    #[cfg(not(feature = "http"))]
    let _ = o;
}

#[cfg(feature = "http")]
mod host {
    use super::*;
    use crate::intrinsics::{client_settings, failure, obj_field, text, texts};
    use fortis_runtime::issuers;
    use fortis_runtime::test_issuer::{self, ClaimValue};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    thread_local! {
        /// Each running test issuer's clock, by its handle: a token's `iat` and `exp` are that clock's now when the
        /// token is made, as the interpreter reads it (a test's clock moves when the test sleeps)
        pub static CLOCKS: RefCell<HashMap<String, Value>> = RefCell::new(HashMap::new());
        /// What each running test issuer's server reads as the test's clock (its codes' times, its ID tokens' `iat`),
        /// by its handle: the clock's now when the issuer started, and again whenever the test plays a browser through
        /// it (X-1418). The server answers on threads of its own, which cannot read the test's clock themselves.
        pub static READINGS: RefCell<HashMap<String, Arc<AtomicI64>>> = RefCell::new(HashMap::new());
    }

    /// The test's clock of the issuer running as `handle`, in whole seconds, now.
    fn test_now(vm: &mut Vm, handle: &str) -> R<i64> {
        let Some(clock) = CLOCKS.with(|c| c.borrow().get(handle).cloned()) else { return dynamic("a test issuer without its clock") };
        seconds(&crate::intrinsics::call(vm, "Clock.now", vec![clock])?)
    }

    fn arg(a: &[Value], i: usize) -> Value {
        a.get(i).map(Value::deref).unwrap_or(Value::Void)
    }

    fn handle(v: &Value) -> R<Rc<str>> {
        text(&obj_field(v, "handle")?)
    }

    fn strings(v: &Value) -> R<Vec<String>> {
        match v.deref() {
            Value::List(l) => l.borrow().iter().map(|x| text(x).map(|t| t.to_string())).collect(),
            other => dynamic(format!("expected a list, got {}", other.type_name())),
        }
    }

    fn seconds(v: &Value) -> R<i64> {
        match v.deref() {
            Value::Time(ns) => Ok((ns as i128).div_euclid(1_000_000_000) as i64),
            Value::Dur(ns) => Ok((ns as i128).div_euclid(1_000_000_000) as i64),
            other => dynamic(format!("expected a Timestamp or a Duration, got {}", other.type_name())),
        }
    }

    /// The variant names of a list of the kit's `Algorithm`s, which are their labels.
    fn labels(v: &Value) -> R<Vec<String>> {
        match v.deref() {
            Value::List(l) => l.borrow().iter().map(|x| match x.deref() {
                Value::Enum(e) => Ok(e.variant.to_string()),
                other => dynamic(format!("expected an Algorithm, got {}", other.type_name())),
            }).collect(),
            other => dynamic(format!("expected a list of algorithms, got {}", other.type_name())),
        }
    }

    fn claims(v: Value) -> Value {
        object("TestClaims", vec![("claims", v)])
    }

    fn with(a: &[Value], name: &str, value: ClaimValue) -> R<Value> {
        let c = text(&obj_field(&arg(a, 0), "claims")?)?;
        Ok(claims(Value::str(&test_issuer::with_claim(&c, name, value))))
    }

    pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
        let name = match name {
            "kit:fortis.security.issuers:Issuer" => "Issuer.create",
            "kit:fortis.security.testing:TestClaims" => "TestClaims.of",
            "kit:fortis.security.testing:TestIssuer" => "TestIssuer.start",
            n => n,
        };
        Ok(match name {
            // a token against the set an issuer's handle names, and that set brought up to date for it first; a fetch
            // gives the program's turn up as a client's request does (D-1153)
            "Tokens.verifyIssued" => {
                let now = seconds(&arg(a, 4))? as i128;
                match issuers::verify_issued(&text(&arg(a, 0))?, &text(&arg(a, 1))?, &text(&arg(a, 2))?, &strings(&arg(a, 3))?, now) {
                    Ok(payload) => Value::str(&payload),
                    Err(code) => failure(code, vec![]),
                }
            }
            "Tokens.refreshIssued" => {
                let _outside = crate::http::outside(vm);
                match issuers::refresh_issued(&text(&arg(a, 0))?, &text(&arg(a, 1))?) {
                    Ok(()) => Value::Void,
                    Err(code) => failure(code, vec![]),
                }
            }
            "Issuer.create" => {
                let settings = client_settings(&arg(a, 0))?;
                let url = text(&arg(a, 1))?;
                let got = {
                    let _outside = crate::http::outside(vm);
                    issuers::create(&settings, &url)
                };
                match got {
                    Ok(h) => object("Issuer", vec![("handle", Value::str(&h))]),
                    Err((code, payload)) => failure(code, payload.iter().map(|(k, v)| (*k, Value::str(v))).collect()),
                }
            }
            "Issuer.url" => match issuers::url(&handle(&arg(a, 0))?) {
                Some(u) => Value::str(&u),
                None => return dynamic("Issuer.url of an issuer that is not held"),
            },
            // `issuer.verifier(audience, identify, algorithms)`: an `Authenticator` whose token verifier is this
            // issuer's, for `audience`, by `algorithms` (never empty, never HMAC)
            "Issuer.verifier" => {
                let issuer = handle(&arg(a, 0))?;
                let audience = text(&arg(a, 1))?;
                let identify = a.get(2).map(Value::deref).unwrap_or(Value::Null);
                let algorithms = match a.get(3).map(Value::deref) {
                    None | Some(Value::Void) => vec!["RS256".to_string()],
                    Some(v) => labels(&v)?,
                };
                if let Some(code) = issuers::verifier_refusal(&audience, &algorithms) {
                    return Ok(failure(code, vec![]));
                }
                let check = object("IssuerCheck", vec![("handle", Value::Str(issuer)), ("audience", Value::Str(audience)), ("algorithms", texts(algorithms))]);
                object("Authenticator", vec![
                    ("session", Value::Null),
                    ("token", Value::Null),
                    ("identify", identify),
                    ("keys", Value::List(shared(vec![]))),
                    ("issuer", check),
                ])
            }
            "TestClaims.of" => {
                let audience = match a.get(1).map(Value::deref) {
                    None | Some(Value::Void) | Some(Value::Null) => None,
                    Some(v) => Some(text(&v)?),
                };
                claims(Value::str(&test_issuer::claims_of(&text(&arg(a, 0))?, audience.as_deref())))
            }
            "TestClaims.text" => with(a, &text(&arg(a, 1))?, ClaimValue::Text(&text(&arg(a, 2))?))?,
            "TestClaims.flag" => with(a, &text(&arg(a, 1))?, ClaimValue::Flag(matches!(arg(a, 2), Value::Bool(true))))?,
            "TestClaims.integer" => match arg(a, 2) {
                Value::Int(n) => with(a, &text(&arg(a, 1))?, ClaimValue::Integer(n))?,
                other => return dynamic(format!("TestClaims.integer of {}", other.type_name())),
            },
            "TestClaims.texts" => with(a, &text(&arg(a, 1))?, ClaimValue::Texts(&strings(&arg(a, 2))?))?,
            "TestClaims.email" => {
                let c = text(&obj_field(&arg(a, 0), "claims")?)?;
                let c = test_issuer::with_claim(&c, "email", ClaimValue::Text(&text(&arg(a, 1))?));
                claims(Value::str(&test_issuer::with_claim(&c, "email_verified", ClaimValue::Flag(matches!(arg(a, 2), Value::Bool(true))))))
            }
            "TestClaims.scopes" => with(a, "scope", ClaimValue::Text(&strings(&arg(a, 1))?.join(" ")))?,
            // `TestIssuer.start(network, clock, algorithm)`: its server reads the test's clock as the test last showed it
            "TestIssuer.start" => {
                let algorithm = match a.get(2).map(Value::deref) {
                    Some(Value::Enum(e)) => e.variant.to_string(),
                    _ => "RS256".to_string(),
                };
                if !test_issuer::signs_with(&algorithm) {
                    return Ok(failure("auth.algorithm", vec![])); // RS256 or EdDSA alone (D-2874)
                }
                let started = seconds(&crate::intrinsics::call(vm, "Clock.now", vec![arg(a, 1)])?)?;
                let reading = Arc::new(AtomicI64::new(started));
                let read = reading.clone();
                match test_issuer::start(&algorithm, Box::new(move || read.load(Ordering::SeqCst))) {
                    Ok((h, url)) => {
                        CLOCKS.with(|c| c.borrow_mut().insert(h.clone(), arg(a, 1)));
                        READINGS.with(|c| c.borrow_mut().insert(h.clone(), reading));
                        object("TestIssuer", vec![("url", Value::str(&url)), ("handle", Value::str(&h))])
                    }
                    Err(_) => failure("network.unreachable", vec![]),
                }
            }
            // `issuer.signIn(client, start, user)` and `issuer.declineSignIn(client, start)` (X-1418): the issuer plays a
            // browser through the application's client, following no redirect; each request gives the program's turn
            // up, so the application's own handlers answer meanwhile (D-1153)
            "TestIssuer.signIn" | "TestIssuer.declineSignIn" => {
                let h = handle(&arg(a, 0))?;
                let Some(issuer) = test_issuer::get(&h) else { return dynamic(format!("{name} of a stopped issuer")) };
                let now = test_now(vm, &h)?;
                if let Some(r) = READINGS.with(|c| c.borrow().get(&*h).cloned()) {
                    r.store(now, Ordering::SeqCst);
                }
                let settings = fortis_runtime::client::Settings { max_redirects: 0, ..client_settings(&arg(a, 1))? };
                let start = text(&arg(a, 2))?;
                let user = if name == "TestIssuer.signIn" { Some(text(&obj_field(&arg(a, 3), "claims")?)?.to_string()) } else { None };
                let vm: &Vm = vm;
                let got = issuer.sign_in(|method, target, headers| {
                    let _outside = crate::http::outside(vm);
                    fortis_runtime::client::request(&settings, method, target, headers, "").map(|r| (r.status, r.headers, r.body))
                }, &start, user.as_deref());
                crate::intrinsics::response(got.map(|(status, headers, body)| fortis_runtime::client::Response { status, headers, body }))
            }
            "TestIssuer.token" => {
                let h = handle(&arg(a, 0))?;
                let Some(issuer) = test_issuer::get(&h) else { return dynamic("TestIssuer.token of a stopped issuer") };
                let Some(clock) = CLOCKS.with(|c| c.borrow().get(&*h).cloned()) else { return dynamic("TestIssuer.token without its clock") };
                let now = seconds(&crate::intrinsics::call(vm, "Clock.now", vec![clock])?)?;
                let c = text(&obj_field(&arg(a, 1), "claims")?)?;
                let valid_for = match a.get(2).map(Value::deref) {
                    None | Some(Value::Void) => 3600,
                    Some(v) => seconds(&v)?,
                };
                Value::str(&issuer.token_at(&c, valid_for, now))
            }
            "TestIssuer.rotate" => {
                let Some(issuer) = test_issuer::get(&handle(&arg(a, 0))?) else { return dynamic("TestIssuer.rotate of a stopped issuer") };
                issuer.rotate();
                Value::Void
            }
            other => return dynamic(format!("{other} is not available on the VM yet")),
        })
    }
}
