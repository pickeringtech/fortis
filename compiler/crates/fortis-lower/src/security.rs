//! `fortis.security.issuers` and `fortis.security.testing` natively (Platform 8.2; design-auth 0.2, 0.6; X-1417):
//! an `Issuer` is the kit's class holding fortis-runtime's handle, through rt::issuers (the HTTP runtime); a test's
//! issuer is rt::security_testing's `TestIssuer` (a test build's runtime alone) and its claims the kit's `TestClaims`.
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::gen::{FnGen, Want};
use crate::types::{ident, name_of, rust_ty};

/// The intrinsics of these kits, by the names the IR gives them: `fortis.security.openid`'s too (X-1418).
pub fn is_security(name: &str) -> bool {
    ["Issuer.", "TestClaims.", "TestIssuer.", "OpenIdProvider."].iter().any(|p| name.starts_with(p))
        || name == "SignIn.verifiedEmail"
        || ["kit:fortis.security.issuers:", "kit:fortis.security.testing:"].iter().any(|p| name.starts_with(p))
}

fn construct(prog: &Program, ty: &Type, mut fields: Vec<String>) -> String {
    let n = name_of(ty).unwrap_or("");
    if prog.type_def(n).is_some_and(|d| crate::phantom_ty(prog, d).is_some()) {
        fields.push("__phantom: std::marker::PhantomData".into());
    }
    format!("{{ let __made: {} = {} {{ {} }}; __made }}", rust_ty(ty, prog), ident(n), fields.join(", "))
}

/// The type of the field `field` of the class `class`, without its optional layer.
fn field_ty(prog: &Program, class: &str, field: &str) -> Option<Type> {
    match &prog.type_def(class)?.kind {
        TypeKind::Class { fields } => fields.iter().find(|f| f.name == field).map(|f| match strip(&f.ty) {
            Type::Optional(i) => strip(i).clone(),
            t => t.clone(),
        }),
        _ => None,
    }
}

/// A `List[Algorithm]`'s labels, the kit enum's variant names, as a `Vec<String>`.
fn labels(g: &mut FnGen, a: &Arg) -> String {
    let element = match strip(&a.value.ty) {
        Type::Named(n) if !n.args.is_empty() => n.args[0].clone(),
        t => t.clone(),
    };
    let owner = rust_ty(&element, g.prog);
    let variants: Vec<String> = match name_of(&element).and_then(|n| g.prog.type_def(n)).map(|d| &d.kind) {
        Some(TypeKind::Enum { variants }) => variants.iter().map(|v| v.name.clone()).collect(),
        _ => vec![],
    };
    let arms: Vec<String> = variants.iter().map(|v| format!("{owner}::{} => {v:?}", ident(v))).collect();
    let list = g.expr(&a.value, Want::Any);
    format!("({list}).iter().map(|__a| match __a {{ {}, }}.to_string()).collect::<Vec<String>>()", arms.join(", "))
}

