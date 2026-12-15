//! `fortis.security.issuers` in natively lowered programs (Platform 8.2; design-auth 0.2; X-1417): fortis-runtime's
//! issuers, by the handle the kit's `Issuer` holds. Only the HTTP runtime has them: an issuer is reached through the
//! HTTP client. A failure carries its code, and the client's payload when the client refused, never a token or a key.

use fortis_runtime::issuers;

use crate::failure::{Dyn, Failure, Outcome};
use crate::http::{waiting, Client};

/// `Issuer.create(client, url)`: the handle of the issuer at `url`, its metadata and key set each fetched once through
/// the client, while the program's thread answers its started servers (X-941).
pub fn create(client: &Client, url: &str) -> Outcome<String> {
    let (settings, url) = (client.settings().clone(), url.to_string());
    waiting(move || issuers::create(&settings, &url)).map_err(|(code, payload)| {
        let mut f = Failure::new(code, "");
        for (k, v) in payload {
            f = f.with(k, Dyn::Str(v));
        }
        f
    })
}

/// The issuer's identifier, exactly as its metadata states it.
pub fn url(handle: &str) -> String {
    issuers::url(handle).unwrap_or_default()
}

/// `issuer.verifier`'s refusals: `auth.algorithm` for no algorithm or an HMAC one, `auth.audience` for a blank
/// audience.
pub fn verifier(audience: &str, algorithms: &[String]) -> Outcome<()> {
    match issuers::verifier_refusal(audience, algorithms) {
        Some(code) => Err(Failure::new(code, "")),
        None => Ok(()),
    }
}
