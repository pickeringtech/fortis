//! `fortis.security.openid` in natively lowered programs (Platform 8.4; design-auth 1.3; X-1418): fortis-runtime's
//! sign-in, by the handle the kit's `OpenIdProvider` holds. `begin` and `complete` read the request their handler runs
//! for (fortis-runtime `openid::here`, which the relay activates on the program's thread); a refused sign-in is one of
//! the kit's two declared errors, its reason the request's `warn` record, never the failure's. Only a program with the
//! HTTP and data runtimes links this module.

use fortis_runtime::openid::{self, Completed, Failed, Here, Provider};
use std::sync::Arc;

use crate::failure::{Dyn, Failure, Outcome};
use crate::http::{waiting, RequestContext};

fn provider(handle: &str, what: &str) -> Arc<Provider> {
    openid::held(handle).unwrap_or_else(|| crate::dynamic_t(&format!("OpenIdProvider.{what} of a provider that is not held")))
}

fn here(what: &str) -> Here {
    openid::here().unwrap_or_else(|| crate::dynamic_t(&format!("OpenIdProvider.{what} outside a request's handler")))
}

/// `OpenIdProvider.create(issuer, database, clientId, clientSecret, site, scopes, algorithms)`: the handle of the
/// provider, or its refusal (`auth.client`, or `network.not_allowed` with the host). Nothing is sent.
pub fn create(issuer: &str, database: &crate::data::Database, client_id: &str, secret: &crate::host::Secret<String>, site: &str, scopes: Option<&[String]>, algorithms: Option<Vec<String>>) -> Outcome<String> {
    let scopes = scopes.map_or_else(|| ["openid", "email", "profile"].map(String::from).to_vec(), <[String]>::to_vec);
    let algorithms = algorithms.unwrap_or_else(|| vec!["RS256".to_string()]);
    openid::create_held(issuer, database.0.clone(), client_id, secret.expose(), site, &scopes, &algorithms).map_err(|(code, payload)| {
        let mut f = Failure::new(code, "");
        for (k, v) in payload {
            f = f.with(k, Dyn::Str(v));
        }
        f
    })
}

/// `provider.begin(request, returnTo, next)`: the issuer's authorisation URL and the binding cookie to set (D-3146).
pub fn begin(handle: &str, return_to: &str, next: Option<&str>) -> Outcome<(String, String)> {
    let here = here("begin");
    openid::begin_here(&provider(handle, "begin"), &here, return_to, next).map_err(crate::data::failure)
}

/// `provider.complete(request)`: the sign-in, or the kit's error; the token request runs while the program's thread
/// answers its started servers (X-941), and a refusal writes the request's record first.
pub fn complete(handle: &str, request: &RequestContext) -> Outcome<Completed> {
    let here = here("complete");
    let p = provider(handle, "complete");
    let trace = fortis_runtime::tracing::capture();
    let got = waiting(move || {
        let _trace = fortis_runtime::tracing::activate(trace);
        openid::complete_here(&p, &here)
    });
    got.map_err(|e| match e {
        Failed::Refused { code, reason } => {
            openid::refused(&reason, &request.id, &request.route);
            Failure::new(code, "")
        }
        Failed::Data(e) => crate::data::failure(e),
    })
}

/// `provider.signOut(then)`: where the browser goes.
pub fn sign_out(handle: &str, then: &str) -> String {
    openid::sign_out(&provider(handle, "signOut"), then)
}

/// `signIn.verifiedEmail()`.
pub fn verified_email(payload: &str) -> Option<String> {
    openid::verified_email(payload)
}
