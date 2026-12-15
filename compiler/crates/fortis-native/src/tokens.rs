//! `fortis.security`'s `Tokens` in natively lowered programs (v0.3 R19; X-926 to X-929): fortis-runtime's auth core,
//! whose signatures are ring's. Only the runtime with the `http` feature has it, which X-930 links into a program
//! that imports `fortis.http`; `fortisc build` refuses a program that calls these without that import (X-926). A
//! failure carries its code alone, never the token, the key or a claim.

use fortis_runtime::auth::{self, Claim};

use crate::failure::{Failure, Outcome};
use crate::host::Secret;
use crate::numeric::Timestamp;

fn failed(code: &'static str) -> Failure {
    Failure::new(code, "")
}

pub fn check_key(algorithm: &str, key: &Secret<String>) -> Outcome<()> {
    match auth::check_key(algorithm, key.expose()) {
        None => Ok(()),
        Some(code) => Err(failed(code)),
    }
}

pub fn verify(token: &str, algorithm: &str, key: &Secret<String>, issuer: &Option<String>, audience: &Option<String>, now: Timestamp) -> Outcome<String> {
    let seconds = (now.0 as i128).div_euclid(1_000_000_000);
    auth::verify(token, algorithm, key.expose(), issuer.as_deref(), audience.as_deref(), seconds).map_err(failed)
}

pub fn claim_text(payload: &str, name: &str) -> Option<String> {
    match auth::claim(payload, name, "text") {
        Some(Claim::Text(t)) => Some(t),
        _ => None,
    }
}

pub fn claim_integer(payload: &str, name: &str) -> Option<i64> {
    match auth::claim(payload, name, "integer") {
        Some(Claim::Integer(n)) => Some(n),
        _ => None,
    }
}

pub fn claim_flag(payload: &str, name: &str) -> Option<bool> {
    match auth::claim(payload, name, "flag") {
        Some(Claim::Flag(b)) => Some(b),
        _ => None,
    }
}

pub fn bearer(authorization: &str) -> Option<String> {
    auth::bearer(Some(authorization)).map(str::to_string)
}

pub fn same_key(presented: &str, key: &Secret<String>) -> bool {
    auth::same_key(presented, key.expose())
}

/// The strings of an array claim (X-1417).
pub fn claim_texts(payload: &str, name: &str) -> Vec<String> {
    auth::claim_texts(payload, name)
}

/// A verified payload's scopes, its `scope` and `scp` claims (X-1417).
pub fn claim_scopes(payload: &str) -> Vec<String> {
    auth::claim_scopes(payload)
}

/// A token checked against the key set of the issuer held as `issuer` (X-1417).
pub fn verify_issued(token: &str, issuer: &str, audience: &str, algorithms: &[String], now: Timestamp) -> Outcome<String> {
    let seconds = (now.0 as i128).div_euclid(1_000_000_000);
    fortis_runtime::issuers::verify_issued(token, issuer, audience, algorithms, seconds).map_err(failed)
}

/// The key set of the issuer held as `issuer` brought up to date for token (X-1417), while the program's thread
/// answers its started servers, as `Issuer.create`'s fetches do (X-941): an issuer served by the same program is
/// reached, not waited out (D-3079).
pub fn refresh_issued(token: &str, issuer: &str) -> Outcome<()> {
    let (token, issuer) = (token.to_string(), issuer.to_string());
    crate::http::waiting(move || fortis_runtime::issuers::refresh_issued(&token, &issuer)).map_err(failed)
}
