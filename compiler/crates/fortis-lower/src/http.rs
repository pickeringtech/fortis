//! The `application` head natively (Platform 2.3, 4.1, 4.5; v0.3 R1, R5, R10, R11, R20; X-923): the route table the
//! typed IR carries (`Program.http`) as the dispatcher's routes, and the program's `Handlers`, generated over it. They
//! decode each parameter by its Rust type through the native codec, call the endpoint (on the state, or as a
//! function) with the `RequestContext` or `Logger` it takes, encode its result or envelope, ask an `auth:` rule's
//! `grantedTo`, and run the readiness checks. `serve` runs fortis-runtime's host, whose workers relay every question
//! to the program's thread (`relay::serve_here`), as the VM's handlers do (fortis-vm/src/http.rs, the reference
//! being interpreter/http_host.py). The generated code is plain Rust over the program's own types and functions.

use std::collections::HashMap;

use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::gen::{FnGen, Want};
use crate::types::*;
use crate::{Audit, LowerError};

/// What the program passes to `fortis.runtime`'s `serve` or `start`: the state's type, the authenticator's (an
/// optional `Authenticator[C]`) and the clock's. The elaborated `run` and `start` of the head make the only calls, so
/// the program has one of each.
pub struct Site {
    pub state: Type,
    pub authenticator: Type,
    pub clock: Type,
}

/// The arguments' types at the program's first `serve` or `start` call.
pub fn site(prog: &Program) -> Option<Site> {
    let mut found = None;
    for f in &prog.functions {
        if let Some(b) = &f.body {
            crate::visit_block(b, &mut |e| {
                if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                    if matches!(n.as_str(), "serve" | "start") && args.len() == 10 && found.is_none() {
                        found = Some(Site { clock: args[1].value.ty.clone(), authenticator: args[4].value.ty.clone(), state: args[5].value.ty.clone() });
                    }
                }
            });
        }
    }
    found
}

/// An `auth:` rule's own value: the rule as written, under the injection into the aspect parameter's optional
/// `dynamic Authorisation[...]` type.
fn rule_value(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Present(x) | ExprKind::ToDynamic { value: x, .. } => rule_value(x),
        _ => e,
    }
}

/// The function implementing a method of a named type.
fn method(prog: &Program, ty: &Type, name: &str) -> Option<String> {
    let t = prog.type_def(name_of(ty)?)?;
    t.methods.iter().find(|(m, _)| m == name).map(|(_, f)| f.clone())
}

/// The caller type `C` of the authenticator's type `Authenticator[C]?`.
fn caller(site: &Site) -> Type {
    let inner = match strip(&site.authenticator) {
        Type::Optional(i) => (**i).clone(),
        t => t.clone(),
    };
    args_of(&inner).first().cloned().unwrap_or_else(fortis_types::types::void)
}

/// The functions the route table reaches beyond the program's own calls: each endpoint, each readiness check, each
/// `auth:` rule's `grantedTo`, and the authenticator's `authenticate`; and the expressions of the rules, whose types
/// and functions are reachable too.
pub fn roots(prog: &Program) -> (Vec<String>, Vec<&Expr>) {
    let Some(app) = &prog.http else { return (vec![], vec![]) };
    let mut fns = Vec::new();
    let mut rules = Vec::new();
    for r in app.routes.iter().filter(|r| r.kind == "handler") {
        fns.push(r.function.clone());
        if let Some(e) = &r.auth {
            rules.push(e);
            fns.extend(method(prog, &rule_value(e).ty, "grantedTo"));
        }
    }
    fns.extend(app.readiness.iter().map(|(f, _)| f.clone()));
    if let Some(s) = site(prog) {
        let inner = match strip(&s.authenticator) {
            Type::Optional(i) => (**i).clone(),
            t => t.clone(),
        };
        fns.extend(method(prog, &inner, "authenticate"));
    }
    (fns, rules)
}

