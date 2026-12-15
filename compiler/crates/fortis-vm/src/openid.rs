//! `fortis.security.openid` on the VM (Platform 8.4; design-auth 1.3; X-1418), as `interpreter/intrinsics.py` gives it:
//! an `OpenIdProvider` is a handle to fortis-runtime's `openid` registry, `begin` and `complete` read the request their
//! handler runs for (fortis-runtime `openid::here`, which the relay carries to this thread), and a refused sign-in is
//! one of the kit's two declared errors, its reason the request's `warn` record. Only a VM with the HTTP and data
//! runtimes has them; one built without them refuses them loudly.

use crate::machine::{dynamic, Vm, R};
use crate::value::Value;

/// The intrinsic `name` when it is one of `fortis.security.openid`'s, else None.
pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> Option<R<Value>> {
    if !(name.starts_with("OpenIdProvider.") || name == "SignIn.verifiedEmail") {
        return None;
    }
    #[cfg(all(feature = "http", feature = "data"))]
    {
        Some(host::call(vm, name, a))
    }
    #[cfg(not(all(feature = "http", feature = "data")))]
    {
        let _ = (vm, a);
        Some(dynamic(format!("{name} needs the HTTP and data runtimes: this VM was built without them")))
    }
}

#[cfg(all(feature = "http", feature = "data"))]
mod host {
    use super::*;
    use crate::intrinsics::{failure, obj_field, text};
    use crate::web::object;
    use fortis_runtime::openid::{self, Failed, Here, Provider};
    use std::sync::Arc;

    fn arg(a: &[Value], i: usize) -> Value {
        a.get(i).map(Value::deref).unwrap_or(Value::Void)
    }

    /// An optional argument's value: None for `null` or an argument the call leaves out.
    fn given(v: Value) -> Option<Value> {
        match v {
            Value::Null | Value::Void => None,
            Value::Present(inner) => Some((*inner).clone()),
            other => Some(other),
        }
    }

    fn strings(v: &Value) -> R<Vec<String>> {
        match v.deref() {
            Value::List(l) => l.borrow().iter().map(|x| text(x).map(|t| t.to_string())).collect(),
            other => dynamic(format!("expected a list, got {}", other.type_name())),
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

    fn provider(v: &Value, what: &str) -> R<Arc<Provider>> {
        let handle = text(&obj_field(v, "handle")?)?;
        openid::held(&handle).map_or_else(|| dynamic(format!("OpenIdProvider.{what} of a provider that is not held")), Ok)
    }

    fn here(what: &str) -> R<Here> {
        openid::here().map_or_else(|| dynamic(format!("OpenIdProvider.{what} outside a request's handler")), Ok)
    }

    /// The kit's redirect to an issuer: a `Page` with no document, its `Location`, and the binding cookie to set.
    fn page(location: &str, cookie: Option<String>) -> Value {
        object("Page", vec![
            ("body", Value::str("")),
            ("title", Value::Null),
            ("location", Value::str(location)),
            ("cookie", cookie.map_or(Value::Null, |c| Value::str(&c))),
        ])
    }

    pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
        Ok(match name {
            // `OpenIdProvider.create(issuer, database, clientId, clientSecret, site, scopes, algorithms)`; an
            // intrinsic's defaults are its own, as the interpreter's are
            "OpenIdProvider.create" => {
                let issuer = text(&obj_field(&arg(a, 0), "handle")?)?;
                let Value::Database(database) = arg(a, 1) else { return dynamic("OpenIdProvider.create requires a Database") };
                let client_id = text(&arg(a, 2))?;
                let Value::Secret(secret) = arg(a, 3) else { return dynamic("OpenIdProvider.create requires a Secret[String]") };
                let secret = text(&secret)?;
                let site = text(&arg(a, 4))?;
                let scopes = match given(arg(a, 5)) {
                    None => ["openid", "email", "profile"].map(String::from).to_vec(),
                    Some(v) => strings(&v)?,
                };
                let algorithms = match given(arg(a, 6)) {
                    None => vec!["RS256".to_string()],
                    Some(v) => labels(&v)?,
                };
                match openid::create_held(&issuer, database, &client_id, &secret, &site, &scopes, &algorithms) {
                    Ok(handle) => object("OpenIdProvider", vec![("handle", Value::str(&handle))]),
                    Err((code, payload)) => failure(code, payload.iter().map(|(k, v)| (*k, Value::str(v))).collect()),
                }
            }
            "OpenIdProvider.createTable" => {
                let Value::Db(db) = arg(a, 0) else { return dynamic("OpenIdProvider.createTable requires a Db") };
                db.create_openid_flows().map_or_else(crate::data::error, |_| Value::Void)
            }
            // `provider.begin(request, returnTo, next)`: the kit's redirect to the issuer, with the binding cookie
            "OpenIdProvider.begin" => {
                let here = here("begin")?;
                let p = provider(&arg(a, 0), "begin")?;
                let return_to = text(&obj_field(&arg(a, 2), "value")?)?;
                let next = match given(arg(a, 3)) {
                    None => None,
                    Some(v) => Some(text(&v)?.to_string()),
                };
                match openid::begin_here(&p, &here, &return_to, next.as_deref()) {
                    // the kit's redirect to an issuer sets the binding cookie every time (D-3146), and the dispatcher
                    // sends `Cache-Control: no-store` with every one (Platform 4.2; D-2878)
                    Ok((location, cookie)) => page(&location, Some(cookie)),
                    Err(e) => crate::data::error(e),
                }
            }
            // `provider.complete(request)`: the token request gives the program's turn up as a client's request does
            // (D-1153); a refusal writes the request's record and fails with the kit's error, its reason never in it
            "OpenIdProvider.complete" => {
                let here = here("complete")?;
                let p = provider(&arg(a, 0), "complete")?;
                let got = {
                    let _outside = crate::http::outside(vm);
                    openid::complete_here(&p, &here)
                };
                match got {
                    Ok(done) => {
                        let claims = object("Claims", vec![("payload", Value::str(&done.payload))]);
                        let next = done.next.map_or(Value::Null, |n| object("LocalPath", vec![("value", Value::str(&n))]));
                        object("SignIn", vec![("issuer", Value::str(&done.issuer)), ("subject", Value::str(&done.subject)), ("claims", claims), ("next", next)])
                    }
                    Err(Failed::Refused { code, reason }) => {
                        let context = arg(a, 1);
                        openid::refused(&reason, &text(&obj_field(&context, "id")?)?, &text(&obj_field(&context, "route")?)?);
                        failure(code, vec![])
                    }
                    Err(Failed::Data(e)) => crate::data::error(e),
                }
            }
            "OpenIdProvider.signOut" => {
                let p = provider(&arg(a, 0), "signOut")?;
                page(&openid::sign_out(&p, &text(&obj_field(&arg(a, 1), "value")?)?), None)
            }
            "SignIn.verifiedEmail" => {
                let payload = text(&obj_field(&obj_field(&arg(a, 0), "claims")?, "payload")?)?;
                openid::verified_email(&payload).map_or(Value::Null, |e| Value::str(&e))
            }
            other => return dynamic(format!("{other} is not available on the VM yet")),
        })
    }
}
