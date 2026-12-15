//! How a caller authenticates (Platform 4.4, 8.2; the owner's decision of 9 December, Q1.2): `main` builds the
//! authenticator at run time, so the document reads which of the builders the program's own code calls (its user
//! modules; a test module is not the program) and names a scheme for each. An issuer's verifier is the `bearer` scheme
//! with `bearerFormat: JWT`, as `Jwt.verifier` is, and a key given scopes (`ApiKeys.scoped`, `Bearer.scoped`) is its
//! key's scheme (design-auth 2.3.5; X-1417). `ApiKeys.header` or `ApiKeys.scoped` whose header name is not a constant
//! is `E-HTTP-006`: the document could not name the header.

use fortis_mir::model::{Callee, Const, ExprKind, Function, Program};
use fortis_validate::validate::{walk_block, Node};

use crate::write::J;

/// A scheme the program's authenticators accept, by its name in `components.securitySchemes`.
#[derive(Clone, Debug, PartialEq)]
pub enum Scheme {
    /// `Jwt.verifier` or an issuer's `verifier` (`jwt`), or `Bearer.token` or `Bearer.scoped`
    Bearer { jwt: bool },
    ApiKey(String),
    Session,
}

impl Scheme {
    pub fn name(&self) -> String {
        match self {
            Scheme::Bearer { .. } => "bearer".into(),
            Scheme::ApiKey(h) => format!("apiKey.{h}"),
            Scheme::Session => "session".into(),
        }
    }

    pub fn schema(&self) -> J {
        match self {
            Scheme::Bearer { jwt } => {
                let s = J::obj().with("type", J::str("http")).with("scheme", J::str("bearer"));
                if *jwt { s.with("bearerFormat", J::str("JWT")) } else { s }
            }
            Scheme::ApiKey(h) => J::obj().with("type", J::str("apiKey")).with("in", J::str("header")).with("name", J::str(h)),
            Scheme::Session => J::obj().with("type", J::str("apiKey")).with("in", J::str("cookie")).with("name", J::str("__Host-fortis-session")),
        }
    }
}

/// A call of `ApiKeys.header` or `ApiKeys.scoped` whose header name is not a constant: the function and the call's
/// line.
#[derive(Clone, Debug, PartialEq)]
pub struct Unnamed {
    pub function: String,
    pub module: String,
    /// the builder called, `ApiKeys.header` or `ApiKeys.scoped`
    pub builder: &'static str,
    /// its place among the function's calls of either
    pub index: usize,
    /// where the typed IR puts it, in the elaborated module
    pub line: u32,
    pub column: u32,
}

/// What the program's own code builds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub jwt: bool,
    pub bearer: bool,
    pub keys: Vec<String>,
    pub sessions: bool,
    /// an issuer's `verifier`, whose key set can be unavailable: 503 `auth.keys_unavailable` (X-1417)
    pub issuer: bool,
    pub unnamed: Vec<Unnamed>,
}

impl Found {
    /// The schemes, in the order the document lists them: `bearer`, the API keys by header name, `session`. A program
    /// that builds none gets `bearer`, the scheme the host's 401 names (`WWW-Authenticate: Bearer`). The document lists
    /// them only when an operation takes `auth:` or `scopes:`.
    pub fn schemes(&self) -> Vec<Scheme> {
        let mut out = Vec::new();
        if self.jwt || self.bearer {
            out.push(Scheme::Bearer { jwt: self.jwt && !self.bearer });
        }
        let mut keys = self.keys.clone();
        keys.sort();
        keys.dedup();
        out.extend(keys.into_iter().map(Scheme::ApiKey));
        if self.sessions {
            out.push(Scheme::Session);
        }
        if out.is_empty() {
            out.push(Scheme::Bearer { jwt: false });
        }
        out
    }
}

/// The builder a callee names, as `Type.member`: a function's qualified name (`fortis.security::method Jwt.verifier`)
/// or an intrinsic's (`Sessions.cookie`).
fn member(callee: &Callee) -> Option<&str> {
    let name = match callee {
        Callee::Func(f) => f.rsplit_once("::").map_or(f.as_str(), |(_, label)| label),
        Callee::Intrinsic(i) => i.as_str(),
        _ => return None,
    };
    Some(name.strip_prefix("method ").or_else(|| name.strip_prefix("function ")).unwrap_or(name))
}

