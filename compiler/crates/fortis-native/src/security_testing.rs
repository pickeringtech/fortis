//! `fortis.security.testing` in natively lowered tests (LR 14; design-auth 0.6; X-1417): fortis-runtime's local issuer,
//! which only a test build links (`fortisc native --tests`; the `testing` feature), never a program's.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use fortis_runtime::client;
use fortis_runtime::test_issuer::{self, ClaimValue};

use crate::failure::{Failure, Outcome};
use crate::host::Clock;
use crate::numeric::Duration;
use crate::show::Show;

/// A running local issuer: its URL, the handle of fortis-runtime's issuer, the test's clock its tokens' `iat` and `exp`
/// come from, and what its server reads as that clock (X-1418). Dropping it stops the issuer.
pub struct TestIssuer {
    pub url: String,
    pub handle: String,
    clock: Clock,
    reading: Arc<AtomicI64>,
}

impl Drop for TestIssuer {
    fn drop(&mut self) {
        test_issuer::stop(&self.handle);
    }
}

// the kit shows its URL alone, as the interpreter shows it
impl Show for TestIssuer {
    fn show(&self) -> String {
        format!("TestIssuer(url: {})", self.url)
    }
}

fn seconds(ns: i64) -> i64 {
    (ns as i128).div_euclid(1_000_000_000) as i64
}

/// `TestIssuer.start(network, clock, algorithm)`: an issuer on the test's loopback network; `network.unreachable`
/// when it cannot listen.
pub fn start(clock: &Clock, algorithm: &str) -> Outcome<TestIssuer> {
    if !test_issuer::signs_with(algorithm) {
        return Err(Failure::new("auth.algorithm", "")); // RS256 or EdDSA alone (D-2874)
    }
    // the server answers on threads of its own, which cannot read the test's clock: it reads the clock as the test
    // last showed it, when the issuer started and whenever the test plays a browser through it (X-1418)
    let reading = Arc::new(AtomicI64::new(seconds(clock.now().0)));
    let read = reading.clone();
    match test_issuer::start(algorithm, Box::new(move || read.load(Ordering::SeqCst))) {
        Ok((handle, url)) => Ok(TestIssuer { url, handle, clock: *clock, reading }),
        Err(_) => Err(Failure::new("network.unreachable", "")),
    }
}

impl TestIssuer {
    /// A token for `claims`, signed with the current key, valid for `valid_for` (an hour when not given).
    pub fn token(&self, claims: &str, valid_for: Option<Duration>) -> String {
        let life = valid_for.map_or(3600, |d| seconds(d.0));
        match test_issuer::get(&self.handle) {
            Some(issuer) => issuer.token_at(claims, life, seconds(self.clock.now().0)),
            None => String::new(),
        }
    }

    /// `signIn(client, start, user)` (`user` the claims' JSON) and `declineSignIn(client, start)` (None): the issuer
    /// plays a browser through the application's client, following no redirect, while the program's thread answers its
    /// started servers (X-941); the application's last response, or the client's failure.
    pub fn sign_in(&self, client: &crate::http::Client, start: &str, user: Option<&str>) -> Outcome<crate::http::Response> {
        let Some(issuer) = test_issuer::get(&self.handle) else { return crate::dynamic_t("TestIssuer.signIn of a stopped issuer") };
        self.reading.store(seconds(self.clock.now().0), Ordering::SeqCst);
        let settings = client::Settings { max_redirects: 0, ..client.settings().clone() };
        let got = issuer.sign_in(|method, target, headers| {
            let (settings, method, target, headers) = (settings.clone(), method.to_string(), target.to_string(), headers.to_vec());
            let trace = fortis_runtime::tracing::capture();
            crate::http::waiting(move || {
                let _trace = fortis_runtime::tracing::activate(trace);
                client::request(&settings, &method, &target, &headers, "")
            }).map(|r| (r.status, r.headers, r.body))
        }, start, user);
        let (status, headers, body) = got.map_err(crate::http::refused)?;
        Ok(crate::http::Response { status: status as i64, headers: headers.into_iter().map(|(name, value)| crate::http::Header { name, value }).collect(), body })
    }

    /// Signs with the next key from now on; the earlier key stays published.
    pub fn rotate(&self) {
        if let Some(issuer) = test_issuer::get(&self.handle) {
            issuer.rotate();
        }
    }
}

pub fn claims_of(subject: &str, audience: Option<&str>) -> String {
    test_issuer::claims_of(subject, audience)
}

pub fn text(claims: &str, name: &str, value: &str) -> String {
    test_issuer::with_claim(claims, name, ClaimValue::Text(value))
}

pub fn flag(claims: &str, name: &str, value: bool) -> String {
    test_issuer::with_claim(claims, name, ClaimValue::Flag(value))
}

pub fn integer(claims: &str, name: &str, value: i128) -> String {
    test_issuer::with_claim(claims, name, ClaimValue::Integer(value))
}

pub fn texts(claims: &str, name: &str, values: &[String]) -> String {
    test_issuer::with_claim(claims, name, ClaimValue::Texts(values))
}

pub fn email(claims: &str, address: &str, verified: bool) -> String {
    let c = test_issuer::with_claim(claims, "email", ClaimValue::Text(address));
    test_issuer::with_claim(&c, "email_verified", ClaimValue::Flag(verified))
}

pub fn scopes(claims: &str, values: &[String]) -> String {
    test_issuer::with_claim(claims, "scope", ClaimValue::Text(&values.join(" ")))
}