/// The types the route table encodes or decodes: each parameter bound from the request and each endpoint's result,
/// which get the codec (6.10; Platform 4.5).
pub fn codec_roots(prog: &Program) -> Vec<Type> {
    let Some(app) = &prog.http else { return vec![] };
    let mut out = Vec::new();
    if let Some(site) = site(prog) {
        let caller = caller(&site);
        if crate::codec::codec_able(&caller,prog,&mut vec![]) { out.push(caller); }
    }
    for r in app.routes.iter().filter(|r| r.kind == "handler") {
        out.extend(r.params.iter().filter(|p| matches!(p.place.as_str(), "path" | "query" | "body") && fortis_mir::web::named(prog, &p.ty, "Form").is_none()).map(|p| p.ty.clone()));
        if let Some(f) = prog.function(&r.function) {
            if !fortis_mir::web::page(prog, &f.ret) { out.push(f.ret.clone()); }
        }
    }
    out
}

fn text(s: &str) -> String {
    format!("{s:?}.to_string()")
}

fn opt(b: Option<i128>) -> String {
    b.map_or("None".into(), |v| format!("Some({v})"))
}

/// The dispatcher's route, as a Rust expression.
fn route_expr(r: &HttpRoute) -> String {
    let body_limit = r.body_bytes.map_or("None".into(), |v| format!("Some({v})"));
    let timeout = r.timeout_ns.map_or("None".into(), |v| format!("Some({v})"));
    let rate = r.rate.map_or("None".into(), |(n,p)| format!("Some(rt::http::Rate {{ requests: {n}, per_ns: {p} }})"));
    let page = r.page;
    let segments: Vec<String> = r
        .segments
        .iter()
        .map(|s| match s {
            HttpSegment::Literal(t) => format!("rt::http::Segment::Literal({})", text(t)),
            HttpSegment::Param(n, d) => {
                let d = match d {
                    HttpDomain::Int(lo, hi) => format!("rt::http::Domain::Int({}, {})", opt(*lo), opt(*hi)),
                    HttpDomain::Bool => "rt::http::Domain::Bool".to_string(),
                    HttpDomain::Enum(vs) => format!("rt::http::Domain::Enum(vec![{}])", vs.iter().map(|v| text(v)).collect::<Vec<_>>().join(", ")),
                    HttpDomain::Str(lo, hi) => format!("rt::http::Domain::Str({}, {})", opt(*lo), opt(*hi)),
                };
                format!("rt::http::Segment::Param({}, {d})", text(n))
            }
        })
        .collect();
    let kind = match r.kind.as_str() {
        "health" => "Health",
        "ready" => "Ready",
        "metrics" => "Metrics",
        _ => "Handler",
    };
    let params: Vec<String> = r
        .params
        .iter()
        .map(|p| {
            let place = match p.place.as_str() {
                "context" => "Context",
                "who" => "Who",
                "path" => "Path",
                "query" => "Query",
                _ => "Body",
            };
            let scalar = match p.scalar.as_str() {
                "int" => "Int",
                "bool" => "Bool",
                "text" => "Text",
                "never" => "Never",
                _ => "Json",
            };
            format!(
                "rt::http::Param {{ name: {}, place: rt::http::Place::{place}, scalar: rt::http::Scalar::{scalar}, optional: {}, whole: {}, lenient: {} }}",
                text(&p.name),
                p.optional,
                p.whole,
                p.lenient
            )
        })
        .collect();
    let pairs = |v: &[(String, u16)]| v.iter().map(|(k, s)| format!("({}, {s})", text(k))).collect::<Vec<_>>().join(", ");
    format!(
        "rt::http::Route {{ limits: rt::http::Limits {{ body_bytes: {body_limit}, timeout_ns: {timeout}, rate: {rate} }}, page: {page}, method: {}, template: {}, segments: vec![{}], kind: rt::http::Kind::{kind}, params: vec![{}], status: {}, responses: vec![{}], failures: vec![{}], auth: {} }}",
        text(&r.method),
        text(&r.template),
        segments.join(", "),
        params.join(", "),
        r.status,
        pairs(&r.responses),
        pairs(&r.failures),
        r.auth.is_some()
    )
}

