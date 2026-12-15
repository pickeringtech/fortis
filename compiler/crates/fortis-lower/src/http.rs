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

/// What the program passes to `fortis.runtime`'s `serve` or `start` for one application: the state's type, the
/// authenticator's (an optional `Authenticator[C]`) and the clock's. The elaborated `run` and `start` of its head make
/// the only calls, so the application has one of each.
pub struct Site {
    pub state: Type,
    pub authenticator: Type,
    pub clock: Type,
}

/// The place in `Program::applications` of the application that a `serve` or `start` call made in `caller` serves,
/// given its arguments (D-2401).
pub fn served_by(prog: &Program, caller: &str, args: &[Arg]) -> usize {
    let state = args.get(5).and_then(|a| fortis_types::types::base_name(&a.value.ty));
    prog.application_for(caller, state).map_or(0, |(i, _)| i)
}

/// The arguments' types at the program's first `serve` or `start` call for the application `which` (its place in
/// `Program::applications`).
pub fn site(prog: &Program, which: usize) -> Option<Site> {
    let mut found = None;
    for f in &prog.functions {
        if let Some(b) = &f.body {
            crate::visit_block(b, &mut |e| {
                if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                    if matches!(n.as_str(), "serve" | "start") && args.len() == 10 && found.is_none() && served_by(prog, &f.name, args) == which {
                        found = Some(Site { clock: args[1].value.ty.clone(), authenticator: args[4].value.ty.clone(), state: args[5].value.ty.clone() });
                    }
                }
            });
        }
    }
    found
}

