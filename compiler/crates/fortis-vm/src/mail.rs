//! The mail kit's values on the VM (`fortis.mail`; Platform 4.7; X-1419): fortis-runtime's mail.rs checks, writes and
//! submits, as natively. An `Address`, a `SmtpLogin` and a `Sent` are objects of the kit's classes; a `Mailer` and an
//! `Outbox` are objects naming what the host keeps for them (a mailer's settings, an outbox's messages), with the
//! `Clock` that dates a mailer's messages.
use crate::intrinsics::{failure, network_hosts};
use crate::machine::{Exit, Halt, Vm, R};
use crate::sync::Rc;
use crate::value::{shared, Obj, Value};
use fortis_runtime::mail::{self, Payload, Refused, Settings};
use std::sync::Mutex;

/// The settings of every mailer made so far, and the outboxes, by the index an object keeps.
static MAILERS: Mutex<Vec<Settings>> = Mutex::new(Vec::new());
static OUTBOXES: Mutex<Vec<mail::Outbox>> = Mutex::new(Vec::new());

/// Whether `name` is one of the kit's intrinsics.
pub fn handles(name: &str) -> bool {
    matches!(name, "Address.parse" | "Address.withName" | "SmtpLogin.of" | "Mailer.create" | "Mailer.withTimeout" | "Mailer.withMaxSize"
        | "Mailer.trusting" | "Mailer.send" | "Outbox.create" | "Outbox.mailer" | "Outbox.sent")
}

fn dynamic<T>(m: impl Into<String>) -> R<T> {
    Err(Exit::Halt(Halt::Dynamic(m.into())))
}

fn object(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Obj(shared(Obj::new(Rc::from(name), fields.into_iter().map(|(k, v)| (Rc::from(k), v)).collect())))
}

fn field(v: &Value, name: &str) -> R<Value> {
    match v.deref() {
        Value::Obj(o) => o.borrow().fields.iter().find(|(k, _)| &**k == name).map(|(_, v)| v.clone()).map_or_else(|| dynamic(format!("no field `{name}`")), Ok),
        other => dynamic(format!("`{name}` of {}", other.type_name())),
    }
}

fn text(v: &Value) -> R<String> {
    match v.deref() {
        Value::Str(s) | Value::Scalar(s) => Ok(s.to_string()),
        other => dynamic(format!("expected a string, got {}", other.type_name())),
    }
}

/// An optional's value, or None for null.
fn present(v: &Value) -> Option<Value> {
    match v.deref() {
        Value::Null => None,
        Value::Present(inner) => Some((*inner).clone()),
        other => Some(other),
    }
}

fn list(v: &Value) -> R<Vec<Value>> {
    match v.deref() {
        Value::List(x) | Value::Array(x) => Ok(x.borrow().clone()),
        other => dynamic(format!("expected a list, got {}", other.type_name())),
    }
}

fn index(v: &Value) -> R<usize> {
    match field(v, "id")? {
        Value::Int(n) if n >= 0 => Ok(n as usize),
        _ => dynamic("a mail handle without its index"),
    }
}

/// The kit's failure, with the message its declaration gives.
pub fn refused(r: Refused) -> Value {
    let payload = r.payload.into_iter().map(|(k, v)| (k, match v { Payload::Text(t) => Value::str(&t), Payload::Int(n) => Value::Int(n as i128) })).collect();
    let f = failure(r.code, payload);
    if let Value::Failure(f) = &f {
        f.borrow_mut().message = Rc::from(mail::message_of(r.code));
    }
    f
}

fn mailbox(v: &Value) -> R<mail::Mailbox> {
    Ok(mail::Mailbox { address: text(&field(v, "address")?)?, name: present(&field(v, "name")?).map(|n| text(&n)).transpose()? })
}

fn mailboxes(v: &Value) -> R<Vec<mail::Mailbox>> {
    list(v)?.iter().map(mailbox).collect()
}

/// A `Message`'s fields as fortis-runtime's mail.rs reads them.
fn draft(m: &Value) -> R<mail::Draft> {
    let bytes = |v: &Value| -> R<Vec<u8>> { match v.deref() { Value::Bytes(b) => Ok(b.to_vec()), other => dynamic(format!("expected bytes, got {}", other.type_name())) } };
    Ok(mail::Draft {
        sender: mailbox(&field(m, "sender")?)?,
        to: mailboxes(&field(m, "to")?)?,
        cc: mailboxes(&field(m, "cc")?)?,
        bcc: mailboxes(&field(m, "bcc")?)?,
        reply_to: present(&field(m, "replyTo")?).map(|r| mailbox(&r)).transpose()?,
        subject: text(&field(m, "subject")?)?,
        text: text(&field(m, "text")?)?,
        html: present(&field(m, "html")?).map(|h| field(&h, "content").and_then(|c| text(&c))).transpose()?,
        attachments: list(&field(m, "attachments")?)?.iter().map(|a| Ok(mail::File { name: text(&field(a, "name")?)?, content_type: text(&field(a, "contentType")?)?, content: bytes(&field(a, "content")?)? })).collect::<R<_>>()?,
        headers: list(&field(m, "headers")?)?.iter().map(|h| Ok((text(&field(h, "name")?)?, text(&field(h, "value")?)?))).collect::<R<_>>()?,
    })
}

fn mailer_value(s: Settings, clock: Value) -> Value {
    let mut all = MAILERS.lock().unwrap_or_else(|e| e.into_inner());
    all.push(s);
    object("Mailer", vec![("id", Value::Int(all.len() as i128 - 1)), ("clock", clock)])
}

