//! The mail kit in native code (`fortis.mail`; Platform 4.7; X-1419): fortis-runtime's mail.rs checks, writes and
//! submits, as on the VM. A `Mailer` keeps fortis-runtime's settings and the `Clock` that dates its messages; an
//! `Outbox` is what the host keeps for it. The kit's classes with fields (`Address`, `Message`, `Sent`, ...) are the
//! program's own structs, which the lowering reads and builds around these calls.
use crate::failure::{Dyn, Failure, Outcome};
use crate::host::{Clock, Network, Secret};
use crate::numeric::Duration;
use crate::show::Show;
pub use fortis_runtime::mail::{Draft, File, Mailbox, Written};
use fortis_runtime::mail::{self, Payload, Refused, Settings};

/// The kit's failure, with the message its declaration gives.
fn refused(r: Refused) -> Failure {
    let mut f = Failure::new(r.code, "").message(mail::message_of(r.code));
    for (k, v) in r.payload {
        f = f.with(k, match v { Payload::Text(t) => Dyn::Str(t), Payload::Int(n) => Dyn::Int(n as i128) });
    }
    f
}

/// `Address.parse(text)`: the address's text, or `mail.bad_address`.
pub fn parse_address(text: &str) -> Outcome<String> {
    mail::parse_address(text).map_err(refused)
}

/// A mailbox of a message's address.
pub fn mailbox(address: &str, name: &Option<String>) -> Mailbox {
    Mailbox { address: address.to_string(), name: name.clone() }
}

/// `SmtpLogin.of(user, password, access)`: the `secret.reveal` audit record for this call, as `reveal` writes it
/// (Platform 8.1); the password stays a `Secret` inside the kit.
pub fn login_released(password: &Secret<String>, function: &str, line: u32) -> Secret<String> {
    crate::records::secret_reveal(&password.show(), function, line);
    password.clone()
}

#[derive(Clone, Debug)]
pub struct Mailer {
    settings: Settings,
    clock: Clock,
}

// a mailer is equal to a copy of itself: the same server, limits, clock and outbox
impl PartialEq for Mailer {
    fn eq(&self, other: &Mailer) -> bool {
        let (a, b) = (&self.settings, &other.settings);
        let outbox = match (&a.outbox, &b.outbox) { (Some(x), Some(y)) => std::sync::Arc::ptr_eq(x, y), (None, None) => true, _ => false };
        outbox && self.clock == other.clock && (&a.host, a.port, a.security, &a.user, &a.hello, a.loopback, &a.hosts, a.timeout_ns, a.max_size, &a.trust)
            == (&b.host, b.port, b.security, &b.user, &b.hello, b.loopback, &b.hosts, b.timeout_ns, b.max_size, &b.trust)
    }
}

// the kit declares no fields of `Mailer`, so it shows as the interpreter shows a class without fields
impl Show for Mailer {
    fn show(&self) -> String {
        "Mailer()".to_string()
    }
}

impl Mailer {
    /// `Mailer.create(network, clock, server)`: the server's fields, its security by its variant's name and its login;
    /// a test's `Network` reaches loopback only, and one `allowHosts` narrowed its hosts only, as a client's does.
    #[allow(clippy::too_many_arguments)]
    pub fn create(network: &Network, clock: &Clock, host: &str, port: i64, security: &str, login: Option<(String, Secret<String>)>, hello: &str) -> Outcome<Mailer> {
        let (user, password) = match login {
            Some((u, p)) => (Some(u), Some(p.expose().clone())),
            None => (None, None),
        };
        let settings = mail::create(host, port.clamp(1, 65535) as u16, mail::Security::of(security), user, password, hello, network.is_loopback(), network.hosts()).map_err(refused)?;
        Ok(Mailer { settings, clock: *clock })
    }

    pub fn with_timeout(&self, timeout: Duration) -> Mailer {
        Mailer { settings: Settings { timeout_ns: timeout.0 as i128, ..self.settings.clone() }, clock: self.clock }
    }

    pub fn with_max_size(&self, bytes: i64) -> Mailer {
        Mailer { settings: Settings { max_size: bytes.max(0) as u64, ..self.settings.clone() }, clock: self.clock }
    }

    /// This mailer, also trusting the authorities in `pem`; `mail.bad_settings` when it holds none or one that does not
    /// parse.
    pub fn trusting(&self, pem: &str) -> Outcome<Mailer> {
        mail::check_trust(pem).map_err(refused)?;
        let mut settings = self.settings.clone();
        settings.trust.push(pem.to_string());
        Ok(Mailer { settings, clock: self.clock })
    }

    /// Checks and writes the message, then keeps it in the outbox or submits it, while the program's thread answers
    /// its started servers (X-941).
    pub fn send(&self, draft: Draft) -> Outcome<()> {
        let now = self.clock.now().0.div_euclid(1_000_000_000);
        let settings = self.settings.clone();
        let trace = fortis_runtime::tracing::capture();
        crate::http::waiting(move || {
            let _trace = fortis_runtime::tracing::activate(trace);
            mail::send(&settings, &draft, now).map(|_| ())
        }).map_err(refused)
    }
}

/// `fortis.mail`'s `Outbox`: what the host keeps for it.
#[derive(Clone, Debug)]
pub struct Outbox(mail::Outbox);

impl PartialEq for Outbox {
    fn eq(&self, other: &Outbox) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Show for Outbox {
    fn show(&self) -> String {
        "Outbox()".to_string()
    }
}

impl Outbox {
    pub fn create() -> Outbox {
        Outbox(mail::outbox())
    }

    /// A mailer whose messages this outbox keeps, dated by `clock`.
    pub fn mailer(&self, clock: &Clock) -> Mailer {
        Mailer { settings: Settings { outbox: Some(self.0.clone()), ..Settings::default() }, clock: *clock }
    }

    /// What its mailers have sent so far, in order.
    pub fn sent(&self) -> Vec<Written> {
        mail::sent(&self.0)
    }
}