/// The text of a constant string expression: a literal or a module constant initialised with one.
fn constant_text(prog: &Program, e: &fortis_mir::model::Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Const(Const::Str(s)) => Some(s.clone()),
        // a module constant, by its qualified name (`shop.main::keyHeader`)
        ExprKind::Global(g) => prog.consts.iter().find(|c| c.name == *g || format!("{}::{}", c.module, c.name) == *g).and_then(|c| constant_text(prog, &c.value)),
        ExprKind::Temp { value, .. } | ExprKind::Present(value) => constant_text(prog, value),
        _ => None,
    }
}

fn scan(prog: &Program, f: &Function, found: &mut Found) {
    let Some(body) = &f.body else { return };
    let mut keys = 0;
    walk_block(body, &mut |n| {
        let Node::Expr(e) = n else { return };
        let ExprKind::Call { callee, args } = &e.kind else { return };
        match member(callee) {
            Some("Jwt.verifier") => found.jwt = true,
            Some("Issuer.verifier") => {
                found.jwt = true;
                found.issuer = true;
            }
            Some("Bearer.token" | "Bearer.scoped") => found.bearer = true,
            Some("Sessions.cookie") => found.sessions = true,
            Some(builder @ ("ApiKeys.header" | "ApiKeys.scoped")) => {
                let index = keys;
                keys += 1;
                let name = args.iter().find(|a| a.param == "name").or_else(|| args.first());
                match name.and_then(|a| constant_text(prog, &a.value)) {
                    Some(h) => found.keys.push(h),
                    None => {
                        let at = e.source.first();
                        found.unnamed.push(Unnamed {
                            function: f.name.clone(),
                            module: f.module.clone(),
                            builder: if builder == "ApiKeys.scoped" { "ApiKeys.scoped" } else { "ApiKeys.header" },
                            index,
                            line: at.map_or(e.line, |p| p.line),
                            column: at.map_or(1, |p| p.column),
                        });
                    }
                }
            }
            _ => {}
        }
    });
}

/// The builders the program's own functions call.
pub fn found(prog: &Program) -> Found {
    let mut found = Found::default();
    for f in prog.functions.iter().filter(|f| fortis_mir::model::is_user_module(&f.module)) {
        scan(prog, f, &mut found);
    }
    found
}

/// The security requirement of an operation that takes `auth:` or `scopes:` (OpenAPI 3.1.1 4.8.30): one alternative per
/// scheme, each listing the endpoint's scopes (design-auth 2.3.5; X-1417). A session holds no scopes, so a route with
/// `scopes:` does not offer it, unless it is the program's only scheme.
pub fn requirement(schemes: &[Scheme], scopes: &[String]) -> J {
    let listed = J::Arr(scopes.iter().map(J::str).collect());
    let held: Vec<&Scheme> = schemes.iter().filter(|s| scopes.is_empty() || **s != Scheme::Session).collect();
    let offered: Vec<&Scheme> = if held.is_empty() { schemes.iter().collect() } else { held };
    J::Arr(offered.iter().map(|s| J::obj().with(&s.name(), listed.clone())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issuers_verifier_is_a_jwt_bearer_and_a_scoped_key_its_keys_scheme() {
        let found = Found { jwt: true, issuer: true, keys: vec!["X-Api-Key".into()], ..Found::default() };
        assert_eq!(found.schemes(), vec![Scheme::Bearer { jwt: true }, Scheme::ApiKey("X-Api-Key".into())]);
        assert_eq!(Scheme::Bearer { jwt: true }.schema().line(), "{\"type\": \"http\", \"scheme\": \"bearer\", \"bearerFormat\": \"JWT\"}");
        // `Bearer.scoped` beside an issuer's verifier: a bearer without a format, as `Bearer.token` beside `Jwt.verifier`
        let both = Found { jwt: true, bearer: true, ..Found::default() };
        assert_eq!(both.schemes(), vec![Scheme::Bearer { jwt: false }]);
    }

    #[test]
    fn every_alternative_lists_the_endpoints_scopes_and_a_session_offers_none() {
        let schemes = vec![Scheme::Bearer { jwt: true }, Scheme::ApiKey("X-Api-Key".into()), Scheme::Session];
        let scopes = vec!["orders:write".to_string()];
        assert_eq!(requirement(&schemes, &scopes).line(), "[{\"bearer\": [\"orders:write\"]}, {\"apiKey.X-Api-Key\": [\"orders:write\"]}]");
        assert_eq!(requirement(&schemes, &[]).line(), "[{\"bearer\": []}, {\"apiKey.X-Api-Key\": []}, {\"session\": []}]");
        assert_eq!(requirement(&[Scheme::Session], &scopes).line(), "[{\"session\": [\"orders:write\"]}]");
    }
}