fn settings(mailer: &Value) -> R<Settings> {
    let i = index(mailer)?;
    MAILERS.lock().unwrap_or_else(|e| e.into_inner()).get(i).cloned().map_or_else(|| dynamic("a mailer the host does not keep"), Ok)
}

fn outbox(v: &Value) -> R<mail::Outbox> {
    let i = index(v)?;
    OUTBOXES.lock().unwrap_or_else(|e| e.into_inner()).get(i).cloned().map_or_else(|| dynamic("an outbox the host does not keep"), Ok)
}

pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
    let arg = |i: usize| -> Value { a.get(i).cloned().unwrap_or(Value::Void) };
    Ok(match name {
        "Address.parse" => match mail::parse_address(&text(&arg(0))?) {
            Ok(address) => object("Address", vec![("address", Value::str(&address)), ("name", Value::Null)]),
            Err(r) => refused(r),
        },
        "Address.withName" => object("Address", vec![("address", field(&arg(0), "address")?), ("name", Value::str(&text(&arg(1))?))]),
        // the login's password is released for the kit's use by this call: the `secret.reveal` audit record, as `reveal`
        // writes it (Platform 8.1)
        "SmtpLogin.of" => match arg(1).deref() {
            Value::Secret(v) => {
                vm.emit(vec![("kind".into(), "audit".into()), ("event".into(), "secret.reveal".into()),
                    ("secret".into(), crate::value::display(&Value::Secret(v.clone()))), ("at".into(), vm.intrinsic_at.clone())]);
                object("SmtpLogin", vec![("user", Value::str(&text(&arg(0))?)), ("password", Value::Secret(v.clone()))])
            }
            _ => return dynamic("SmtpLogin.of of a non-secret"),
        },
        "Mailer.create" => {
            let server = arg(2);
            let loopback = match arg(0).deref() {
                Value::Cap(c) => matches!(c.state.borrow().get("loopback"), Some(Value::Bool(true))),
                _ => false,
            };
            let security = match field(&server, "security")?.deref() {
                Value::Enum(e) => mail::Security::of(&e.variant),
                _ => return dynamic("a server's security that is no variant"),
            };
            let (user, password) = match present(&field(&server, "login")?) {
                Some(login) => {
                    let password = match field(&login, "password")?.deref() {
                        Value::Secret(v) => text(&v)?,
                        _ => return dynamic("a login without its secret"),
                    };
                    (Some(text(&field(&login, "user")?)?), Some(password))
                }
                None => (None, None),
            };
            let port = match field(&server, "port")? { Value::Int(p) => p.clamp(1, 65535) as u16, _ => 587 };
            match mail::create(&text(&field(&server, "host")?)?, port, security, user, password, &text(&field(&server, "hello")?)?, loopback, network_hosts(&arg(0))?) {
                Ok(s) => mailer_value(s, arg(1)),
                Err(r) => refused(r),
            }
        }
        "Mailer.withTimeout" => {
            let ns = match arg(1) { Value::Dur(ns) => ns as i128, _ => return dynamic("withTimeout of a non-duration") };
            mailer_value(Settings { timeout_ns: ns, ..settings(&arg(0))? }, field(&arg(0), "clock")?)
        }
        "Mailer.withMaxSize" => {
            let n = match arg(1) { Value::Int(n) => n.max(0) as u64, _ => return dynamic("withMaxSize of a non-integer") };
            mailer_value(Settings { max_size: n, ..settings(&arg(0))? }, field(&arg(0), "clock")?)
        }
        "Mailer.trusting" => {
            let pem = text(&arg(1))?;
            match mail::check_trust(&pem) {
                Ok(()) => {
                    let mut s = settings(&arg(0))?;
                    s.trust.push(pem);
                    mailer_value(s, field(&arg(0), "clock")?)
                }
                Err(r) => refused(r),
            }
        }
        "Mailer.send" => {
            let s = settings(&arg(0))?;
            let d = draft(&arg(1))?;
            let now = match crate::intrinsics::call(vm, "Clock.now", vec![field(&arg(0), "clock")?])? {
                Value::Time(ns) => ns.div_euclid(1_000_000_000),
                _ => return dynamic("a clock's instant"),
            };
            // the program and a started server's handlers take turns, and a session is where the turn passes (D-1153)
            let _outside = crate::http::outside(vm);
            match mail::send(&s, &d, now) {
                Ok(_) => Value::Void,
                Err(r) => refused(r),
            }
        }
        "Outbox.create" => {
            let mut all = OUTBOXES.lock().unwrap_or_else(|e| e.into_inner());
            all.push(mail::outbox());
            object("Outbox", vec![("id", Value::Int(all.len() as i128 - 1))])
        }
        "Outbox.mailer" => mailer_value(Settings { outbox: Some(outbox(&arg(0))?), ..Settings::default() }, arg(1)),
        "Outbox.sent" => {
            let kept = mail::sent(&outbox(&arg(0))?);
            let strings = |v: &[String]| Value::List(shared(v.iter().map(|s| Value::str(s)).collect()));
            Value::List(shared(kept.iter().map(|w| object("Sent", vec![
                ("sender", Value::str(&w.sender)),
                ("recipients", strings(&w.recipients)),
                ("subject", Value::str(&w.subject)),
                ("text", Value::str(&w.text)),
                ("html", w.html.as_deref().map_or(Value::Null, Value::str)),
                ("attachments", strings(&w.attachments)),
                ("data", Value::str(&w.data)),
            ])).collect()))
        }
        _ => return dynamic(format!("unknown mail intrinsic {name}")),
    })
}