/// What the generated items of the application `which` are named after: nothing for the first, its place for another
/// (`__Http1`, `__http_serve1`; D-2401), so a program with one application is lowered as before.
pub fn suffix(which: usize) -> String {
    if which == 0 { String::new() } else { which.to_string() }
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
/// `auth:` rule's `grantedTo`, and the authenticator's `authenticate` and `authenticateScoped`, the host's
/// authentication step (X-1417); and the expressions of the rules, whose types and functions are reachable too.
pub fn roots(prog: &Program) -> (Vec<String>, Vec<&Expr>) {
    let mut fns = Vec::new();
    let mut rules = Vec::new();
    for (which, app) in prog.applications().enumerate() {
        for r in app.routes.iter().filter(|r| r.kind == "handler") {
            fns.push(r.function.clone());
            // a coerced handler's body past its coercions, and each coercion's call, which the host makes (LR 8.5)
            if r.entry() != r.function {
                fns.push(r.entry());
            }
            fns.extend(r.params.iter().filter_map(|p| p.coercion.as_ref()).map(|c| c.function.clone()));
            if let Some(e) = &r.auth {
                rules.push(e);
                fns.extend(method(prog, &rule_value(e).ty, "grantedTo"));
            }
        }
        fns.extend(app.readiness.iter().map(|(f, _)| f.clone()));
        // each job and schedule the head lists, which the host runs (Platform 5.5; X-1410)
        fns.extend(app.jobs.iter().map(|j| j.function.clone()));
        if let Some(s) = site(prog, which) {
            let inner = match strip(&s.authenticator) {
                Type::Optional(i) => (**i).clone(),
                t => t.clone(),
            };
            fns.extend(method(prog, &inner, "authenticate"));
            fns.extend(method(prog, &inner, "authenticateScoped"));
        }
    }
    (fns, rules)
}

/// The types the route table encodes or decodes: each parameter bound from the request and each endpoint's result,
/// which get the codec (6.10; Platform 4.5).
pub fn codec_roots(prog: &Program) -> Vec<Type> {
    let mut out = Vec::new();
    for (which, app) in prog.applications().enumerate() {
        if let Some(site) = site(prog, which) {
            let caller = caller(&site);
            if crate::codec::codec_able(&caller,prog,&mut vec![]) { out.push(caller); }
        }
        // a job's payload, which a queue encodes and its run decodes (X-1410)
        out.extend(app.jobs.iter().filter_map(|j| j.payload.clone()));
        for r in app.routes.iter().filter(|r| r.kind == "handler") {
            out.extend(r.params.iter().filter(|p| matches!(p.place.as_str(), "path" | "query" | "body") && fortis_mir::web::named(prog, &p.ty, "Form").is_none()).map(|p| p.ty.clone()));
            if let Some(f) = prog.function(&r.function) {
                if !fortis_mir::web::page(prog, &f.ret) { out.push(f.ret.clone()); }
            }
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
fn route_expr(r: &HttpRoute, upload: bool) -> String {
    let body_limit = r.body_bytes.map_or("None".into(), |v| format!("Some({v})"));
    let file_limit = r.file_bytes.map_or("None".into(), |v| format!("Some({v})"));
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
                // a `Queue[T]` the host mints, as it mints the context (Platform 5.5; X-1410)
                "context" | "queue" => "Context",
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
        "rt::http::Route {{ limits: rt::http::Limits {{ body_bytes: {body_limit}, timeout_ns: {timeout}, rate: {rate}, file_bytes: {file_limit} }}, page: {page}, upload: {upload}, method: {}, template: {}, segments: vec![{}], kind: rt::http::Kind::{kind}, params: vec![{}], status: {}, responses: vec![{}], failures: vec![{}], auth: {}, scopes: vec![{}] }}",
        text(&r.method),
        text(&r.template),
        segments.join(", "),
        params.join(", "),
        r.status,
        pairs(&r.responses),
        pairs(&r.failures),
        r.auth.is_some(),
        r.scopes.iter().map(|s| text(s)).collect::<Vec<_>>().join(", ")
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
fn encode(app: &HttpApp, r: &HttpRoute, ret: &Type, var: &str, prog: &Program) -> String {
    if fortis_mir::web::page(prog, ret) { return crate::web::encode(prog, ret, var, &app.name); }
    // a file answer (Platform 4.2, Downloads; X-1408)
    if fortis_mir::web::download(prog, ret) {
        return format!("rt::http::Body {{ download: Some(rt::http::Download {{ bytes: {var}.bytes.clone(), media_type: {var}.mediaType.clone(), name: {var}.name.clone() }}), ..Default::default() }}");
    }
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

/// What the heads' `files:` folders hold (X-1366), read by the command that builds the program: each application's, in
/// the order of `Program::applications`, with where its content starts in `files.bin`, which holds them one after another
/// (D-2401).
fn read_files(prog: &Program) -> Vec<(usize, &std::sync::Arc<fortis_mir::model::ReadFiles>, usize)> {
    let mut at = 0;
    let mut out = Vec::new();
    for (which, app) in prog.applications().enumerate() {
        if let Some(read) = app.files.as_ref().and_then(|f| f.local.read.as_ref()) {
            out.push((which, read, at));
            at += read.content.len();
        }
    }
    out
}

/// The content of `src/files.bin`: every application's files, one application's after another's (X-1366, D-2401).
pub fn served(prog: &Program) -> Option<std::sync::Arc<Vec<u8>>> {
    match read_files(prog).as_slice() {
        [] => None,
        [(_, read, _)] => Some(read.content.clone()),
        all => Some(std::sync::Arc::new(all.iter().flat_map(|(_, read, _)| read.content.iter().copied()).collect())),
    }
}

/// The files as the executable holds them: their content, one after another, from `src/files.bin`, held once, and each
/// application's table that says where each of its files is. The content's length is in its type, so rustc refuses any
/// other. The table's digests change with the content, so a build that keeps its executable for an unchanged `main.rs`
/// never keeps one with other files.
fn content_item(length: usize) -> String {
    format!("/// the files of the heads' `files:` (Platform 4.2; X-1366)\nstatic __FILE_CONTENT: &[u8; {length}] = include_bytes!(\"files.bin\");\n")
}

fn file_items(read: &fortis_mir::model::ReadFiles, at: usize, sfx: &str) -> String {
    let rows: String = read.files.iter().map(|(path, digest, start, length)| format!("    ({path:?}, {digest:?}, {}, {length}),\n", start + at)).collect();
    format!("static __FILES{sfx}: [(&str, &str, usize, usize); {}] = [\n{rows}];\n", read.files.len())
}

/// The generated route table and handlers of each application the program starts, and its `__http_serve` and
/// `__http_start`, which `fortis.runtime.serve` and `start` lower to (D-2401).
pub fn items(prog: &Program, names: &HashMap<String, String>, audit: &mut Audit) -> Result<String, Vec<LowerError>> {
    let mut out = String::new();
    let files = read_files(prog);
    if let Some(&(_, read, at)) = files.last() {
        out.push_str(&content_item(at + read.content.len()));
    }
    for (which, app) in prog.applications().enumerate() {
        let Some(site) = site(prog, which) else { continue };
        let table = files.iter().find(|(w, _, _)| *w == which).map(|&(_, read, at)| (read, at));
        out.push_str(&app_items(prog, app, which, site, table, names, audit)?);
    }
    Ok(out)
}

/// One application's route table and handlers (`items`).
fn app_items(prog: &Program, app: &HttpApp, which: usize, site: Site, table: Option<(&std::sync::Arc<fortis_mir::model::ReadFiles>, usize)>, names: &HashMap<String, String>, audit: &mut Audit) -> Result<String, Vec<LowerError>> {
    let sfx = suffix(which);
    let fail = |message: String| vec![LowerError { function: "application head".into(), line: 0, message }];
    let state_ty = rust_ty(&site.state, prog);
    let auth_ty = rust_ty(&site.authenticator, prog);
    let clock_ty = rust_ty(&site.clock, prog);
    // the clock `run` or `start` was given, as `rt::http::now` takes it: a head with `jobs:` takes one always (X-1410)
    let clock_optional = matches!(strip(&site.clock), Type::Optional(_));
    let clock_ref = |v: &str| if clock_optional { format!("{v}.as_ref()") } else { format!("Some(&{v})") };
    let caller_t = caller(&site);
    let caller_ty = rust_ty(&caller_t, prog);
    let identity_key = if crate::codec::codec_able(&caller_t,prog,&mut vec![]) { "let mut key = String::new(); rt::codec::Codec::enc_text(who, &mut key); key" } else { "rt::Show::show(who)" };
    let mut values: Vec<String> = Vec::new();
    let mut decode: Vec<String> = Vec::new();
    let mut decode_upload: Vec<String> = Vec::new();
    let mut call: Vec<String> = Vec::new();
    let mut granted: Vec<String> = Vec::new();
    for (ri, r) in app.routes.iter().enumerate() {
        if r.kind != "handler" {
            continue;
        }
        let f = prog.function(&r.function).ok_or_else(|| fail(format!("no function `{}` for the route {}", r.function, r.template)))?;
        // the function called: the handler, or its body past its coercions, which the host runs first (LR 8.5; Platform 4.1)
        let entry_name = r.entry();
        let entry = prog.function(&entry_name).ok_or_else(|| fail(format!("no function `{entry_name}` for the route {}", r.template)))?;
        let rust = names.get(&entry_name).cloned().ok_or_else(|| fail(format!("`{entry_name}` is not lowered")))?;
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
            // what the host gives a request, its context, logger or caller, is present in an optional parameter (D-2293)
            let (own, optional) = match strip(pt) {
                Type::Optional(inner) => (strip(inner), true),
                own => (own, false),
            };
            let given = |value: &str| if optional { format!("Some({value})") } else { value.to_string() };
            match p.place.as_str() {
                "queue" => binds.push(format!("let _ = __args.next(); let {var} = {};", given(&format!("rt::jobs::Queue::new(self.jobs.clone(), {})", p.job.unwrap_or(0))))),
                "context" => {
                    let logger = name_of(own) == Some("Logger");
                    binds.push(format!("let _ = __args.next(); let {var} = {};", given(&format!("rt::http::RequestContext::new(request_id, template){}", if logger { ".log" } else { "" }))));
                }
                "who" => binds.push(format!("let {var} = match __args.next() {{ Some(rt::http::Arg::Who(__w)) => {}, _ => return Err(rt::http::BAD_ARGUMENTS.into()) }};", given("__w"))),
                _ => {
                    let vt = rust_ty(&p.ty, prog);
                    let variant = format!("R{ri}P{pi}");
                    values.push(format!("{variant}({vt})"));
                    if fortis_mir::web::upload_form(prog, &p.ty) {
                        // an upload form from a multipart body (Platform 4.2, Uploads; X-1408)
                        let code = crate::web::decode_upload(prog, &p.ty).map_err(fail)?;
                        decode_upload.push(format!("({ri}, {pi}) => (|| {{ {code} }})().map(__HttpValue{sfx}::{variant}),"));
                    } else if fortis_mir::web::named(prog, &p.ty, "Form").is_some() {
                        let code = crate::web::decode(prog, &p.ty).map_err(fail)?;
                        decode.push(format!("({ri}, {pi}) => (|| {{ {code} }})().map(__HttpValue{sfx}::{variant}),"));
                    } else {
                    match crate::codec::shape(&p.ty, prog) {
                        Some(s) => decode.push(format!("({ri}, {pi}) => rt::http::decode_as::<{s}, {vt}>(json, &{}, lenient).map(__HttpValue{sfx}::{variant}),", crate::codec::refine(&p.ty, prog))),
                        None => decode.push(format!("({ri}, {pi}) => rt::http::decode::<{vt}>(json, &{}, lenient).map(__HttpValue{sfx}::{variant}),", crate::codec::refine(&p.ty, prog))),
                    }
                    }
                    // a parameter the request leaves out is `null`; a decoded value of an optional parameter is present
                    let wrap = matches!(strip(pt), Type::Optional(_)) && !matches!(strip(&p.ty), Type::Optional(_));
                    let present = if wrap { "Some(__v)" } else { "__v" };
                    let absent = if matches!(strip(pt), Type::Optional(_)) { "Some(rt::http::Arg::Absent) => None," } else { "" };
                    binds.push(format!(
                        "let mut {var}: {} = match __args.next() {{ Some(rt::http::Arg::Value(__HttpValue{sfx}::{variant}(__v))) => {present}, {absent} _ => return Err(rt::http::BAD_ARGUMENTS.into()) }};",
                        rust_ty(pt, prog)
                    ));
                }
            }
            match &p.coercion {
                // the decoded value of the accepted type, coerced: the coercion's failure is the binding's (LR 8.5)
                Some(c) => {
                    let wf = prog.function(&c.function).ok_or_else(|| fail(format!("no coercion `{}` for the route {}", c.function, r.template)))?;
                    let wrust = names.get(&c.function).cloned().ok_or_else(|| fail(format!("`{}` is not lowered", c.function)))?;
                    let wmode = wf.params.first().map_or(Mode::Read, |q| q.mode);
                    let call = format!("{wrust}({})", pass(pt, wmode, &var, prog));
                    let coerced = format!("__c{pi}");
                    binds.push(if wf.is_try() {
                        format!("let mut {coerced} = match {call} {{ Ok(__v) => __v, Err(__f) => return Err(rt::http::Failed::coerced({:?}, __f.code.to_string())) }};", p.name)
                    } else {
                        format!("let mut {coerced} = {call};")
                    });
                    let ep = entry.params.iter().find(|x| entry.locals[x.local as usize].name == p.name).ok_or_else(|| fail(format!("`{entry_name}` has no parameter `{}`", p.name)))?;
                    actual.push(pass(&entry.locals[ep.local as usize].ty, ep.mode, &coerced, prog));
                }
                None => actual.push(pass(pt, fp.mode, &var, prog)),
            }
        }
        let invoke = format!("{rust}({})", actual.join(", "));
        let invoke = if f.modifiers.iter().any(|m| m == "async") { format!("rt::http::run_handler({invoke})?") } else { invoke };
        let failed = if let Some(variant) = &r.fallback {
            let status = r.responses.iter().find(|(v, _)| v == variant).map_or(500, |(_, s)| *s);
            let mapped = r.failures.iter().map(|(code, _)| format!("__f.code == {code:?}")).collect::<Vec<_>>().join(" || ");
            let mapped = if mapped.is_empty() { "false".into() } else { mapped };
            format!("if {mapped} {{ Err(__f.code.to_string().into()) }} else {{ rt::records::report(&__f, \"report\"); Ok(rt::http::fallback_body({variant:?}, {status}, &__f.code, request_id)) }}")
        } else { "Err(__f.code.to_string().into())".into() };
        let result = if f.is_try() {
            format!("match {invoke} {{ Ok(__r) => Ok({}), Err(__f) => {failed} }}", encode(app, r, &f.ret, "__r", prog))
        } else {
            format!("{{ let __r = {invoke}; Ok({}) }}", encode(app, r, &f.ret, "__r", prog))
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
    // the host's authentication step, the library's `authenticateScoped(self, request: Credentials, now: Timestamp)`:
    // the caller and the scopes its credential holds, taken out of the `Authenticated` it returns (X-1417)
    let authenticate = match method(prog, &inner_auth, "authenticateScoped").and_then(|f| Some((names.get(&f).cloned()?, prog.function(&f)?))) {
        Some((af, f)) => {
            // the class of its `request`
            let request = f.params.iter().map(|p| &f.locals[p.local as usize]).find(|l| l.name == "request").map(|l| rust_ty(strip(&l.ty), prog)).ok_or_else(|| fail("`authenticateScoped` takes no `request`".into()))?;
            format!(
                "match &self.authenticator {{\n            Some(__a) => {{\n                let __request = {request} {{ headers: rt::http::credentials(credentials) }};\n                match {af}(__a, &__request, rt::http::now({clock_self})) {{ Ok(__found) => Ok((__found.caller, __found.scopes)), Err(__f) => Err(__f.code.to_string()) }}\n            }}\n            None => Err(\"auth.missing\".to_string()),\n        }}",
                clock_self = clock_ref("self.clock")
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
    // a session's caller holds no scopes (X-1417)
    let session_auth = if has_sessions && uses_sessions {
        format!("if self.session_config().is_some() {{ let json = rt::http::session_caller().ok_or_else(|| \"auth.missing\".to_string())?; return rt::codec::from_json::<{caller_ty}>(&json, &rt::codec::Refine::NONE, \"session\").map(|__who| (__who, Vec::new())).map_err(|f| f.code.to_string()); }}")
    } else { String::new() };
    let pages: Vec<String> = app.routes.iter().enumerate().filter(|(_,r)| prog.function(&r.function).is_some_and(|f| name_of(&f.ret).is_some_and(|n| matches!(n, "Page"|"Html") && prog.type_def(n).is_some_and(|t| t.module == "fortis.web.ssr")))).map(|(i,_)| i.to_string()).collect();
    let page_test = if pages.is_empty() { "false".into() } else { format!("matches!(route, {})", pages.join(" | ")) };
    let routes: Vec<String> = app.routes.iter().map(|r| route_expr(r, r.params.iter().any(|p| fortis_mir::web::upload_form(prog, &p.ty)))).collect();
    let mut out = String::new();
    out.push_str(&format!("// ---- the application head's routes and handlers (Platform 2.3, 4.1; X-923){}\n", if which == 0 { String::new() } else { format!(": {}", app.name) }));
    let body_limits = app.routes.iter().enumerate().filter_map(|(ri,r)| r.body_bytes.map(|limit| format!("{ri} => {limit},"))).collect::<Vec<_>>().join(" ");
    let page_routes = app.routes.iter().enumerate().filter(|(_,r)| prog.function(&r.function).is_some_and(|f| fortis_mir::web::page(prog, &f.ret))).map(|(ri,_)| format!("route == {ri}")).collect::<Vec<_>>().join(" || ");
    let page_routes = if page_routes.is_empty() { "false".into() } else { page_routes };
    let form_params = app.routes.iter().enumerate().flat_map(|(ri,r)| r.params.iter().enumerate().filter(|(_,p)| fortis_mir::web::named(prog, &p.ty, "Form").is_some()).map(move |(pi,_)| format!("(route == {ri} && param == {pi})"))).collect::<Vec<_>>().join(" || ");
    let form_params = if form_params.is_empty() { "false".into() } else { form_params };
    out.push_str(&format!("fn __http_routes{sfx}() -> Vec<rt::http::Route> {{\n    vec![\n        {}\n    ]\n}}\n", routes.join(",\n        ")));
    out.push_str(&format!("/// a decoded parameter, by route and parameter\npub enum __HttpValue{sfx} {{ {} }}\n", values.join(", ")));
    out.push_str(&format!("pub struct __Http{sfx} {{\n    state: {state_ty},\n    authenticator: {auth_ty},\n    #[allow(dead_code)]\n    clock: {clock_ty},\n    #[allow(dead_code)]\n    jobs: Option<std::sync::Arc<rt::jobs::Runner>>,\n}}\n"));
    let (run_job, job_specs) = job_items(prog, app, names).map_err(fail)?;
    let service_name = format!("{:?}", app.name);
    let files = match (&app.files, table) {
        (None, _) => String::new(),
        (Some(_), Some((read, at))) => {
            out.push_str(&file_items(read, at, &sfx));
            format!("\n    fn files(&self) -> Result<Option<std::sync::Arc<rt::http::FileTable>>, String> {{ rt::http::files(__FILE_CONTENT, &__FILES{sfx}).map(Some) }}")
        }
        (Some(f), None) => return Err(vec![LowerError { function: app.name.clone(), line: f.line, message: "the folder of `files:` was not read".into() }]),
    };
    out.push_str(&format!(
        "impl rt::http::Handlers for __Http{sfx} {{
    fn service_name(&self) -> &str {{ {service_name} }}{files}
    type Value = __HttpValue{sfx};
    type Identity = {caller_ty};
    fn identity_key(&self, who: &Self::Identity) -> String {{ {identity_key} }}
    fn session_config(&self) -> Option<String> {{ {session_config} }}
    fn session_now(&mut self) -> i64 {{ (rt::http::now({clock_self}).0 as i128).div_euclid(1_000_000_000) as i64 }}
    fn page_endpoint(&mut self, route: usize) -> bool {{ {page_test} }}
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<{caller_ty}, String> {{
        self.authenticate_scoped(credentials).map(|(__who, _)| __who)
    }}
    fn authenticate_scoped(&mut self, credentials: &[(String, String)]) -> Result<({caller_ty}, Vec<String>), String> {{
        {session_auth}
        {authenticate}
    }}
    fn page(&self, route: usize) -> bool {{ {page_routes} }}
    fn body_limit(&self, route: usize) -> usize {{ match route {{ {body_limits} _ => usize::MAX }} }}
    fn form(&self, route: usize, param: usize) -> bool {{ {form_params} }}
    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<__HttpValue{sfx}, rt::http::Invalid> {{
        match (route, param) {{
            {}
            _ => Err(rt::http::Invalid {{ code: \"codec.invalid\", detail: \"no such parameter\".to_string() }}),
        }}
    }}
    #[allow(unreachable_code)]
    fn decode_upload(&mut self, route: usize, param: usize, body: &rt::http::FormBody) -> Result<__HttpValue{sfx}, rt::http::Invalid> {{
        let _ = body;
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
    fn call(&mut self, route: usize, args: Vec<rt::http::Arg<__HttpValue{sfx}, {caller_ty}>>, request_id: &str, template: &str) -> Result<rt::http::Body, rt::http::Failed> {{
        // the request's own task and count of activations (LR 10.8; D-2036)
        let _request = rt::task::Serving::enter();
        let mut __args = args.into_iter();
        match route {{
            {}
            _ => Err(rt::http::BAD_ARGUMENTS.into()),
        }}
    }}
    fn ready(&mut self) -> bool {{
        true{}
    }}
    fn now_ns(&mut self) -> i128 {{
        rt::http::now_ns()
    }}
{run_job}}}
",
        decode.join("\n            "),
        decode_upload.join("\n            "),
        granted.join("\n            "),
        call.join("\n            "),
        ready.iter().map(|r| format!(" && {r}")).collect::<String>(),
        clock_self = clock_ref("self.clock")
    ));
    out.push_str(&format!("/// the jobs and schedules of the head (Platform 5.5; X-1410)\n#[allow(dead_code)]\nfn __http_jobs{sfx}() -> Vec<rt::jobs::Spec> {{\n    vec![{}]\n}}\n", job_specs.join(", ")));
    out.push_str(&format!(
        "/// `fortis.runtime.serve` (Platform 2.3)\nfn __http_serve{sfx}(listen: rt::http::Listen, port: i64, tls: Option<rt::http::Tls>, authenticator: {auth_ty}, clock: {clock_ty}, state: {state_ty}, deadline: rt::Duration, limits: rt::http::Limits, proxies: &[String], origin: &'static str) -> rt::Outcome<()> {{\n    let given = authenticator.is_some();\n    // a served application's jobs run on the clock's time (X-1410)\n    let jobs = rt::jobs::runner(__http_jobs{sfx}(), None, false);\n    let mut handlers = __Http{sfx} {{ state, authenticator, clock, jobs: jobs.clone() }};\n    rt::http::serve(&mut handlers, __http_routes{sfx}(), listen, port, tls, given, deadline, limits, proxies, jobs, origin)\n}}\n\n"
    ));
    out.push_str(&format!(
        "/// `fortis.runtime.start` (Platform 2.3; R13, X-941)\n#[allow(dead_code)]\nfn __http_start{sfx}(listen: rt::http::Listen, port: i64, tls: Option<rt::http::Tls>, authenticator: {auth_ty}, clock: {clock_ty}, state: {state_ty}, deadline: rt::Duration, limits: rt::http::Limits, proxies: &[String], origin: &'static str) -> rt::Outcome<rt::http::RunningServer> {{\n    let given = authenticator.is_some();\n    // a started application's jobs wait for its test, in job time from the clock's `now()` (X-1410)\n    let jobs = rt::jobs::runner(__http_jobs{sfx}(), Some(rt::http::now({clock_start})), true);\n    rt::http::start(__Http{sfx} {{ state, authenticator, clock, jobs: jobs.clone() }}, __http_routes{sfx}(), listen, port, tls, given, deadline, limits, proxies, jobs, origin)\n}}\n\n",
        clock_start = clock_ref("clock")
    ));
    Ok(out)
}

/// The jobs of a head (Platform 5.5; X-1410): the handlers' `run_job`, which mints each run's arguments (its payload
/// decoded from the wire text, its `TaskContext`, a `Queue` for each queue it takes) and calls the job on the state or as
/// a function; and the runner's specification of each job. A defect in a run ends the process natively, as a handler's
/// does (LR 10.8).
fn job_items(prog: &Program, app: &HttpApp, names: &HashMap<String, String>) -> Result<(String, Vec<String>), String> {
    if app.jobs.is_empty() {
        return Ok((String::new(), vec![]));
    }
    let mut arms = Vec::new();
    let mut specs = Vec::new();
    for (ji, j) in app.jobs.iter().enumerate() {
        let f = prog.function(&j.function).ok_or_else(|| format!("no function `{}` for the job {}", j.function, j.name))?;
        let rust = names.get(&j.function).cloned().ok_or_else(|| format!("`{}` is not lowered", j.function))?;
        let own: Vec<&Param> = f.params.iter().filter(|p| f.locals[p.local as usize].kind != LocalKind::SelfParam).collect();
        let mut binds = Vec::new();
        let mut actual = Vec::new();
        if j.on_state {
            actual.push(receiver(f, prog)?);
        }
        for (pi, p) in j.params.iter().enumerate() {
            let fp = own.iter().find(|x| f.locals[x.local as usize].name == p.name).ok_or_else(|| format!("`{}` has no parameter `{}`", j.function, p.name))?;
            let pt = &f.locals[fp.local as usize].ty;
            let var = format!("__j{pi}");
            match p.place.as_str() {
                "payload" => {
                    let vt = rust_ty(&p.ty, prog);
                    let decode = match crate::codec::shape(&p.ty, prog) {
                        Some(sh) => format!("rt::http::decode_as::<{sh}, {vt}>(__text, &{}, false)", crate::codec::refine(&p.ty, prog)),
                        None => format!("rt::http::decode::<{vt}>(__text, &{}, false)", crate::codec::refine(&p.ty, prog)),
                    };
                    binds.push(format!("let __text = run.payload.as_deref().unwrap_or(\"null\"); let mut {var}: {vt} = match {decode} {{ Ok(__v) => __v, Err(_) => return (Some(\"runtime.defect\".to_string()), true) }};"));
                }
                "task" => binds.push(format!("let {var} = rt::jobs::TaskContext::new(&run.id, {:?}, run.attempt);", j.name)),
                _ => binds.push(format!("let {var} = rt::jobs::Queue::new(self.jobs.clone(), {});", p.job.unwrap_or(0))),
            }
            actual.push(pass(pt, fp.mode, &var, prog));
        }
        let invoke = format!("{rust}({})", actual.join(", "));
        // an async run's future is its task, as an async handler's is; past its deadline it fails job.timeout
        let invoke = if f.modifiers.iter().any(|m| m == "async") {
            format!("match rt::http::run_handler({invoke}) {{ Ok(__r) => __r, Err(_) => return (Some(\"job.timeout\".to_string()), false) }}")
        } else {
            invoke
        };
        let result = if f.is_try() {
            format!("match {invoke} {{ Ok(_) => (None, false), Err(__f) => (Some(__f.code.to_string()), false) }}")
        } else {
            format!("{{ let _ = {invoke}; (None, false) }}")
        };
        arms.push(format!("{ji} => {{\n                {}\n                {result}\n            }}", binds.join("\n                ")));
        let opt = |v: Option<u64>| v.map_or("None".to_string(), |x| format!("Some({x})"));
        specs.push(format!(
            "rt::jobs::Spec {{ name: {:?}.to_string(), schedule: {}, attempts: {}, backoff_ns: {}, max_backoff_ns: {}, timeout_ns: {}, concurrency: {}, queue: {}, every_ns: {}, cron: {} }}",
            j.name,
            j.kind == "schedule",
            j.attempts.max(1),
            j.backoff_ns,
            j.max_backoff_ns,
            opt(j.timeout_ns),
            j.concurrency.max(1),
            j.queue,
            opt(j.every_ns),
            j.cron.as_ref().map_or("None".to_string(), |c| format!("Some({c:?}.to_string())"))
        ));
    }
    let run_job = format!(
        "    fn run_job(&mut self, job: usize, run: &rt::jobs::Run) -> (Option<String>, bool) {{\n        // the run's own task and count of activations (LR 10.8; D-2036)\n        let _run = rt::task::Serving::enter();\n        match job {{\n            {}\n            _ => (Some(rt::http::BAD_ARGUMENTS.to_string()), true),\n        }}\n    }}\n",
        arms.join("\n            ")
    );
    Ok((run_job, specs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::{int, named, optional};

    fn param(name: &str, place: &str, scalar: &str, ty: Type) -> HttpParam {
        HttpParam { name: name.into(), place: place.into(), job: None, scalar: scalar.into(), optional: false, whole: false, lenient: false, ty, coercion: None }
    }

    #[test]
    fn a_route_is_written_as_the_dispatchers_route() {
        let r = HttpRoute {
            timeout_ns: Some(5_000_000_000),
            rate: Some((10, 60_000_000_000)),
            page: true,
            body_bytes: Some(65536),
            file_bytes: None,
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
            scopes: vec![],
        };
        let e = route_expr(&r, false);
        assert!(e.contains("body_bytes: Some(65536), timeout_ns: Some(5000000000), rate: Some(rt::http::Rate { requests: 10, per_ns: 60000000000 })"), "{e}");
        assert!(e.contains("page: true"), "{e}");
        assert!(e.contains("method: \"GET\".to_string(), template: \"/orders/{id}\".to_string()"), "{e}");
        assert!(e.contains("rt::http::Segment::Param(\"id\".to_string(), rt::http::Domain::Int(Some(1), None))"), "{e}");
        assert!(e.contains("place: rt::http::Place::Path, scalar: rt::http::Scalar::Int"), "{e}");
        assert!(e.contains("place: rt::http::Place::Context"), "{e}");
        assert!(e.contains("status: 201, responses: vec![], failures: vec![(\"orders.none\".to_string(), 404)], auth: false, scopes: vec![] }"), "{e}");
        let health = HttpRoute { kind: "health".into(), params: vec![], ..r };
        assert!(route_expr(&health, false).contains("kind: rt::http::Kind::Health"));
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
        assert!(site(&prog, 0).is_none());
        assert!(roots(&prog).0.is_empty());
        assert!(codec_roots(&prog).is_empty());
        let names = HashMap::new();
        let mut audit = Audit::default();
        assert_eq!(items(&prog, &names, &mut audit).ok().as_deref(), Some(""));
    }
}