/// A value bound to a parameter of `mode` and type `t`, from the owned value in `var` (the form `gen` gives the
/// argument of such a parameter): moved, lent, or lent through its option (D-2).
fn pass(t: &Type, mode: Mode, var: &str, prog: &Program) -> String {
    match mode {
        Mode::Owned => var.to_string(),
        Mode::Editable => format!("&mut {var}"),
        Mode::Read => {
            if let Some(inner) = opt_read_inner(t, prog) {
                if is_string(&inner, prog) {
                    format!("{var}.as_deref()")
                } else {
                    format!("{var}.as_ref()")
                }
            } else if trivial(t, prog) {
                var.to_string()
            } else {
                format!("&{var}")
            }
        }
    }
}

/// The handler's receiver: the state, lent or exclusively lent as its `self` is.
fn receiver(f: &Function, prog: &Program) -> Result<String, String> {
    let Some(p) = f.params.first().filter(|p| f.locals[p.local as usize].kind == LocalKind::SelfParam) else {
        return Err(format!("`{}` takes no `self`", f.name));
    };
    let t = &f.locals[p.local as usize].ty;
    Ok(match p.mode {
        Mode::Read if trivial(t, prog) => "self.state".to_string(),
        Mode::Read => "&self.state".to_string(),
        Mode::Editable => "&mut self.state".to_string(),
        Mode::Owned => return Err(format!("`{}` takes the state as `owned self`, which every request shares", f.name)),
    })
}

/// The `Body` of a handler's result in `var`: empty for `Void`, an envelope's variant, or the value's wire text.
fn encode(r: &HttpRoute, ret: &Type, var: &str, prog: &Program) -> String {
    if fortis_mir::web::page(prog, ret) { return crate::web::encode(prog, ret, var, prog.http.as_ref().map(|h| h.name.as_str()).unwrap_or("")); }
    if matches!(name_of(ret), Some("Void")) || matches!(strip(ret), Type::Named(n) if n.name == "Void") {
        return "rt::http::empty()".to_string();
    }
    if !r.responses.is_empty() {
        if let Some(TypeKind::Enum { variants }) = name_of(ret).and_then(|n| prog.type_def(n)).map(|d| &d.kind) {
            let en = ident(name_of(ret).unwrap_or(""));
            let arms: Vec<String> = variants
                .iter()
                .map(|v| {
                    let vn = ident(&v.name);
                    let json = |n: &str, ft: &Type| {
                        let place = if crate::boxes_field(prog, name_of(ret).unwrap_or(""), ft) { format!("&**{}", ident(n)) } else { ident(n) };
                        // a payload holding a `Bytes`, `Bytes` itself included, is written by its shape (D-2001)
                        match crate::codec::shape(ft, prog) {
                            Some(s) => format!("rt::codec::to_json_as::<{s}, _>({place})"),
                            None => format!("rt::codec::to_json({place})"),
                        }
                    };
                    match v.fields.len() {
                        0 => format!("{en}::{vn} => rt::http::variant({:?}, None),", v.name),
                        1 => {
                            let (n, ft) = &v.fields[0];
                            format!("{en}::{vn} {{ {} }} => rt::http::variant({:?}, Some({})),", ident(n), v.name, json(n, ft))
                        }
                        _ => {
                            let binds: Vec<String> = v.fields.iter().map(|(n, _)| ident(n)).collect();
                            let parts: Vec<String> = v.fields.iter().map(|(n, ft)| format!("({n:?}, {})", json(n, ft))).collect();
                            format!("{en}::{vn} {{ {} }} => rt::http::variant({:?}, Some(rt::http::object(vec![{}]))),", binds.join(", "), v.name, parts.join(", "))
                        }
                    }
                })
                .collect();
            return format!("match &{var} {{ {} }}", arms.join(" "));
        }
    }
    match crate::codec::shape(ret, prog) {
        Some(s) => format!("rt::http::encode_as::<{s}, _>(&{var})"),
        None => format!("rt::http::encode(&{var})"),
    }
}