pub fn intrinsic(g: &mut FnGen, name: &str, args: &[Arg], ty: &Type, line: u32) -> String {
    let name = match name {
        "kit:fortis.security.issuers:Issuer" => "Issuer.create",
        "kit:fortis.security.testing:TestClaims" => "TestClaims.of",
        "kit:fortis.security.testing:TestIssuer" => "TestIssuer.start",
        n => n,
    };
    let any = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "()".into());
    let value = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Value)).unwrap_or_else(|| "()".into());
    let claims = |g: &mut FnGen, ty: &Type, code: String| construct(g.prog, fortis_mir::config::target(ty), vec![format!("claims: {code}")]);
    match name {
        // `Issuer.create(client, url)`: the issuer's metadata and key set, each fetched once through the client
        "Issuer.create" => {
            let (client, url) = (any(g, 0), any(g, 1));
            let made = construct(g.prog, fortis_mir::config::target(ty), vec!["handle: __handle".into()]);
            format!("rt::issuers::create(&{client}, rt::show::s(&{url})).map(|__handle| {made})")
        }
        "Issuer.url" => format!("rt::issuers::url(&({}).handle)", any(g, 0)),
        // `issuer.verifier(audience, identify, algorithms)`: an `Authenticator` whose token verifier is this issuer's
        "Issuer.verifier" => {
            let issuer = any(g, 0);
            let audience = any(g, 1);
            let identify = value(g, 2);
            let algorithms = match args.get(3) {
                Some(a) => labels(g, a),
                None => "vec![\"RS256\".to_string()]".into(),
            };
            let target = fortis_mir::config::target(ty).clone();
            let Some(check_ty) = field_ty(g.prog, "Authenticator", "issuer") else {
                return g.err_pub(line, "the library's `Authenticator` has no `issuer` field");
            };
            let check = construct(g.prog, &check_ty, vec!["handle: ({__issuer}).handle.clone()".replace("{__issuer}", &issuer), "audience: __audience.to_string()".into(), "algorithms: __labels".into()]);
            let made = construct(g.prog, &target, vec![
                "session: None".into(),
                "token: None".into(),
                format!("identify: Some(::std::boxed::Box::new({identify}))"),
                "keys: Vec::new()".into(),
                format!("issuer: Some({check})"),
            ]);
            format!("{{ let __audience: &str = rt::show::s(&{audience}); let __labels: Vec<String> = {algorithms}; rt::issuers::verifier(__audience, &__labels).map(|()| {made}) }}")
        }
        "TestClaims.of" => {
            let subject = any(g, 0);
            let text = Type::Optional(Box::new(fortis_types::types::named("String")));
            let audience = args.get(1).map(|a| g.arg(a, Some(&text))).unwrap_or_else(|| "None".into());
            claims(g, ty, format!("rt::security_testing::claims_of(rt::show::s(&{subject}), ({audience}).map(|s: &str| s))"))
        }
        "TestClaims.text" => {
            let (c, n, v) = (any(g, 0), any(g, 1), any(g, 2));
            claims(g, ty, format!("rt::security_testing::text(&({c}).claims, rt::show::s(&{n}), rt::show::s(&{v}))"))
        }
        "TestClaims.flag" => {
            let (c, n, v) = (any(g, 0), any(g, 1), value(g, 2));
            claims(g, ty, format!("rt::security_testing::flag(&({c}).claims, rt::show::s(&{n}), {v})"))
        }
        "TestClaims.integer" => {
            let (c, n, v) = (any(g, 0), any(g, 1), value(g, 2));
            claims(g, ty, format!("rt::security_testing::integer(&({c}).claims, rt::show::s(&{n}), {v} as i128)"))
        }
        "TestClaims.texts" => {
            let (c, n, v) = (any(g, 0), any(g, 1), any(g, 2));
            claims(g, ty, format!("rt::security_testing::texts(&({c}).claims, rt::show::s(&{n}), &({v})[..])"))
        }
        "TestClaims.email" => {
            let (c, address, verified) = (any(g, 0), any(g, 1), value(g, 2));
            claims(g, ty, format!("rt::security_testing::email(&({c}).claims, rt::show::s(&{address}), {verified})"))
        }
        "TestClaims.scopes" => {
            let (c, v) = (any(g, 0), any(g, 1));
            claims(g, ty, format!("rt::security_testing::scopes(&({c}).claims, &({v})[..])"))
        }
        // `TestIssuer.start(network, clock, algorithm)`: an issuer on the test's loopback network
        "TestIssuer.start" => {
            let clock = any(g, 1);
            let algorithm = match args.get(2) {
                Some(a) => {
                    let owner = rust_ty(&a.value.ty, g.prog);
                    let variants: Vec<String> = match name_of(&a.value.ty).and_then(|n| g.prog.type_def(n)).map(|d| &d.kind) {
                        Some(TypeKind::Enum { variants }) => variants.iter().map(|v| v.name.clone()).collect(),
                        _ => vec![],
                    };
                    let arms: Vec<String> = variants.iter().map(|v| format!("{owner}::{} => {v:?}", ident(v))).collect();
                    let v = g.expr(&a.value, Want::Value);
                    format!("match {v} {{ {}, }}", arms.join(", "))
                }
                None => "\"RS256\"".into(),
            };
            format!("rt::security_testing::start(&{clock}, {algorithm})")
        }
        "TestIssuer.token" => {
            let (issuer, c) = (any(g, 0), any(g, 1));
            let valid_for = match args.get(2) {
                Some(_) => format!("Some({})", value(g, 2)),
                None => "None".into(),
            };
            format!("({issuer}).token(&({c}).claims, {valid_for})")
        }
        "TestIssuer.rotate" => format!("({}).rotate()", any(g, 0)),
        // `issuer.signIn(client, start, user)` and `issuer.declineSignIn(client, start)`: a browser played through the
        // application's client (X-1418)
        "TestIssuer.signIn" => {
            let (issuer, client, start, user) = (any(g, 0), any(g, 1), any(g, 2), any(g, 3));
            format!("({issuer}).sign_in(&{client}, rt::show::s(&{start}), Some(&({user}).claims))")
        }
        "TestIssuer.declineSignIn" => {
            let (issuer, client, start) = (any(g, 0), any(g, 1), any(g, 2));
            format!("({issuer}).sign_in(&{client}, rt::show::s(&{start}), None)")
        }
        _ if name.starts_with("OpenIdProvider.") || name == "SignIn.verifiedEmail" => openid(g, name, args, ty, line),
        other => g.err_pub(line, format!("`{other}` has no native lowering yet")),
    }
}