/// The generated route table and handlers, and `__http_serve`, which `fortis.runtime.serve` lowers to.
pub fn items(prog: &Program, names: &HashMap<String, String>, audit: &mut Audit) -> Result<String, Vec<LowerError>> {
    let Some(app) = &prog.http else { return Ok(String::new()) };
    let Some(site) = site(prog) else { return Ok(String::new()) };
    let fail = |message: String| vec![LowerError { function: "application head".into(), line: 0, message }];
    let state_ty = rust_ty(&site.state, prog);
    let auth_ty = rust_ty(&site.authenticator, prog);
    let clock_ty = rust_ty(&site.clock, prog);
    let caller_t = caller(&site);
    let caller_ty = rust_ty(&caller_t, prog);
    let identity_key = if crate::codec::codec_able(&caller_t,prog,&mut vec![]) { "let mut key = String::new(); rt::codec::Codec::enc_text(who, &mut key); key" } else { "rt::Show::show(who)" };
    let mut values: Vec<String> = Vec::new();
    let mut decode: Vec<String> = Vec::new();
    let mut call: Vec<String> = Vec::new();
    let mut granted: Vec<String> = Vec::new();
    for (ri, r) in app.routes.iter().enumerate() {
        if r.kind != "handler" {
            continue;
        }
        let f = prog.function(&r.function).ok_or_else(|| fail(format!("no function `{}` for the route {}", r.function, r.template)))?;
        let rust = names.get(&r.function).cloned().ok_or_else(|| fail(format!("`{}` is not lowered", r.function)))?;
        // the handler's own parameters, by name, after its `self`
        let own: Vec<&Param> = f.params.iter().filter(|p| f.locals[p.local as usize].kind != LocalKind::SelfParam).collect();
        let mut binds: Vec<String> = Vec::new();
        let mut actual: Vec<String> = Vec::new();
        if r.on_state {
            actual.push(receiver(f, prog).map_err(fail)?);
        }
        for (pi, p) in r.params.iter().enumerate() {
            let fp = own.iter().find(|x| f.locals[x.local as usize].name == p.name).ok_or_else(|| fail(format!("`{}` has no parameter `{}`", r.function, p.name)))?;
            let pt = &f.locals[fp.local as usize].ty;
            let var = format!("__a{pi}");
            match p.place.as_str() {
                "context" => {
                    let logger = name_of(pt) == Some("Logger");
                    binds.push(format!("let _ = __args.next(); let {var} = rt::http::RequestContext::new(request_id, template){};", if logger { ".log" } else { "" }));
                }
                "who" => binds.push(format!("let {var}: {caller_ty} = match __args.next() {{ Some(rt::http::Arg::Who(__w)) => __w, _ => return Err(rt::http::BAD_ARGUMENTS.to_string()) }};")),
                _ => {
                    let vt = rust_ty(&p.ty, prog);
                    let variant = format!("R{ri}P{pi}");
                    values.push(format!("{variant}({vt})"));
                    if fortis_mir::web::named(prog, &p.ty, "Form").is_some() {
                        let code = crate::web::decode(prog, &p.ty).map_err(fail)?;
                        decode.push(format!("({ri}, {pi}) => (|| {{ {code} }})().map(__HttpValue::{variant}),"));
                    } else {
                    match crate::codec::shape(&p.ty, prog) {
                        Some(s) => decode.push(format!("({ri}, {pi}) => rt::http::decode_as::<{s}, {vt}>(json, &{}, lenient).map(__HttpValue::{variant}),", crate::codec::refine(&p.ty, prog))),
                        None => decode.push(format!("({ri}, {pi}) => rt::http::decode::<{vt}>(json, &{}, lenient).map(__HttpValue::{variant}),", crate::codec::refine(&p.ty, prog))),
                    }
                    }
                    // a parameter the request leaves out is `null`; a decoded value of an optional parameter is present
                    let wrap = matches!(strip(pt), Type::Optional(_)) && !matches!(strip(&p.ty), Type::Optional(_));
                    let present = if wrap { "Some(__v)" } else { "__v" };
                    let absent = if matches!(strip(pt), Type::Optional(_)) { "Some(rt::http::Arg::Absent) => None," } else { "" };
                    binds.push(format!(
                        "let mut {var}: {} = match __args.next() {{ Some(rt::http::Arg::Value(__HttpValue::{variant}(__v))) => {present}, {absent} _ => return Err(rt::http::BAD_ARGUMENTS.to_string()) }};",
                        rust_ty(pt, prog)
                    ));
                }
            }
            actual.push(pass(pt, fp.mode, &var, prog));
        }
        let invoke = format!("{rust}({})", actual.join(", "));
        let invoke = if f.modifiers.iter().any(|m| m == "async") { format!("rt::http::run_handler({invoke})?") } else { invoke };
        let failed = if let Some(variant) = &r.fallback {
            let status = r.responses.iter().find(|(v, _)| v == variant).map_or(500, |(_, s)| *s);
            let mapped = r.failures.iter().map(|(code, _)| format!("__f.code == {code:?}")).collect::<Vec<_>>().join(" || ");
            let mapped = if mapped.is_empty() { "false".into() } else { mapped };
            format!("if {mapped} {{ Err(__f.code.to_string()) }} else {{ rt::records::report(&__f, \"report\"); Ok(rt::http::fallback_body({variant:?}, {status}, &__f.code, request_id)) }}")
        } else { "Err(__f.code.to_string())".into() };
        let result = if f.is_try() {
            format!("match {invoke} {{ Ok(__r) => Ok({}), Err(__f) => {failed} }}", encode(r, &f.ret, "__r", prog))
        } else {
            format!("{{ let __r = {invoke}; Ok({}) }}", encode(r, &f.ret, "__r", prog))
        };
        call.push(format!("{ri} => {{\n                {}\n                {result}\n            }}", binds.join("\n                ")));
        if let Some(e) = &r.auth {
            let rule = rule_value(e);
            let gf = method(prog, &rule.ty, "grantedTo").ok_or_else(|| fail(format!("the `auth:` rule of {} has no `grantedTo`", r.template)))?;
            let grust = names.get(&gf).cloned().ok_or_else(|| fail(format!("`{gf}` is not lowered")))?;
            let dummy = Function { name: format!("main::auth rule {ri}"), label: "auth rule".into(), module: "main".into(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
            let mut g = FnGen::new(prog, &dummy, audit, names);
            let value = g.expr(rule, Want::Value);
            if let Some(e) = g.errors.first() {
                return Err(fail(format!("the `auth:` rule of {}: {}", r.template, e.message)));
            }
            let rule_arg = if trivial(&rule.ty, prog) { "__rule" } else { "&__rule" };
            let who_arg = if trivial(&caller_t, prog) { "*who" } else { "who" };
            granted.push(format!("{ri} => {{ let __rule = {value}; {grust}({rule_arg}, {who_arg}) }}"));
        }
    }
    let mut ready: Vec<String> = Vec::new();
    for (rf, on_state) in &app.readiness {
        let f = prog.function(rf).ok_or_else(|| fail(format!("no readiness check `{rf}`")))?;
        let rust = names.get(rf).cloned().ok_or_else(|| fail(format!("`{rf}` is not lowered")))?;
        let invoke = if *on_state { format!("{rust}({})", receiver(f, prog).map_err(fail)?) } else { format!("{rust}()") };
        ready.push(if f.is_try() { format!("matches!({invoke}, Ok(true))") } else { invoke });
    }
    // the authenticator `run` was given names a request's caller (R19; X-929)
    let inner_auth = match strip(&site.authenticator) {
        Type::Optional(i) => (**i).clone(),
        t => t.clone(),
    };
    let authenticate = match method(prog, &inner_auth, "authenticate").and_then(|f| Some((names.get(&f).cloned()?, prog.function(&f)?))) {
        Some((af, f)) => {
            // `authenticate(self, request: Credentials, now: Timestamp)`: the class of its `request`
            let request = f.params.iter().map(|p| &f.locals[p.local as usize]).find(|l| l.name == "request").map(|l| rust_ty(strip(&l.ty), prog)).ok_or_else(|| fail("`authenticate` takes no `request`".into()))?;
            format!(
                "match &self.authenticator {{\n            Some(__a) => {{\n                let __request = {request} {{ headers: rt::http::credentials(credentials) }};\n                match {af}(__a, &__request, rt::http::now(self.clock.as_ref())) {{ Ok(__who) => Ok(__who), Err(__f) => Err(__f.code.to_string()) }}\n            }}\n            None => Err(\"auth.missing\".to_string()),\n        }}"
            )
        }
        None => "Err(\"auth.missing\".to_string())".to_string(),
    };
    let has_sessions = matches!(&inner_auth, Type::Named(n) if n.name == "Authenticator") && prog.type_def("Authenticator").is_some_and(|d| matches!(&d.kind, TypeKind::Class { fields } if fields.iter().any(|f| f.name == "session")));
    let session_config = if has_sessions { "self.authenticator.as_ref().and_then(|a| a.session.clone())" } else { "None" };
    let mut uses_sessions = false;
    for f in &prog.functions { if let Some(body) = &f.body { crate::visit_block(body, &mut |e| {
        if matches!(&e.kind, ExprKind::Call { callee: Callee::Intrinsic(n), .. } if n == "Sessions.cookie") { uses_sessions = true; }
    }); }}
    let session_auth = if has_sessions && uses_sessions {
        format!("if self.session_config().is_some() {{ let json = rt::http::session_caller().ok_or_else(|| \"auth.missing\".to_string())?; return rt::codec::from_json::<{caller_ty}>(&json, &rt::codec::Refine::NONE, \"session\").map_err(|f| f.code.to_string()); }}")
    } else { String::new() };
    let pages: Vec<String> = app.routes.iter().enumerate().filter(|(_,r)| prog.function(&r.function).is_some_and(|f| name_of(&f.ret).is_some_and(|n| matches!(n, "Page"|"Html") && prog.type_def(n).is_some_and(|t| t.module == "fortis.web.ssr")))).map(|(i,_)| i.to_string()).collect();
    let page_test = if pages.is_empty() { "false".into() } else { format!("matches!(route, {})", pages.join(" | ")) };
    let routes: Vec<String> = app.routes.iter().map(route_expr).collect();
    let mut out = String::new();
    out.push_str("// ---- the application head's routes and handlers (Platform 2.3, 4.1; X-923)\n");
    let body_limits = app.routes.iter().enumerate().filter_map(|(ri,r)| r.body_bytes.map(|limit| format!("{ri} => {limit},"))).collect::<Vec<_>>().join(" ");
    let page_routes = app.routes.iter().enumerate().filter(|(_,r)| prog.function(&r.function).is_some_and(|f| fortis_mir::web::page(prog, &f.ret))).map(|(ri,_)| format!("route == {ri}")).collect::<Vec<_>>().join(" || ");
    let page_routes = if page_routes.is_empty() { "false".into() } else { page_routes };
    let form_params = app.routes.iter().enumerate().flat_map(|(ri,r)| r.params.iter().enumerate().filter(|(_,p)| fortis_mir::web::named(prog, &p.ty, "Form").is_some()).map(move |(pi,_)| format!("(route == {ri} && param == {pi})"))).collect::<Vec<_>>().join(" || ");
    let form_params = if form_params.is_empty() { "false".into() } else { form_params };
    out.push_str(&format!("fn __http_routes() -> Vec<rt::http::Route> {{\n    vec![\n        {}\n    ]\n}}\n", routes.join(",\n        ")));
    out.push_str(&format!("/// a decoded parameter, by route and parameter\npub enum __HttpValue {{ {} }}\n", values.join(", ")));
    out.push_str(&format!("pub struct __Http {{\n    state: {state_ty},\n    authenticator: {auth_ty},\n    clock: {clock_ty},\n}}\n"));
    let service_name = format!("{:?}", app.name);
    out.push_str(&format!(
        "impl rt::http::Handlers for __Http {{
    fn service_name(&self) -> &str {{ {service_name} }}
    type Value = __HttpValue;
    type Identity = {caller_ty};
    fn identity_key(&self, who: &Self::Identity) -> String {{ {identity_key} }}
    fn session_config(&self) -> Option<String> {{ {session_config} }}
    fn session_now(&mut self) -> i64 {{ (rt::http::now(self.clock.as_ref()).0 as i128).div_euclid(1_000_000_000) as i64 }}
    fn page_endpoint(&mut self, route: usize) -> bool {{ {page_test} }}
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<{caller_ty}, String> {{
        {session_auth}
        {authenticate}
    }}
    fn page(&self, route: usize) -> bool {{ {page_routes} }}
    fn body_limit(&self, route: usize) -> usize {{ match route {{ {body_limits} _ => usize::MAX }} }}
    fn form(&self, route: usize, param: usize) -> bool {{ {form_params} }}
    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<__HttpValue, rt::http::Invalid> {{
        match (route, param) {{
            {}
            _ => Err(rt::http::Invalid {{ code: \"codec.invalid\", detail: \"no such parameter\".to_string() }}),
        }}
    }}
    fn granted(&mut self, route: usize, who: &{caller_ty}) -> bool {{
        match route {{
            {}
            _ => false,
        }}
    }}
    fn call(&mut self, route: usize, args: Vec<rt::http::Arg<__HttpValue, {caller_ty}>>, request_id: &str, template: &str) -> Result<rt::http::Body, String> {{
        // the request's own task and count of activations (LR 10.8; D-2036)
        let _request = rt::task::Serving::enter();
        let mut __args = args.into_iter();
        match route {{
            {}
            _ => Err(rt::http::BAD_ARGUMENTS.to_string()),
        }}
    }}
    fn ready(&mut self) -> bool {{
        true{}
    }}
    fn now_ns(&mut self) -> i128 {{
        rt::http::now_ns()
    }}
}}
",
        decode.join("\n            "),
        granted.join("\n            "),
        call.join("\n            "),
        ready.iter().map(|r| format!(" && {r}")).collect::<String>()
    ));
    out.push_str(&format!(
        "/// `fortis.runtime.serve` (Platform 2.3)\nfn __http_serve(listen: rt::http::Listen, port: i64, tls: Option<rt::http::Tls>, authenticator: {auth_ty}, clock: {clock_ty}, state: {state_ty}, deadline: rt::Duration, limits: rt::http::Limits, proxies: &[String], origin: &'static str) -> rt::Outcome<()> {{\n    let given = authenticator.is_some();\n    let mut handlers = __Http {{ state, authenticator, clock }};\n    rt::http::serve(&mut handlers, __http_routes(), listen, port, tls, given, deadline, limits, proxies, origin)\n}}\n\n"
    ));
    out.push_str(&format!(
        "/// `fortis.runtime.start` (Platform 2.3; R13, X-941)\n#[allow(dead_code)]\nfn __http_start(listen: rt::http::Listen, port: i64, tls: Option<rt::http::Tls>, authenticator: {auth_ty}, clock: {clock_ty}, state: {state_ty}, deadline: rt::Duration, limits: rt::http::Limits, proxies: &[String], origin: &'static str) -> rt::Outcome<rt::http::RunningServer> {{\n    let given = authenticator.is_some();\n    rt::http::start(__Http {{ state, authenticator, clock }}, __http_routes(), listen, port, tls, given, deadline, limits, proxies, origin)\n}}\n\n"
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::{int, named, optional};

    fn param(name: &str, place: &str, scalar: &str, ty: Type) -> HttpParam {
        HttpParam { name: name.into(), place: place.into(), scalar: scalar.into(), optional: false, whole: false, lenient: false, ty }
    }

    #[test]
    fn a_route_is_written_as_the_dispatchers_route() {
        let r = HttpRoute {
            timeout_ns: Some(5_000_000_000),
            rate: Some((10, 60_000_000_000)),
            page: true,
            body_bytes: Some(65536),
            method: "GET".into(),
            template: "/orders/{id}".into(),
            kind: "handler".into(),
            function: "main::method Book.order".into(),
            on_state: true,
            segments: vec![HttpSegment::Literal("orders".into()), HttpSegment::Param("id".into(), HttpDomain::Int(Some(1), None))],
            params: vec![param("id", "path", "int", int()), param("request", "context", "json", named("RequestContext"))],
            status: 201,
            responses: vec![],
            fallback: None,
            failures: vec![("orders.none".into(), 404)],
            auth: None,
        };
        let e = route_expr(&r);
        assert!(e.contains("body_bytes: Some(65536), timeout_ns: Some(5000000000), rate: Some(rt::http::Rate { requests: 10, per_ns: 60000000000 })"), "{e}");
        assert!(e.contains("page: true"), "{e}");
        assert!(e.contains("method: \"GET\".to_string(), template: \"/orders/{id}\".to_string()"), "{e}");
        assert!(e.contains("rt::http::Segment::Param(\"id\".to_string(), rt::http::Domain::Int(Some(1), None))"), "{e}");
        assert!(e.contains("place: rt::http::Place::Path, scalar: rt::http::Scalar::Int"), "{e}");
        assert!(e.contains("place: rt::http::Place::Context"), "{e}");
        assert!(e.contains("status: 201, responses: vec![], failures: vec![(\"orders.none\".to_string(), 404)], auth: false }"), "{e}");
        let health = HttpRoute { kind: "health".into(), params: vec![], ..r };
        assert!(route_expr(&health).contains("kind: rt::http::Kind::Health"));
    }

    #[test]
    fn a_value_is_passed_as_its_parameter_takes_it() {
        let prog = Program::default();
        assert_eq!(pass(&int(), Mode::Read, "__a0", &prog), "__a0", "a trivial value is copied");
        assert_eq!(pass(&named("String"), Mode::Read, "__a0", &prog), "&__a0", "text is lent");
        assert_eq!(pass(&optional(named("String")), Mode::Read, "__a0", &prog), "__a0.as_deref()", "an optional text is lent through its option");
        assert_eq!(pass(&named("String"), Mode::Owned, "__a0", &prog), "__a0");
        assert_eq!(pass(&named("String"), Mode::Editable, "__a0", &prog), "&mut __a0");
    }

    #[test]
    fn a_program_without_a_head_has_no_handlers() {
        let prog = Program::default();
        assert!(site(&prog).is_none());
        assert!(roots(&prog).0.is_empty());
        assert!(codec_roots(&prog).is_empty());
        let names = HashMap::new();
        let mut audit = Audit::default();
        assert_eq!(items(&prog, &names, &mut audit).ok().as_deref(), Some(""));
    }
}