/// The kit's redirect to an issuer: a `Page` of type `page` with no document, `location` and the binding cookie.
fn redirect_page(g: &mut FnGen, page: &Type, location: &str, cookie: &str) -> String {
    construct(g.prog, page, vec!["body: String::new()".into(), "title: None".into(), format!("location: Some({location})"), format!("cookie: {cookie}")])
}

/// `fortis.security.openid` (Platform 8.4; X-1418): an `OpenIdProvider` is the kit's class holding the handle of
/// fortis-runtime's provider, through rt::openid (the HTTP and data runtimes); a `SignIn` is the kit's class, its claims
/// the library's `Claims`.
fn openid(g: &mut FnGen, name: &str, args: &[Arg], ty: &Type, line: u32) -> String {
    let any = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "()".into());
    let text = Type::Optional(Box::new(fortis_types::types::named("String")));
    match name {
        // `OpenIdProvider.create(issuer, database, clientId, clientSecret, site, scopes, algorithms)`; an intrinsic's
        // defaults are its own, as the interpreter's are
        "OpenIdProvider.create" => {
            let (issuer, database, client_id, secret, site) = (any(g, 0), any(g, 1), any(g, 2), any(g, 3), any(g, 4));
            let scopes = match args.get(5) {
                Some(_) => format!("Some(&({})[..])", any(g, 5)),
                None => "None".into(),
            };
            let algorithms = match args.get(6) {
                Some(a) => format!("Some({})", labels(g, a)),
                None => "None".into(),
            };
            let made = construct(g.prog, fortis_mir::config::target(ty), vec!["handle: __handle".into()]);
            format!("rt::openid::create(&({issuer}).handle, &{database}, rt::show::s(&{client_id}), &{secret}, rt::show::s(&{site}), {scopes}, {algorithms}).map(|__handle| {made})")
        }
        "OpenIdProvider.createTable" => format!("{}.create_openid_flows()", any(g, 0)),
        // `provider.begin(request, returnTo, next)`: the kit's redirect to the issuer, with the binding cookie
        "OpenIdProvider.begin" => {
            let (provider, return_to) = (any(g, 0), any(g, 2));
            let next = args.get(3).map(|a| g.arg(a, Some(&text))).unwrap_or_else(|| "None".into());
            let page = fortis_mir::config::target(ty).clone();
            // the binding cookie, set every time (D-3146): `Cache-Control: no-store` with every one (D-2878)
            let made = redirect_page(g, &page, "__location", "Some(__cookie)");
            format!("rt::openid::begin(&({provider}).handle, rt::show::s(&({return_to}).value), ({next}).map(|s: &str| s)).map(|(__location, __cookie)| {made})")
        }
        // `provider.complete(request)`: the `SignIn`, or the kit's error (its reason the request's record)
        "OpenIdProvider.complete" => {
            let (provider, request) = (any(g, 0), any(g, 1));
            let sign_in = fortis_mir::config::target(ty).clone();
            let (Some(claims_ty), Some(next_ty)) = (field_ty(g.prog, "SignIn", "claims"), field_ty(g.prog, "SignIn", "next")) else {
                return g.err_pub(line, "the kit's `SignIn` has no `claims` or `next` field");
            };
            let claims = construct(g.prog, &claims_ty, vec!["payload: __done.payload".into()]);
            let next = construct(g.prog, &next_ty, vec!["value: __next".into()]);
            let made = construct(g.prog, &sign_in, vec![
                "issuer: __done.issuer".into(),
                "subject: __done.subject".into(),
                format!("claims: {claims}"),
                format!("next: __done.next.map(|__next| {next})"),
            ]);
            format!("rt::openid::complete(&({provider}).handle, &{request}).map(|__done| {made})")
        }
        "OpenIdProvider.signOut" => {
            let (provider, then) = (any(g, 0), any(g, 1));
            let page = fortis_mir::config::target(ty).clone();
            redirect_page(g, &page, &format!("rt::openid::sign_out(&({provider}).handle, rt::show::s(&({then}).value))"), "None")
        }
        "SignIn.verifiedEmail" => format!("rt::openid::verified_email(&({}).claims.payload)", any(g, 0)),
        other => g.err_pub(line, format!("`{other}` has no native lowering yet")),
    }
}
