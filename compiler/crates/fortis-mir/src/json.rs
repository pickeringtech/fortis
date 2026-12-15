//! The JSON form of the typed IR: lossless in both directions, so a validator fixture can be a stored program and a
//! corruption an edit of it. Every node is an object whose `k` names its kind.

use std::collections::BTreeMap;

use fortis_diag::Json;
use fortis_types::types::{FailureSet, NamedT, Type};

use crate::model::*;

type R<T> = Result<T, String>;

fn obj(kind: &str, mut fields: Vec<(&str, Json)>) -> Json {
    fields.push(("k", Json::str(kind)));
    Json::obj(fields)
}
fn arr<T, F: Fn(&T) -> Json>(xs: &[T], f: F) -> Json {
    Json::Arr(xs.iter().map(f).collect())
}
fn opt<T, F: Fn(&T) -> Json>(x: &Option<T>, f: F) -> Json {
    x.as_ref().map_or(Json::Null, f)
}
fn int(n: impl Into<i64>) -> Json {
    Json::Int(n.into())
}
fn s(x: &str) -> Json {
    Json::str(x)
}
fn strs(xs: &[String]) -> Json {
    Json::strs(xs.iter().cloned())
}

fn get<'j>(j: &'j Json, key: &str) -> R<&'j Json> {
    j.get(key).ok_or_else(|| format!("missing `{key}` in {}", short(j)))
}
fn short(j: &Json) -> String {
    let t = j.to_line();
    if t.len() > 120 {
        format!("{}…", &t[..t.char_indices().take_while(|(i, _)| *i < 120).last().map_or(0, |(i, c)| i + c.len_utf8())])
    } else {
        t
    }
}
fn kind(j: &Json) -> R<&str> {
    get(j, "k")?.as_str().ok_or_else(|| "`k` is not a string".to_string())
}
fn gs(j: &Json, key: &str) -> R<String> {
    get(j, key)?.as_str().map(|x| x.to_string()).ok_or_else(|| format!("`{key}` is not a string"))
}
fn gi(j: &Json, key: &str) -> R<i64> {
    get(j, key)?.as_i64().ok_or_else(|| format!("`{key}` is not an integer"))
}
fn gb(j: &Json, key: &str) -> R<bool> {
    get(j, key)?.as_bool().ok_or_else(|| format!("`{key}` is not a boolean"))
}
fn ga<'j>(j: &'j Json, key: &str) -> R<&'j Vec<Json>> {
    get(j, key)?.as_arr().ok_or_else(|| format!("`{key}` is not an array"))
}
fn gstrs(j: &Json, key: &str) -> R<Vec<String>> {
    ga(j, key)?.iter().map(|x| x.as_str().map(|s| s.to_string()).ok_or_else(|| format!("`{key}` holds a non-string"))).collect()
}
fn gopt<T, F: Fn(&Json) -> R<T>>(j: &Json, key: &str, f: F) -> R<Option<T>> {
    match j.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(x) => f(x).map(Some),
    }
}
fn gvec<T, F: Fn(&Json) -> R<T>>(j: &Json, key: &str, f: F) -> R<Vec<T>> {
    ga(j, key)?.iter().map(f).collect()
}
fn u32_of(j: &Json, key: &str) -> R<u32> {
    let n = gi(j, key)?;
    u32::try_from(n).map_err(|_| format!("`{key}` = {n} is out of range"))
}

// ---- types ---------------------------------------------------------------------------------------------------

fn failure_set_json(fs: &FailureSet) -> Json {
    Json::obj(vec![("identities", Json::strs(fs.identities.iter().cloned())), ("open", Json::Bool(fs.open))])
}
fn de_failure_set(j: &Json) -> R<FailureSet> {
    Ok(FailureSet { identities: gstrs(j, "identities")?.into_iter().collect(), open: gb(j, "open")? })
}

pub fn ty(t: &Type) -> Json {
    match t {
        Type::Named(n) => {
            let mut fields = vec![("name", s(&n.name)), ("args", arr(&n.args, ty)), ("package", s(&n.package))];
            if !n.origin.is_empty() {
                fields.push(("origin", s(&n.origin)));
            }
            if let Some(fs) = &n.failures { fields.push(("failures", failure_set_json(fs))); }
            obj("named", fields)
        }
        Type::Refined { base, lo, hi, kind: k } => obj(
            "refined",
            vec![
                ("base", ty(&Type::Named(base.clone()))),
                ("lo", opt(lo, |v| s(&v.to_string()))),
                ("hi", opt(hi, |v| s(&v.to_string()))),
                ("kind", s(k)),
            ],
        ),
        Type::Optional(i) => obj("optional", vec![("inner", ty(i))]),
        Type::Tuple(ts) => obj("tuple", vec![("items", arr(ts, ty))]),
        Type::Record(fs) => obj("record", vec![("fields", Json::Arr(fs.iter().map(|(n, t)| Json::Arr(vec![s(n), ty(t)])).collect()))]),
        Type::Fn { deferred: _, failures, capture_origins, param_modes, params, ret, kind: k, modifiers, origin, dynamic, identity } => obj(
            "fn",
            vec![
                ("failures", opt(failures, failure_set_json)),
                ("params", arr(params, ty)),
                ("param_modes", strs(param_modes)),
                ("ret", ty(ret)),
                ("kind", s(k)),
                ("modifiers", strs(modifiers)),
                ("origin", s(origin)),
                ("dynamic", Json::Bool(*dynamic)),
                ("identity", s(identity)),
                ("capture_origins", Json::Arr(capture_origins.iter().map(|(o, m)| Json::Arr(vec![s(o), s(m)])).collect())),
            ],
        ),
        Type::Loan { inner, mode, origin } => obj("loan", vec![("inner", ty(inner)), ("mode", s(mode)), ("origin", s(origin))]),
        Type::Dynamic(n) => obj("dynamic", vec![("iface", ty(&Type::Named(n.clone())))]),
        Type::TypeParam(p) => obj("param", vec![("name", s(p))]),
        Type::Unknown(w) => obj("unknown", vec![("why", s(w))]),
    }
}

fn named_of(j: &Json) -> R<NamedT> {
    match de_ty(j)? {
        Type::Named(n) => Ok(n),
        other => Err(format!("expected a named type, got {}", other.show())),
    }
}

pub fn de_ty(j: &Json) -> R<Type> {
    let big = |key: &str| -> R<Option<fortis_types::types::Int>> {
        gopt(j, key, |v| v.as_str().ok_or("bound is not a string".to_string())?.parse::<fortis_types::types::Int>().map_err(|e| e.to_string()))
    };
    Ok(match kind(j)? {
        "named" => Type::Named(NamedT { deferred: None, failures: gopt(j, "failures", de_failure_set)?,
            name: gs(j, "name")?,
            args: gvec(j, "args", de_ty)?,
            package: gs(j, "package")?,
            origin: j.get("origin").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        }),
        "refined" => Type::Refined { base: named_of(get(j, "base")?)?, lo: big("lo")?, hi: big("hi")?, kind: gs(j, "kind")? },
        "optional" => Type::Optional(Box::new(de_ty(get(j, "inner")?)?)),
        "tuple" => Type::Tuple(gvec(j, "items", de_ty)?),
        "record" => Type::Record(gvec(j, "fields", |p| {
            let a = p.as_arr().ok_or("record field is not a pair")?;
            Ok((a.first().and_then(|x| x.as_str()).ok_or("record field name")?.to_string(), de_ty(a.get(1).ok_or("record field type")?)?))
        })?),
        "fn" => Type::Fn { deferred: Default::default(), failures: gopt(j, "failures", de_failure_set)?,
            capture_origins: if j.get("capture_origins").is_some() { gvec(j, "capture_origins", |p| {
                let a = p.as_arr().ok_or("capture origin is not a pair")?;
                Ok((a.first().and_then(|x| x.as_str()).ok_or("capture place")?.to_string(), a.get(1).and_then(|x| x.as_str()).ok_or("capture mode")?.to_string()))
            })? } else { vec![] },
            param_modes: if j.get("param_modes").is_some() { gstrs(j, "param_modes")? } else { vec![String::new(); gvec(j, "params", de_ty)?.len()] },
            params: gvec(j, "params", de_ty)?,
            ret: Box::new(de_ty(get(j, "ret")?)?),
            kind: gs(j, "kind")?,
            modifiers: gstrs(j, "modifiers")?,
            origin: gs(j, "origin")?,
            dynamic: j.get("dynamic").and_then(|v| v.as_bool()).unwrap_or(false),
            identity: j.get("identity").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        },
        "loan" => Type::Loan { inner: Box::new(de_ty(get(j, "inner")?)?), mode: gs(j, "mode")?, origin: gs(j, "origin")? },
        "dynamic" => Type::Dynamic(named_of(get(j, "iface")?)?),
        "param" => Type::TypeParam(gs(j, "name")?),
        "unknown" => Type::Unknown(gs(j, "why")?),
        k => return Err(format!("unknown type kind `{k}`")),
    })
}

// ---- program -------------------------------------------------------------------------------------------------

pub fn program(p: &Program) -> Json {
    let mut j = program_fields(p);
    // pending `implement` blocks appear only while a module waits for its package (an assembled program has none)
    if !p.impls.is_empty() {
        j.push(("impls", arr(&p.impls, impl_def)));
    }
    // the schemas an `application` head lists (X-930): only a program with such a head has the key
    if !p.metrics.is_empty() {
        j.push(("metrics", Json::Arr(p.metrics.iter().map(|m| s(m)).collect())));
    }
    // an elaborated module's line origins (D-1735): only a program with such a module has the key
    if !p.origins.is_empty() {
        j.push(("origins", Json::Obj(p.origins.iter().map(|(m, o)| (m.clone(), Json::Arr(o.iter().map(|l| Json::Int(*l as i64)).collect()))).collect())));
    }
    // the route table of an `application` head (X-923): only a program with such a head has the key
    if let Some(app) = &p.http {
        j.push(("http", http_app(app)));
    }
    // the other applications' route tables, each another module's (D-2401): only a program with two or more has the key
    if !p.http_others.is_empty() {
        j.push(("http_others", arr(&p.http_others, http_app)));
    }
    // a module's own endpoints, for another module's head (D-1056): an assembled program has none
    if !p.http_endpoints.is_empty() || !p.http_jobs.is_empty() {
        j.push(("http_endpoints", http_app(&HttpApp { routes: p.http_endpoints.clone(), jobs: p.http_jobs.clone(), ..HttpApp::default() })));
    }
    obj("program", j)
}

// ---- the route table (X-923) -----------------------------------------------------------------------------------

fn bound_text(b: &Option<i128>) -> Json {
    b.map_or(Json::Null, |n| s(&n.to_string()))
}
fn de_bound_text(j: &Json, key: &str) -> R<Option<i128>> {
    match j.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(x) => x.as_str().and_then(|t| t.parse().ok()).map(Some).ok_or_else(|| format!("bad bound `{key}`")),
    }
}
fn http_domain(d: &HttpDomain) -> Json {
    match d {
        HttpDomain::Int(lo, hi) => obj("int", vec![("lo", bound_text(lo)), ("hi", bound_text(hi))]),
        HttpDomain::Bool => obj("bool", vec![]),
        HttpDomain::Enum(vs) => obj("enum", vec![("variants", strs(vs))]),
        HttpDomain::Str(lo, hi) => obj("string", vec![("lo", bound_text(lo)), ("hi", bound_text(hi))]),
    }
}
fn de_http_domain(j: &Json) -> R<HttpDomain> {
    Ok(match kind(j)? {
        "int" => HttpDomain::Int(de_bound_text(j, "lo")?, de_bound_text(j, "hi")?),
        "bool" => HttpDomain::Bool,
        "enum" => HttpDomain::Enum(gstrs(j, "variants")?),
        "string" => HttpDomain::Str(de_bound_text(j, "lo")?, de_bound_text(j, "hi")?),
        k => return Err(format!("unknown domain `{k}`")),
    })
}
fn statuses(xs: &[(String, u16)]) -> Json {
    Json::Arr(xs.iter().map(|(k, v)| Json::Arr(vec![s(k), int(*v as i64)])).collect())
}
fn de_statuses(j: &Json, key: &str) -> R<Vec<(String, u16)>> {
    ga(j, key)?
        .iter()
        .map(|x| match x {
            Json::Arr(p) if p.len() == 2 => Ok((p[0].as_str().ok_or("status key")?.to_string(), p[1].as_i64().ok_or("status")? as u16)),
            _ => Err("status pair".to_string()),
        })
        .collect()
}
fn http_param(p: &HttpParam) -> Json {
    let mut j = vec![
        ("name", s(&p.name)),
        ("place", s(&p.place)),
        ("scalar", s(&p.scalar)),
        ("optional", Json::Bool(p.optional)),
        ("whole", Json::Bool(p.whole)),
        ("lenient", Json::Bool(p.lenient)),
        ("ty", ty(&p.ty)),
    ];
    // only a `Queue[T]` parameter has the key: the job it enqueues into (X-1410)
    if let Some(k) = p.job {
        j.push(("job", Json::Int(k as i64)));
    }
    // only a coerced parameter has the key (LR 8.5)
    if let Some(c) = &p.coercion {
        j.push((
            "coercion",
            obj(
                "coercion",
                vec![
                    ("name", s(&c.name)),
                    ("function", s(&c.function)),
                    ("body", ty(&c.body)),
                    ("codes", Json::Arr(c.codes.iter().map(|k| s(k)).collect())),
                    ("open", Json::Bool(c.open)),
                ],
            ),
        ));
    }
    obj("param", j)
}
fn de_http_param(p: &Json) -> R<HttpParam> {
    Ok(HttpParam {
        name: gs(p, "name")?,
        place: gs(p, "place")?,
        job: p.get("job").and_then(Json::as_i64).map(|k| k as usize),
        scalar: gs(p, "scalar")?,
        optional: gb(p, "optional")?,
        whole: gb(p, "whole")?,
        lenient: gb(p, "lenient")?,
        ty: de_ty(get(p, "ty")?)?,
        coercion: gopt(p, "coercion", |c: &Json| -> R<HttpCoercion> {
            Ok(HttpCoercion { name: gs(c, "name")?, function: gs(c, "function")?, body: de_ty(get(c, "body")?)?, codes: gstrs(c, "codes")?, open: gb(c, "open")? })
        })?,
    })
}
/// A job or schedule of the head's `jobs:` (Platform 5.5; X-1410).
fn http_job(x: &HttpJob) -> Json {
    let ns = |n: Option<u64>| n.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null);
    obj(
        "job",
        vec![
            ("kind", s(&x.kind)),
            ("function", s(&x.function)),
            ("on_state", Json::Bool(x.on_state)),
            ("name", s(&x.name)),
            ("payload", opt(&x.payload, ty)),
            ("params", arr(&x.params, http_param)),
            ("attempts", Json::Int(x.attempts.into())),
            ("backoff_ns", Json::Int(x.backoff_ns as i64)),
            ("max_backoff_ns", Json::Int(x.max_backoff_ns as i64)),
            ("timeout_ns", ns(x.timeout_ns)),
            ("concurrency", Json::Int(x.concurrency.into())),
            ("queue", Json::Int(x.queue.into())),
            ("every_ns", ns(x.every_ns)),
            ("cron", opt(&x.cron, |v| s(v))),
        ],
    )
}
fn de_http_job(j: &Json) -> R<HttpJob> {
    let ns = |k: &str| j.get(k).and_then(Json::as_i64).map(|n| n as u64);
    Ok(HttpJob {
        kind: gs(j, "kind")?,
        function: gs(j, "function")?,
        on_state: gb(j, "on_state")?,
        name: gs(j, "name")?,
        payload: gopt(j, "payload", de_ty)?,
        params: gvec(j, "params", de_http_param)?,
        attempts: gi(j, "attempts")? as u32,
        backoff_ns: gi(j, "backoff_ns")? as u64,
        max_backoff_ns: gi(j, "max_backoff_ns")? as u64,
        timeout_ns: ns("timeout_ns"),
        concurrency: gi(j, "concurrency")? as u32,
        queue: gi(j, "queue")? as u32,
        every_ns: ns("every_ns"),
        cron: j.get("cron").and_then(Json::as_str).map(str::to_string),
    })
}
fn http_app(a: &HttpApp) -> Json {
    let route = |r: &HttpRoute| {
        let seg = |g: &HttpSegment| match g {
            HttpSegment::Literal(t) => obj("literal", vec![("text", s(t))]),
            HttpSegment::Param(n, d) => obj("param", vec![("name", s(n)), ("domain", http_domain(d))]),
        };
        obj(
            "route",
            vec![
                ("timeout_ns", r.timeout_ns.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)),
                ("rate", r.rate.map(|(n,p)| Json::Arr(vec![Json::Int(n as i64),Json::Int(p as i64)])).unwrap_or(Json::Null)),
                ("page", Json::Bool(r.page)),
                ("body_bytes", r.body_bytes.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)),
                ("file_bytes", r.file_bytes.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)),
                ("method", s(&r.method)),
                ("template", s(&r.template)),
                ("kind", s(&r.kind)),
                ("function", s(&r.function)),
                ("on_state", Json::Bool(r.on_state)),
                ("segments", arr(&r.segments, seg)),
                ("params", arr(&r.params, http_param)),
                ("status", int(r.status as i64)),
                ("responses", statuses(&r.responses)),
                ("fallback", opt(&r.fallback, |v| s(v))),
                ("failures", statuses(&r.failures)),
                ("auth", opt(&r.auth, expr)),
            ],
        )
    };
    // only a route with `scopes:` has the key (X-1417)
    let route = |r: &HttpRoute| {
        let mut j = route(r);
        if let (Json::Obj(m), false) = (&mut j, r.scopes.is_empty()) {
            m.insert("scopes".into(), Json::Arr(r.scopes.iter().map(|t| s(t)).collect()));
        }
        j
    };
    let ready = |(f, m): &(String, bool)| Json::Arr(vec![s(f), Json::Bool(*m)]);
    let mut j = vec![("name", Json::str(&a.name)), ("routes", arr(&a.routes, route)), ("readiness", arr(&a.readiness, ready))];
    // only a head with `files:` has the key (X-1366)
    if let Some(f) = &a.files {
        j.push(("files", Json::Arr(vec![Json::str(&f.folder), Json::Int(f.line.into()), Json::Int(f.column.into())])));
    }
    // only a head with `jobs:` has the key (X-1410)
    if !a.jobs.is_empty() {
        j.push(("jobs", arr(&a.jobs, http_job)));
    }
    obj("http", j)
}
fn de_http_app(j: &Json) -> R<HttpApp> {
    let seg = |g: &Json| -> R<HttpSegment> {
        Ok(match kind(g)? {
            "literal" => HttpSegment::Literal(gs(g, "text")?),
            _ => HttpSegment::Param(gs(g, "name")?, de_http_domain(get(g, "domain")?)?),
        })
    };
    let route = |r: &Json| -> R<HttpRoute> {
        Ok(HttpRoute {
            timeout_ns: r.get("timeout_ns").and_then(Json::as_i64).map(|n| n as u64),
            rate: r.get("rate").and_then(Json::as_arr).and_then(|a| Some((a.first()?.as_i64()? as u32,a.get(1)?.as_i64()? as u64))),
            page: matches!(r.get("page"), Some(Json::Bool(true))),
            body_bytes: r.get("body_bytes").and_then(Json::as_i64).map(|n| n as usize),
            file_bytes: r.get("file_bytes").and_then(Json::as_i64).map(|n| n as usize),
            method: gs(r, "method")?,
            template: gs(r, "template")?,
            kind: gs(r, "kind")?,
            function: gs(r, "function")?,
            on_state: gb(r, "on_state")?,
            segments: gvec(r, "segments", seg)?,
            params: gvec(r, "params", de_http_param)?,
            status: gi(r, "status")? as u16,
            responses: de_statuses(r, "responses")?,
            fallback: r.get("fallback").and_then(Json::as_str).map(str::to_string),
            failures: de_statuses(r, "failures")?,
            auth: gopt(r, "auth", de_expr)?,
            scopes: r.get("scopes").and_then(Json::as_arr).map(|a| a.iter().filter_map(Json::as_str).map(str::to_string).collect()).unwrap_or_default(),
        })
    };
    let ready = |x: &Json| -> R<(String, bool)> {
        match x {
            Json::Arr(p) if p.len() == 2 => Ok((p[0].as_str().ok_or("readiness function")?.to_string(), matches!(p[1], Json::Bool(true)))),
            _ => Err("readiness pair".to_string()),
        }
    };
    let files = j.get("files").and_then(Json::as_arr).map(|f| -> R<HttpFiles> {
        let at = |i: usize| f.get(i).and_then(Json::as_i64).map(|n| n as u32).ok_or("files position");
        Ok(HttpFiles { folder: f.first().and_then(Json::as_str).ok_or("files folder")?.to_string(), line: at(1)?, column: at(2)?, ..HttpFiles::default() })
    });
    let jobs = if j.get("jobs").is_some() { gvec(j, "jobs", de_http_job)? } else { vec![] };
    Ok(HttpApp { name: j.get("name").and_then(Json::as_str).unwrap_or("").to_string(), routes: gvec(j, "routes", route)?, readiness: gvec(j, "readiness", ready)?, files: files.transpose()?, jobs })
}

fn impl_def(i: &ImplDef) -> Json {
    obj(
        "impl",
        vec![
            ("iface", s(&i.iface)),
            ("args", arr(&i.args, ty)),
            ("target", s(&i.target)),
            ("methods", Json::Arr(i.methods.iter().map(|(m, f)| Json::Arr(vec![s(m), s(f)])).collect())),
        ],
    )
}

fn de_impl_def(j: &Json) -> R<ImplDef> {
    Ok(ImplDef { iface: gs(j, "iface")?, args: gvec(j, "args", de_ty)?, target: gs(j, "target")?, methods: gvec(j, "methods", pair_str)? })
}

fn program_fields(p: &Program) -> Vec<(&'static str, Json)> {
    {
        vec![
            ("types", arr(&p.types, type_def)),
            ("functions", arr(&p.functions, function)),
            ("consts", arr(&p.consts, |c| obj("const", vec![("name", s(&c.name)), ("module", s(&c.module)), ("ty", ty(&c.ty)), ("value", expr(&c.value))]))),
            ("entry", opt(&p.entry, |e| s(e))),
            (
                "tests",
                arr(&p.tests, |t| {
                    obj(
                        "test",
                        vec![
                            ("name", s(&t.name)),
                            ("title", s(&t.title)),
                            ("kind", s(&t.kind)),
                            ("function", s(&t.function)),
                            ("cases", named_exprs(&t.cases)),
                            ("domain", t.domain.clone()),
                            ("capabilities", Json::Arr(t.capabilities.iter().map(|(n, k)| Json::Arr(vec![s(n), s(k)])).collect())),
                            ("generators", Json::Arr(t.generators.iter().map(|(n, ty_)| Json::Arr(vec![s(n), ty(ty_)])).collect())),
                        ],
                    )
                }),
            ),
            ("unbuilt_tests", Json::Arr(p.unbuilt_tests.iter().map(|(t, r)| Json::Arr(vec![s(t), s(r)])).collect())),
        ]
    }
}

pub fn de_program(j: &Json) -> R<Program> {
    Ok(Program {
        types: gvec(j, "types", de_type_def)?,
        functions: gvec(j, "functions", de_function)?,
        consts: gvec(j, "consts", |c| Ok(ConstDef { name: gs(c, "name")?, module: gs(c, "module")?, ty: de_ty(get(c, "ty")?)?, value: de_expr(get(c, "value")?)? }))?,
        entry: gopt(j, "entry", |e| e.as_str().map(|x| x.to_string()).ok_or("entry".to_string()))?,
        tests: gvec(j, "tests", |t| {
            Ok(TestDef {
                name: gs(t, "name")?,
                title: gs(t, "title")?,
                kind: gs(t, "kind")?,
                function: gs(t, "function")?,
                cases: de_named_exprs(get(t, "cases")?)?,
                generators: gvec(t, "generators", name_ty)?,
                domain: t.get("domain").cloned().unwrap_or(Json::Null),
                capabilities: t.get("capabilities").and_then(Json::as_arr).map(|xs| xs.iter().map(|x| {
                    let pair = x.as_arr().ok_or("capability pair")?;
                    if pair.len() != 2 { return Err("capability pair".into()); }
                    Ok((pair[0].as_str().ok_or("capability name")?.into(), pair[1].as_str().ok_or("capability type")?.into()))
                }).collect::<R<Vec<_>>>()).transpose()?.unwrap_or_default(),
            })
        })?,
        unbuilt_tests: match get(j, "unbuilt_tests") {
            Ok(Json::Arr(xs)) => xs
                .iter()
                .map(|x| match x {
                    Json::Arr(p) if p.len() == 2 => Ok((p[0].as_str().unwrap_or("").to_string(), p[1].as_str().unwrap_or("").to_string())),
                    _ => Err("unbuilt test".to_string()),
                })
                .collect::<R<Vec<_>>>()?,
            _ => vec![],
        },
        impls: match j.get("impls") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "impls", de_impl_def)?,
        },
        metrics: match j.get("metrics") {
            Some(Json::Arr(xs)) => xs.iter().map(|x| x.as_str().map(|m| m.to_string()).ok_or("metrics".to_string())).collect::<R<Vec<_>>>()?,
            _ => vec![],
        },
        http: match j.get("http") {
            None | Some(Json::Null) => None,
            Some(h) => Some(de_http_app(h)?),
        },
        http_others: match j.get("http_others") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "http_others", de_http_app)?,
        },
        http_endpoints: match j.get("http_endpoints") {
            None | Some(Json::Null) => vec![],
            Some(h) => de_http_app(h)?.routes,
        },
        http_jobs: match j.get("http_endpoints") {
            None | Some(Json::Null) => vec![],
            Some(h) => de_http_app(h)?.jobs,
        },
        origins: match j.get("origins") {
            Some(Json::Obj(ms)) => ms
                .iter()
                .map(|(m, o)| Ok((m.clone(), o.as_arr().ok_or("origins")?.iter().map(|l| l.as_i64().map(|l| l as u32).ok_or("origin".to_string())).collect::<R<Vec<_>>>()?)))
                .collect::<R<_>>()?,
            _ => Default::default(),
        },
    })
}

fn field_def(f: &FieldDef) -> Json {
    obj("field", vec![("name", s(&f.name)), ("ty", ty(&f.ty)), ("exported", Json::Bool(f.exported)), ("default", opt(&f.default, expr))])
}
fn de_field_def(j: &Json) -> R<FieldDef> {
    Ok(FieldDef { name: gs(j, "name")?, ty: de_ty(get(j, "ty")?)?, exported: gb(j, "exported")?, default: gopt(j, "default", de_expr)? })
}

fn type_def(t: &TypeDef) -> Json {
    let k = match &t.kind {
        TypeKind::Class { fields } => obj("class", vec![("fields", arr(fields, field_def))]),
        TypeKind::Enum { variants } => obj(
            "enum",
            vec![("variants", arr(variants, |v| obj("variant", vec![("name", s(&v.name)), ("fields", Json::Arr(v.fields.iter().map(|(n, t)| Json::Arr(vec![s(n), ty(t)])).collect()))])))],
        ),
        TypeKind::Newtype { repr } => obj("newtype", vec![("repr", ty(repr))]),
        TypeKind::Error { code, payload, message } => obj("error", vec![("code", s(code)), ("payload", arr(payload, field_def)), ("message", s(message))]),
        TypeKind::Interface { methods } => obj("interface", vec![("methods", Json::Arr(methods.iter().map(|(m, mods)| Json::Arr(vec![s(m), strs(mods)])).collect()))]),
        TypeKind::Mixin { provides, requires } => obj("mixin", vec![("provides", strs(provides)), ("requires", strs(requires))]),
        TypeKind::Observation { fields, version } => obj("observation", vec![("fields", Json::Arr(fields.iter().map(|(n, t, r)| Json::Arr(vec![s(n), ty(t), s(r)])).collect())), ("version", int(*version))]),
    };
    obj(
        "type",
        vec![
            ("name", s(&t.name)),
            ("module", s(&t.module)),
            ("type_params", strs(&t.type_params)),
            ("bounds", arr(&t.bounds, bound)),
            ("def", k),
            ("trivial", Json::Bool(t.trivial)),
            ("copyable", Json::Bool(t.copyable)),
            ("copyable_at_arguments", Json::Bool(t.copyable_at_arguments)),
            ("implements", strs(&t.implements)),
            ("mixins", strs(&t.mixins)),
            ("lifetimes", strs(&t.lifetimes)),
            ("cleanup", opt(&t.cleanup, |c| s(c))),
            ("methods", Json::Arr(t.methods.iter().map(|(m, f)| Json::Arr(vec![s(m), s(f)])).collect())),
        ]
        .into_iter()
        .chain((!t.derives.is_empty()).then(|| ("derives", strs(&t.derives))))
        .chain((!t.iface_args.is_empty()).then(|| ("iface_args", Json::Arr(t.iface_args.iter().map(|(i, a)| Json::Arr(vec![s(i), arr(a, ty)])).collect()))))
        .chain((!t.requires.is_empty()).then(|| ("requires", strs(&t.requires))))
        .chain((!t.sigs.is_empty()).then(|| ("sigs", arr(&t.sigs, method_sig))))
        .collect(),
    )
}

fn method_sig(m: &MethodSig) -> Json {
    obj(
        "sig",
        vec![
            ("name", s(&m.name)),
            ("receiver", opt(&m.receiver, |r| mode(*r))),
            ("params", Json::Arr(m.params.iter().map(|(n, md, t)| Json::Arr(vec![s(n), mode(*md), ty(t)])).collect())),
            ("ret", ty(&m.ret)),
            ("modifiers", strs(&m.modifiers)),
            ("type_params", strs(&m.type_params)),
            ("bounds", arr(&m.bounds, bound)),
        ],
    )
}

fn de_method_sig(j: &Json) -> R<MethodSig> {
    Ok(MethodSig {
        name: gs(j, "name")?,
        receiver: gopt(j, "receiver", de_mode)?,
        params: gvec(j, "params", |p| {
            let a = p.as_arr().ok_or("signature parameter")?;
            Ok((a.first().and_then(|x| x.as_str()).ok_or("parameter name")?.to_string(), de_mode(a.get(1).ok_or("parameter mode")?)?, de_ty(a.get(2).ok_or("parameter type")?)?))
        })?,
        ret: de_ty(get(j, "ret")?)?,
        modifiers: gstrs(j, "modifiers")?,
        type_params: gstrs(j, "type_params")?,
        bounds: match j.get("bounds") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "bounds", de_bound)?,
        },
    })
}

fn bound(b: &(String, String, Vec<Type>)) -> Json {
    Json::Arr(vec![s(&b.0), s(&b.1), arr(&b.2, ty)])
}

fn de_bound(j: &Json) -> R<(String, String, Vec<Type>)> {
    let a = j.as_arr().ok_or("expected a bound")?;
    let args = match a.get(2) {
        Some(Json::Arr(xs)) => xs.iter().map(de_ty).collect::<R<Vec<_>>>()?,
        _ => vec![],
    };
    Ok((a.first().and_then(|x| x.as_str()).ok_or("bound[0]")?.to_string(), a.get(1).and_then(|x| x.as_str()).ok_or("bound[1]")?.to_string(), args))
}

fn pair_str(p: &Json) -> R<(String, String)> {
    let a = p.as_arr().ok_or("expected a pair")?;
    Ok((a.first().and_then(|x| x.as_str()).ok_or("pair[0]")?.to_string(), a.get(1).and_then(|x| x.as_str()).ok_or("pair[1]")?.to_string()))
}
fn name_ty(p: &Json) -> R<(String, Type)> {
    let a = p.as_arr().ok_or("expected a (name, type) pair")?;
    Ok((a.first().and_then(|x| x.as_str()).ok_or("name")?.to_string(), de_ty(a.get(1).ok_or("type")?)?))
}

fn de_type_def(j: &Json) -> R<TypeDef> {
    let d = get(j, "def")?;
    let kind = match kind(d)? {
        "class" => TypeKind::Class { fields: gvec(d, "fields", de_field_def)? },
        "enum" => TypeKind::Enum { variants: gvec(d, "variants", |v| Ok(VariantDef { name: gs(v, "name")?, fields: gvec(v, "fields", name_ty)? }))? },
        "newtype" => TypeKind::Newtype { repr: de_ty(get(d, "repr")?)? },
        "error" => TypeKind::Error { code: gs(d, "code")?, payload: gvec(d, "payload", de_field_def)?, message: gs(d, "message")? },
        "interface" => TypeKind::Interface {
            methods: gvec(d, "methods", |p| {
                let a = p.as_arr().ok_or("interface method")?;
                let mods = a.get(1).and_then(|x| x.as_arr()).ok_or("interface method modifiers")?.iter().map(|x| x.as_str().map(|s| s.to_string()).ok_or("modifier".to_string())).collect::<R<Vec<_>>>()?;
                Ok((a.first().and_then(|x| x.as_str()).ok_or("interface method name")?.to_string(), mods))
            })?,
        },
        "mixin" => TypeKind::Mixin { provides: gstrs(d, "provides")?, requires: gstrs(d, "requires")? },
        "observation" => TypeKind::Observation {
            fields: gvec(d, "fields", |p| {
                let a = p.as_arr().ok_or("observation field")?;
                Ok((a.first().and_then(|x| x.as_str()).ok_or("name")?.to_string(), de_ty(a.get(1).ok_or("type")?)?, a.get(2).and_then(|x| x.as_str()).ok_or("required")?.to_string()))
            })?,
            version: gi(d, "version").map_or(1, |v| v as u32),
        },
        k => return Err(format!("unknown type definition `{k}`")),
    };
    Ok(TypeDef {
        name: gs(j, "name")?,
        module: gs(j, "module")?,
        type_params: gstrs(j, "type_params")?,
        bounds: match j.get("bounds") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "bounds", de_bound)?,
        },
        kind,
        trivial: gb(j, "trivial")?,
        copyable: gb(j, "copyable")?,
        copyable_at_arguments: gb(j, "copyable_at_arguments")?,
        implements: gstrs(j, "implements")?,
        derives: match j.get("derives") {
            None | Some(Json::Null) => vec![],
            Some(_) => gstrs(j, "derives")?,
        },
        mixins: gstrs(j, "mixins")?,
        lifetimes: gstrs(j, "lifetimes")?,
        cleanup: gopt(j, "cleanup", |c| c.as_str().map(|x| x.to_string()).ok_or("cleanup".to_string()))?,
        methods: gvec(j, "methods", pair_str)?,
        iface_args: match j.get("iface_args") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "iface_args", |p| {
                let a = p.as_arr().ok_or("interface arguments")?;
                let args = match a.get(1) {
                    Some(Json::Arr(xs)) => xs.iter().map(de_ty).collect::<R<Vec<_>>>()?,
                    _ => vec![],
                };
                Ok((a.first().and_then(|x| x.as_str()).ok_or("interface")?.to_string(), args))
            })?,
        },
        requires: match j.get("requires") {
            None | Some(Json::Null) => vec![],
            Some(_) => gstrs(j, "requires")?,
        },
        sigs: match j.get("sigs") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "sigs", de_method_sig)?,
        },
    })
}

fn mode(m: Mode) -> Json {
    s(m.word())
}
fn de_mode(j: &Json) -> R<Mode> {
    Ok(match j.as_str().ok_or("mode is not a string")? {
        "read" => Mode::Read,
        "editable" => Mode::Editable,
        "owned" => Mode::Owned,
        m => return Err(format!("unknown mode `{m}`")),
    })
}

fn local_kind(k: LocalKind) -> &'static str {
    match k {
        LocalKind::Param => "param",
        LocalKind::SelfParam => "self",
        LocalKind::Let => "let",
        LocalKind::Binding => "binding",
        LocalKind::Capture => "capture",
        LocalKind::Temp => "temp",
    }
}
fn de_local_kind(x: &str) -> R<LocalKind> {
    Ok(match x {
        "param" => LocalKind::Param,
        "self" => LocalKind::SelfParam,
        "let" => LocalKind::Let,
        "binding" => LocalKind::Binding,
        "capture" => LocalKind::Capture,
        "temp" => LocalKind::Temp,
        k => return Err(format!("unknown local kind `{k}`")),
    })
}
fn capture_mode(m: CaptureMode) -> Json {
    s(m.word())
}
fn de_capture_mode(x: &str) -> R<CaptureMode> {
    Ok(match x {
        "value" => CaptureMode::Value,
        "copy" => CaptureMode::Copy,
        "move" => CaptureMode::Move,
        "alias" => CaptureMode::Alias,
        "editable" => CaptureMode::Editable,
        "implicit" => CaptureMode::Implicit,
        k => return Err(format!("unknown capture mode `{k}`")),
    })
}

pub fn function(f: &Function) -> Json {
    let mut fields = function_fields(f);
    if !f.source.is_empty() { fields.push(("source_points",source(&f.source))); }
    if let Some(module) = &f.body_module {
        fields.push(("body_module", s(module)));
    }
    // the `where` bounds appear only on a generic function that has them, so other functions' JSON is unchanged
    if !f.bounds.is_empty() {
        fields.push(("bounds", arr(&f.bounds, bound)));
    }
    obj("function", fields)
}

fn function_fields(f: &Function) -> Vec<(&'static str, Json)> {
    {
        vec![
            ("name", s(&f.name)),
            ("label", s(&f.label)),
            ("module", s(&f.module)),
            ("line", int(f.line)),
            ("params", arr(&f.params, |p| obj("param", vec![("local", int(p.local)), ("name", s(&p.name)), ("mode", mode(p.mode)), ("default", opt(&p.default, expr))]))),
            ("ret", ty(&f.ret)),
            ("modifiers", strs(&f.modifiers)),
            (
                "locals",
                arr(&f.locals, |l| obj("local", vec![("name", s(&l.name)), ("ty", ty(&l.ty)), ("mutable", Json::Bool(l.mutable)), ("kind", s(local_kind(l.kind))), ("boxed", Json::Bool(l.boxed))])),
            ),
            ("body", opt(&f.body, block)),
            (
                "effects",
                Json::obj([
                    ("effects", Json::Arr(f.effects.effects.iter().map(|(e, p)| Json::Arr(vec![s(e), s(p)])).collect())),
                    ("footprint", strs(&f.effects.footprint)),
                    ("authorities", strs(&f.effects.authorities)),
                ]),
            ),
            ("observe", opt(&f.observe, |o| s(o))),
            (
                "closure",
                opt(&f.closure, |c| {
                    obj("closure", vec![("kind", s(&c.kind)), ("captures", arr(&c.captures, |c| obj("capture", vec![("local", int(c.local)), ("name", s(&c.name)), ("mode", capture_mode(c.mode))])))])
                }),
            ),
        ]
    }
}

pub fn de_function(j: &Json) -> R<Function> {
    let e = get(j, "effects")?;
    Ok(Function {
        source: de_source(j)?,
        name: gs(j, "name")?,
        label: gs(j, "label")?,
        module: gs(j, "module")?,
        body_module: match j.get("body_module") {
            None | Some(Json::Null) => None,
            Some(_) => Some(gs(j, "body_module")?),
        },
        line: u32_of(j, "line")?,
        params: gvec(j, "params", |p| Ok(Param { local: u32_of(p, "local")?, name: gs(p, "name")?, mode: de_mode(get(p, "mode")?)?, default: gopt(p, "default", de_expr)? }))?,
        ret: de_ty(get(j, "ret")?)?,
        modifiers: gstrs(j, "modifiers")?,
        locals: gvec(j, "locals", |l| {
            Ok(LocalDecl { name: gs(l, "name")?, ty: de_ty(get(l, "ty")?)?, mutable: gb(l, "mutable")?, kind: de_local_kind(&gs(l, "kind")?)?, boxed: gb(l, "boxed")? })
        })?,
        body: gopt(j, "body", de_block)?,
        effects: Effects { effects: gvec(e, "effects", pair_str)?, footprint: gstrs(e, "footprint")?, authorities: gstrs(e, "authorities")? },
        observe: gopt(j, "observe", |o| o.as_str().map(|x| x.to_string()).ok_or("observe".to_string()))?,
        closure: gopt(j, "closure", |c| {
            Ok(ClosureDef {
                kind: gs(c, "kind")?,
                captures: gvec(c, "captures", |x| Ok(CaptureDef { local: u32_of(x, "local")?, name: gs(x, "name")?, mode: de_capture_mode(&gs(x, "mode")?)? }))?,
            })
        })?,
        bounds: match j.get("bounds") {
            None | Some(Json::Null) => vec![],
            Some(_) => gvec(j, "bounds", de_bound)?,
        },
    })
}

// ---- blocks, statements, patterns ----------------------------------------------------------------------------

pub fn block(b: &Block) -> Json {
    obj("block", vec![("stmts", arr(&b.stmts, stmt)), ("locals", Json::Arr(b.locals.iter().map(|l| int(*l)).collect())), ("line", int(b.line)), ("defers", arr(&b.defers, block))])
}
pub fn de_block(j: &Json) -> R<Block> {
    Ok(Block {
        stmts: gvec(j, "stmts", de_stmt)?,
        locals: ga(j, "locals")?.iter().map(|x| x.as_i64().and_then(|n| u32::try_from(n).ok()).ok_or("block local".to_string())).collect::<R<_>>()?,
        line: u32_of(j, "line")?,
        defers: gvec(j, "defers", de_block)?,
    })
}

fn label(l: &Option<String>) -> Json {
    opt(l, |x| s(x))
}
fn de_label(j: &Json) -> R<Option<String>> {
    gopt(j, "label", |x| x.as_str().map(|s| s.to_string()).ok_or("label".to_string()))
}

pub fn stmt(st: &Stmt) -> Json {
    let mut j = stmt_kind(st);
    if !st.source.is_empty() { if let Json::Obj(m) = &mut j { m.insert("source_points".into(), source(&st.source)); } }
    if !st.temps.is_empty() {
        // only a statement with temporaries carries the key: stored IR from before them still decodes (7.9)
        if let Json::Obj(m) = &mut j {
            m.insert("temps".into(), arr(&st.temps, |t| int(*t)));
        }
    }
    j
}

fn stmt_kind(st: &Stmt) -> Json {
    let line = ("line", int(st.line));
    match &st.kind {
        StmtKind::Let { local, init } => obj("let", vec![line, ("local", int(*local)), ("init", expr(init))]),
        StmtKind::LetPattern { pattern: p, init } => obj("letpattern", vec![line, ("pattern", pattern(p)), ("init", expr(init))]),
        StmtKind::Assign { place: p, value, drop_old } => obj("assign", vec![line, ("place", place(p)), ("value", expr(value)), ("drop_old", Json::Bool(*drop_old))]),
        StmtKind::Compound { place: p, op, value } => obj("compound", vec![line, ("place", place(p)), ("op", s(op.symbol())), ("value", expr(value))]),
        StmtKind::Expr(e) => obj("expr", vec![line, ("value", expr(e))]),
        StmtKind::Discard(e) => obj("discard", vec![line, ("value", expr(e))]),
        StmtKind::If { cond, then, els } => obj("if", vec![line, ("cond", expr(cond)), ("then", block(then)), ("else", opt(els, block))]),
        StmtKind::Loop { label: l, body } => obj("loop", vec![line, ("label", label(l)), ("body", block(body))]),
        StmtKind::For { label: l, binding, source, body } => {
            let src = match source {
                ForSource::Range { lo, hi, inclusive } => obj("range", vec![("lo", expr(lo)), ("hi", expr(hi)), ("inclusive", Json::Bool(*inclusive))]),
                ForSource::Items(e) => obj("items", vec![("value", expr(e))]),
            };
            obj("for", vec![line, ("label", label(l)), ("binding", opt(binding, |b| int(*b))), ("source", src), ("body", block(body))])
        }
        StmtKind::Break(l) => obj("break", vec![line, ("label", label(l))]),
        StmtKind::Continue(l) => obj("continue", vec![line, ("label", label(l))]),
        StmtKind::Return(e) => obj("return", vec![line, ("value", opt(e, expr))]),
        StmtKind::Give(e) => obj("give", vec![line, ("value", expr(e))]),
        StmtKind::Recover(e) => obj("recover", vec![line, ("value", expr(e))]),
        StmtKind::Fail(e) => obj("fail", vec![line, ("value", expr(e))]),
        StmtKind::Block(b) => obj("blockstmt", vec![line, ("body", block(b))]),
        StmtKind::Match { scrutinee, arms } => obj("match", vec![line, ("scrutinee", expr(scrutinee)), ("arms", arr(arms, arm))]),
        StmtKind::Capture { field, value } => obj("capture", vec![line, ("field", s(field)), ("value", expr(value))]),
        StmtKind::Record { schema, fields } => obj("record", vec![line, ("schema", s(schema)), ("fields", named_exprs(fields))]),
        StmtKind::Report { value, bind } => obj("report", vec![line, ("value", expr(value)), ("bind", opt(bind, |b| int(*b)))]),
        StmtKind::Expect { cond, evidence, column, failure, failure_identity, snapshot } => obj(
            "expect",
            vec![line, ("failure_identity", s(failure_identity)), ("failure", opt(failure, |v| s(v))), ("snapshot", opt(snapshot, |v| s(v))), ("column", int(*column)), ("cond", expr(cond)), ("evidence", opt(evidence, |(a, op, b)| Json::Arr(vec![expr(a), s(op), expr(b)])))],
        ),
        StmtKind::Defer(i) => obj("defer", vec![line, ("index", int(*i as u32))]),
        StmtKind::Scope { local, body } => obj("scope", vec![line, ("local", int(*local)), ("body", block(body))]),
        StmtKind::Drop(p) => obj("drop", vec![line, ("place", place(p))]),
    }
}

fn opt_local(j: &Json, key: &str) -> R<Option<LocalId>> {
    gopt(j, key, |x| x.as_i64().and_then(|n| u32::try_from(n).ok()).ok_or(format!("`{key}` is not a local")))
}

pub fn de_stmt(j: &Json) -> R<Stmt> {
    let line = u32_of(j, "line")?;
    let kind = match kind(j)? {
        "let" => StmtKind::Let { local: u32_of(j, "local")?, init: de_expr(get(j, "init")?)? },
        "letpattern" => StmtKind::LetPattern { pattern: de_pattern(get(j, "pattern")?)?, init: de_expr(get(j, "init")?)? },
        "assign" => StmtKind::Assign { place: de_place(get(j, "place")?)?, value: de_expr(get(j, "value")?)?, drop_old: gb(j, "drop_old")? },
        "compound" => StmtKind::Compound {
            place: de_place(get(j, "place")?)?,
            op: BinOp::from_symbol(&gs(j, "op")?).ok_or("unknown operator")?,
            value: de_expr(get(j, "value")?)?,
        },
        "expr" => StmtKind::Expr(de_expr(get(j, "value")?)?),
        "discard" => StmtKind::Discard(de_expr(get(j, "value")?)?),
        "if" => StmtKind::If { cond: de_expr(get(j, "cond")?)?, then: de_block(get(j, "then")?)?, els: gopt(j, "else", de_block)? },
        "loop" => StmtKind::Loop { label: de_label(j)?, body: de_block(get(j, "body")?)? },
        "for" => {
            let src = get(j, "source")?;
            let source = match kind(src)? {
                "range" => ForSource::Range { lo: de_expr(get(src, "lo")?)?, hi: de_expr(get(src, "hi")?)?, inclusive: gb(src, "inclusive")? },
                "items" => ForSource::Items(de_expr(get(src, "value")?)?),
                k => return Err(format!("unknown for source `{k}`")),
            };
            StmtKind::For { label: de_label(j)?, binding: opt_local(j, "binding")?, source, body: de_block(get(j, "body")?)? }
        }
        "break" => StmtKind::Break(de_label(j)?),
        "continue" => StmtKind::Continue(de_label(j)?),
        "return" => StmtKind::Return(gopt(j, "value", de_expr)?),
        "give" => StmtKind::Give(de_expr(get(j, "value")?)?),
        "recover" => StmtKind::Recover(de_expr(get(j, "value")?)?),
        "fail" => StmtKind::Fail(de_expr(get(j, "value")?)?),
        "blockstmt" => StmtKind::Block(de_block(get(j, "body")?)?),
        "match" => StmtKind::Match { scrutinee: de_expr(get(j, "scrutinee")?)?, arms: gvec(j, "arms", de_arm)? },
        "capture" => StmtKind::Capture { field: gs(j, "field")?, value: de_expr(get(j, "value")?)? },
        "record" => StmtKind::Record { schema: gs(j, "schema")?, fields: de_named_exprs(get(j, "fields")?)? },
        "report" => StmtKind::Report { value: de_expr(get(j, "value")?)?, bind: opt_local(j, "bind")? },
        "expect" => StmtKind::Expect {
            failure: j.get("failure").and_then(Json::as_str).map(str::to_string),
            failure_identity: j.get("failure_identity").and_then(Json::as_str).unwrap_or("").into(),
            snapshot: j.get("snapshot").and_then(Json::as_str).map(str::to_string),
            column: j.get("column").and_then(Json::as_i64).unwrap_or(0) as u32,
            cond: de_expr(get(j, "cond")?)?,
            evidence: gopt(j, "evidence", |e| {
                let a = e.as_arr().ok_or("evidence")?;
                Ok((de_expr(a.first().ok_or("evidence[0]")?)?, a.get(1).and_then(|x| x.as_str()).ok_or("evidence[1]")?.to_string(), de_expr(a.get(2).ok_or("evidence[2]")?)?))
            })?,
        },
        "defer" => StmtKind::Defer(u32_of(j, "index")? as usize),
        "scope" => StmtKind::Scope { local: u32_of(j, "local")?, body: de_block(get(j, "body")?)? },
        "drop" => StmtKind::Drop(de_place(get(j, "place")?)?),
        k => return Err(format!("unknown statement kind `{k}`")),
    };
    // a statement with no temporaries omits the key, including IR stored before statement temporaries existed (7.9)
    let temps = match j.get("temps") {
        None | Some(Json::Null) => Vec::new(),
        Some(_) => gvec(j, "temps", |x| x.as_i64().and_then(|n| u32::try_from(n).ok()).ok_or("temp local".to_string()))?,
    };
    Ok(Stmt { source: de_source(j)?, line, kind, temps })
}

fn arm(a: &Arm) -> Json {
    let body = match &a.body {
        ArmBody::Expr(e) => obj("exprbody", vec![("value", expr(e))]),
        ArmBody::Block(b) => obj("blockbody", vec![("body", block(b))]),
    };
    obj("arm", vec![("pattern", pattern(&a.pattern)), ("guard", opt(&a.guard, expr)), ("locals", Json::Arr(a.locals.iter().map(|l| int(*l)).collect())), ("body", body), ("coverage_site", a.coverage_site.map(|(l,c)| Json::Arr(vec![int(l),int(c)])).unwrap_or(Json::Null))])
}
fn de_arm(j: &Json) -> R<Arm> {
    let b = get(j, "body")?;
    Ok(Arm {
        coverage_site: match j.get("coverage_site") { None | Some(Json::Null) => None, Some(v) => { let a = source_site(v, 2)?; Some((a[0],a[1])) } },
        pattern: de_pattern(get(j, "pattern")?)?,
        guard: gopt(j, "guard", de_expr)?,
        locals: ga(j, "locals")?.iter().map(|x| x.as_i64().and_then(|n| u32::try_from(n).ok()).ok_or("arm local".to_string())).collect::<R<_>>()?,
        body: match kind(b)? {
            "exprbody" => ArmBody::Expr(de_expr(get(b, "value")?)?),
            "blockbody" => ArmBody::Block(de_block(get(b, "body")?)?),
            k => return Err(format!("unknown arm body `{k}`")),
        },
    })
}

fn named_pats(fs: &[(String, Pattern)]) -> Json {
    Json::Arr(fs.iter().map(|(n, p)| Json::Arr(vec![s(n), pattern(p)])).collect())
}
fn de_named_pats(j: &Json) -> R<Vec<(String, Pattern)>> {
    j.as_arr()
        .ok_or("pattern fields")?
        .iter()
        .map(|p| {
            let a = p.as_arr().ok_or("pattern field")?;
            Ok((a.first().and_then(|x| x.as_str()).ok_or("field name")?.to_string(), de_pattern(a.get(1).ok_or("field pattern")?)?))
        })
        .collect()
}

pub fn pattern(p: &Pattern) -> Json {
    match p {
        Pattern::Wildcard => obj("wildcard", vec![]),
        Pattern::Bind(l) => obj("bind", vec![("local", int(*l))]),
        Pattern::Literal(c) => obj("literal", vec![("value", konst(c))]),
        Pattern::Null => obj("null", vec![]),
        Pattern::Present(x) => obj("present", vec![("inner", pattern(x))]),
        Pattern::Success(x) => obj("success", vec![("inner", pattern(x))]),
        Pattern::Failure(x) => obj("failure", vec![("inner", pattern(x))]),
        Pattern::Variant { ty, variant, fields } => obj("variant", vec![("ty", s(ty)), ("variant", s(variant)), ("fields", named_pats(fields))]),
        Pattern::Class { ty, fields } => obj("class", vec![("ty", s(ty)), ("fields", named_pats(fields))]),
        Pattern::Is { ty, fields, bind } => obj("is", vec![("ty", s(ty)), ("fields", named_pats(fields)), ("bind", opt(bind, |b| int(*b)))]),
        Pattern::Tuple(ps) => obj("tuple", vec![("items", arr(ps, pattern))]),
        Pattern::Record(fs) => obj("record", vec![("fields", named_pats(fs))]),
        Pattern::Otherwise(b) => obj("otherwise", vec![("bind", opt(b, |b| int(*b)))]),
        Pattern::Range { lo, hi } => obj("range", vec![("lo", opt(lo, |n| s(&n.to_string()))), ("hi", opt(hi, |n| s(&n.to_string())))]),
    }
}

pub fn de_pattern(j: &Json) -> R<Pattern> {
    Ok(match kind(j)? {
        "wildcard" => Pattern::Wildcard,
        "bind" => Pattern::Bind(u32_of(j, "local")?),
        "literal" => Pattern::Literal(de_konst(get(j, "value")?)?),
        "null" => Pattern::Null,
        "present" => Pattern::Present(Box::new(de_pattern(get(j, "inner")?)?)),
        "success" => Pattern::Success(Box::new(de_pattern(get(j, "inner")?)?)),
        "failure" => Pattern::Failure(Box::new(de_pattern(get(j, "inner")?)?)),
        "variant" => Pattern::Variant { ty: gs(j, "ty")?, variant: gs(j, "variant")?, fields: de_named_pats(get(j, "fields")?)? },
        "class" => Pattern::Class { ty: gs(j, "ty")?, fields: de_named_pats(get(j, "fields")?)? },
        "is" => Pattern::Is { ty: gs(j, "ty")?, fields: de_named_pats(get(j, "fields")?)?, bind: opt_local(j, "bind")? },
        "tuple" => Pattern::Tuple(gvec(j, "items", de_pattern)?),
        "record" => Pattern::Record(de_named_pats(get(j, "fields")?)?),
        "otherwise" => Pattern::Otherwise(opt_local(j, "bind")?),
        "range" => Pattern::Range {
            lo: gopt(j, "lo", |x| x.as_str().and_then(|v| v.parse::<i128>().ok()).ok_or_else(|| "`lo` is not an integer".to_string()))?,
            hi: gopt(j, "hi", |x| x.as_str().and_then(|v| v.parse::<i128>().ok()).ok_or_else(|| "`hi` is not an integer".to_string()))?,
        },
        k => return Err(format!("unknown pattern kind `{k}`")),
    })
}

// ---- places, constants, expressions --------------------------------------------------------------------------

pub fn place(p: &Place) -> Json {
    obj(
        "place",
        vec![
            ("local", int(p.local)),
            (
                "proj",
                Json::Arr(
                    p.proj
                        .iter()
                        .map(|x| match x {
                            Proj::Field(n) => obj("field", vec![("name", s(n))]),
                            Proj::Tuple(i) => obj("tuple", vec![("index", int(*i))]),
                            Proj::Index(i) => obj("index", vec![("index", int(*i))]),
                            Proj::IndexLocal(l) => obj("index_local", vec![("local", int(*l))]),
                        })
                        .collect(),
                ),
            ),
        ],
    )
}
pub fn de_place(j: &Json) -> R<Place> {
    Ok(Place {
        local: u32_of(j, "local")?,
        proj: gvec(j, "proj", |x| {
            Ok(match kind(x)? {
                "field" => Proj::Field(gs(x, "name")?),
                "tuple" => Proj::Tuple(u32_of(x, "index")?),
                "index" => Proj::Index(u32_of(x, "index")?),
                "index_local" => Proj::IndexLocal(u32_of(x, "local")?),
                k => return Err(format!("unknown projection `{k}`")),
            })
        })?,
    })
}

pub fn konst(c: &Const) -> Json {
    match c {
        Const::Void => obj("void", vec![]),
        Const::Bool(b) => obj("bool", vec![("value", Json::Bool(*b))]),
        Const::Int(n) => obj("int", vec![("value", s(&n.to_string()))]),
        Const::Float(b) => obj("float", vec![("bits", s(&b.to_string()))]),
        Const::Float32(b) => obj("float32", vec![("bits", int(*b))]),
        Const::Decimal(d) => obj("decimal", vec![("value", s(d))]),
        Const::Duration(ns) => obj("duration", vec![("ns", int(*ns))]),
        Const::Str(x) => obj("str", vec![("value", s(x))]),
        Const::Bytes(b) => obj("bytes", vec![("value", Json::Arr(b.iter().map(|x| int(*x)).collect()))]),
        Const::Null => obj("null", vec![]),
    }
}
pub fn de_konst(j: &Json) -> R<Const> {
    Ok(match kind(j)? {
        "void" => Const::Void,
        "bool" => Const::Bool(gb(j, "value")?),
        "int" => Const::Int(gs(j, "value")?.parse().map_err(|e| format!("int constant: {e}"))?),
        "float" => Const::Float(gs(j, "bits")?.parse().map_err(|e| format!("float bits: {e}"))?),
        "float32" => Const::Float32(u32_of(j, "bits")?),
        "decimal" => Const::Decimal(gs(j, "value")?),
        "duration" => Const::Duration(gi(j, "ns")?),
        "str" => Const::Str(gs(j, "value")?),
        "bytes" => Const::Bytes(ga(j, "value")?.iter().map(|x| x.as_i64().and_then(|n| u8::try_from(n).ok()).ok_or("byte".to_string())).collect::<R<_>>()?),
        "null" => Const::Null,
        k => return Err(format!("unknown constant kind `{k}`")),
    })
}

fn named_exprs(fs: &[(String, Expr)]) -> Json {
    Json::Arr(fs.iter().map(|(n, e)| Json::Arr(vec![s(n), expr(e)])).collect())
}
fn de_named_exprs(j: &Json) -> R<Vec<(String, Expr)>> {
    j.as_arr()
        .ok_or("named expressions")?
        .iter()
        .map(|p| {
            let a = p.as_arr().ok_or("named expression")?;
            Ok((a.first().and_then(|x| x.as_str()).ok_or("name")?.to_string(), de_expr(a.get(1).ok_or("expression")?)?))
        })
        .collect()
}

fn use_(u: Use) -> Json {
    s(u.word())
}
fn de_use(x: &str) -> R<Use> {
    Ok(match x {
        "read" => Use::Read,
        "move" => Use::Move,
        "copy" => Use::Copy,
        "alias" => Use::Alias,
        "editable" => Use::Editable,
        k => return Err(format!("unknown use `{k}`")),
    })
}

fn bx(e: &Expr) -> Json {
    expr(e)
}

pub fn expr(e: &Expr) -> Json {
    let mut f: Vec<(&str, Json)> = vec![("ty", ty(&e.ty)), ("line", int(e.line))];
    if !e.source.is_empty() { f.push(("source_points", source(&e.source))); }
    if !e.owner_args.is_empty() { f.push(("owner_args", Json::Arr(e.owner_args.iter().map(ty).collect()))); }
    if let Some((line, col)) = e.test_fail_site { f.push(("test_fail_site", Json::Arr(vec![int(line), int(col)]))); }
    if let Some((line,col,kind)) = e.coverage_site { f.push(("coverage_site", Json::Arr(vec![int(line),int(col),int(kind as u32)]))); }
    let k = match &e.kind {
        ExprKind::Const(c) => {
            f.push(("value", konst(c)));
            "const"
        }
        ExprKind::Place(p, u) => {
            f.push(("place", place(p)));
            f.push(("use", use_(*u)));
            "place"
        }
        ExprKind::Global(g) => {
            f.push(("name", s(g)));
            "global"
        }
        ExprKind::FuncRef(g) => {
            f.push(("name", s(g)));
            "funcref"
        }
        ExprKind::Codec { op, target, arg } => {
            f.push(("op", s(op.name())));
            f.push(("target", ty(target)));
            f.push(("arg", bx(arg)));
            "codec"
        }
        ExprKind::Binary(op, a, b) => {
            f.push(("op", s(op.symbol())));
            f.push(("left", bx(a)));
            f.push(("right", bx(b)));
            "binary"
        }
        ExprKind::Unary(op, a) => {
            f.push(("op", s(if *op == UnOp::Neg { "-" } else { "!" })));
            f.push(("value", bx(a)));
            "unary"
        }
        ExprKind::And(a, b) => {
            f.push(("left", bx(a)));
            f.push(("right", bx(b)));
            "and"
        }
        ExprKind::Or(a, b) => {
            f.push(("left", bx(a)));
            f.push(("right", bx(b)));
            "or"
        }
        ExprKind::Call { callee, args } => {
            f.push((
                "callee",
                match callee {
                    Callee::Func(n) => obj("func", vec![("name", s(n))]),
                    Callee::Intrinsic(n) => obj("intrinsic", vec![("name", s(n))]),
                    Callee::Virtual { method } => obj("virtual", vec![("method", s(method))]),
                    Callee::Value(v) => obj("value", vec![("value", bx(v))]),
                },
            ));
            f.push(("args", arr(args, |a| obj("arg", vec![("param", s(&a.param)), ("mode", mode(a.mode)), ("value", expr(&a.value))]))));
            "call"
        }
        ExprKind::Construct { ty: t, fields } => {
            f.push(("type", s(t)));
            f.push(("fields", named_exprs(fields)));
            "construct"
        }
        ExprKind::Variant { ty: t, variant, fields } => {
            f.push(("type", s(t)));
            f.push(("variant", s(variant)));
            f.push(("fields", named_exprs(fields)));
            "variant"
        }
        ExprKind::MakeFailure { ty: t, fields } => {
            f.push(("type", s(t)));
            f.push(("fields", named_exprs(fields)));
            "makefailure"
        }
        ExprKind::Tuple(es) => {
            f.push(("items", arr(es, expr)));
            "tuple"
        }
        ExprKind::Record(fs) => {
            f.push(("fields", named_exprs(fs)));
            "record"
        }
        ExprKind::Closure { func, captures } => {
            f.push(("func", s(func)));
            f.push(("captures", arr(captures, expr)));
            "closure"
        }
        ExprKind::Interpolate(parts) => {
            f.push((
                "parts",
                Json::Arr(
                    parts
                        .iter()
                        .map(|p| match p {
                            Part::Lit(x) => obj("lit", vec![("text", s(x))]),
                            Part::Show(e) => obj("show", vec![("value", expr(e))]),
                        })
                        .collect(),
                ),
            ));
            "interpolate"
        }
        ExprKind::Field(a, n) => {
            f.push(("value", bx(a)));
            f.push(("name", s(n)));
            "field"
        }
        ExprKind::TupleField(a, i) => {
            f.push(("value", bx(a)));
            f.push(("index", int(*i)));
            "tuplefield"
        }
        ExprKind::Index(a, i) => {
            f.push(("value", bx(a)));
            f.push(("index", bx(i)));
            "index"
        }
        ExprKind::OptField(a, n) => {
            f.push(("value", bx(a)));
            f.push(("name", s(n)));
            "optfield"
        }
        ExprKind::Present(a) => {
            f.push(("value", bx(a)));
            "present"
        }
        ExprKind::Success(a) => {
            f.push(("value", bx(a)));
            "success"
        }
        ExprKind::Coalesce(a, b) => {
            f.push(("left", bx(a)));
            f.push(("right", bx(b)));
            "coalesce"
        }
        ExprKind::OrFail(a) => {
            f.push(("value", bx(a)));
            "orfail"
        }
        ExprKind::OrRecover(a, b) => {
            f.push(("value", bx(a)));
            f.push(("fallback", bx(b)));
            "orrecover"
        }
        ExprKind::Catch { value, bind, handler } => {
            f.push(("value", bx(value)));
            f.push(("bind", int(*bind)));
            f.push(("handler", block(handler)));
            "catch"
        }
        ExprKind::If { cond, then, els } => {
            f.push(("cond", bx(cond)));
            f.push(("then", block(then)));
            f.push(("else", block(els)));
            "ifexpr"
        }
        ExprKind::Match { scrutinee, arms } => {
            f.push(("scrutinee", bx(scrutinee)));
            f.push(("arms", arr(arms, arm)));
            "matchexpr"
        }
        ExprKind::Block(b) => {
            f.push(("body", block(b)));
            "blockexpr"
        }
        ExprKind::Fail(a) => {
            f.push(("value", bx(a)));
            "failexpr"
        }
        ExprKind::Validate { value, lo, hi, length } => {
            f.push(("value", bx(value)));
            f.push(("lo", opt(lo, |v| s(&v.to_string()))));
            f.push(("hi", opt(hi, |v| s(&v.to_string()))));
            f.push(("length", Json::Bool(*length)));
            "validate"
        }
        ExprKind::Wrap { ty: t, value } => {
            f.push(("type", s(t)));
            f.push(("value", bx(value)));
            "wrap"
        }
        ExprKind::Await(a) => {
            f.push(("value", bx(a)));
            "await"
        }
        ExprKind::ToDynamic { iface, value, borrowed } => {
            f.push(("iface", s(iface)));
            f.push(("value", bx(value)));
            f.push(("borrowed", Json::Bool(*borrowed)));
            "todynamic"
        }
        ExprKind::Temp { local, value } => {
            f.push(("local", int(*local)));
            f.push(("value", bx(value)));
            "temp"
        }
    };
    obj(k, f)
}

fn be(j: &Json, key: &str) -> R<Box<Expr>> {
    Ok(Box::new(de_expr(get(j, key)?)?))
}

pub fn de_expr(j: &Json) -> R<Expr> {
    let t = de_ty(get(j, "ty")?)?;
    let line = u32_of(j, "line")?;
    let big = |key: &str| -> R<Option<i128>> { gopt(j, key, |v| v.as_str().ok_or("bound".to_string())?.parse::<i128>().map_err(|e| e.to_string())) };
    let kind = match kind(j)? {
        "const" => ExprKind::Const(de_konst(get(j, "value")?)?),
        "place" => ExprKind::Place(de_place(get(j, "place")?)?, de_use(&gs(j, "use")?)?),
        "global" => ExprKind::Global(gs(j, "name")?),
        "funcref" => ExprKind::FuncRef(gs(j, "name")?),
        "codec" => ExprKind::Codec { op: CodecOp::of(&gs(j, "op")?).ok_or("unknown codec operation")?, target: de_ty(get(j, "target")?)?, arg: be(j, "arg")? },
        "binary" => ExprKind::Binary(BinOp::from_symbol(&gs(j, "op")?).ok_or("unknown operator")?, be(j, "left")?, be(j, "right")?),
        "unary" => ExprKind::Unary(if gs(j, "op")? == "-" { UnOp::Neg } else { UnOp::Not }, be(j, "value")?),
        "and" => ExprKind::And(be(j, "left")?, be(j, "right")?),
        "or" => ExprKind::Or(be(j, "left")?, be(j, "right")?),
        "call" => {
            let c = get(j, "callee")?;
            let callee = match kind(c)? {
                "func" => Callee::Func(gs(c, "name")?),
                "intrinsic" => Callee::Intrinsic(gs(c, "name")?),
                "virtual" => Callee::Virtual { method: gs(c, "method")? },
                "value" => Callee::Value(be(c, "value")?),
                k => return Err(format!("unknown callee `{k}`")),
            };
            ExprKind::Call { callee, args: gvec(j, "args", |a| Ok(Arg { param: gs(a, "param")?, mode: de_mode(get(a, "mode")?)?, value: de_expr(get(a, "value")?)? }))? }
        }
        "construct" => ExprKind::Construct { ty: gs(j, "type")?, fields: de_named_exprs(get(j, "fields")?)? },
        "variant" => ExprKind::Variant { ty: gs(j, "type")?, variant: gs(j, "variant")?, fields: de_named_exprs(get(j, "fields")?)? },
        "makefailure" => ExprKind::MakeFailure { ty: gs(j, "type")?, fields: de_named_exprs(get(j, "fields")?)? },
        "tuple" => ExprKind::Tuple(gvec(j, "items", de_expr)?),
        "record" => ExprKind::Record(de_named_exprs(get(j, "fields")?)?),
        "closure" => ExprKind::Closure { func: gs(j, "func")?, captures: gvec(j, "captures", de_expr)? },
        "interpolate" => ExprKind::Interpolate(gvec(j, "parts", |p| {
            Ok(match kind(p)? {
                "lit" => Part::Lit(gs(p, "text")?),
                "show" => Part::Show(de_expr(get(p, "value")?)?),
                k => return Err(format!("unknown interpolation part `{k}`")),
            })
        })?),
        "field" => ExprKind::Field(be(j, "value")?, gs(j, "name")?),
        "tuplefield" => ExprKind::TupleField(be(j, "value")?, u32_of(j, "index")?),
        "index" => ExprKind::Index(be(j, "value")?, be(j, "index")?),
        "optfield" => ExprKind::OptField(be(j, "value")?, gs(j, "name")?),
        "present" => ExprKind::Present(be(j, "value")?),
        "success" => ExprKind::Success(be(j, "value")?),
        "coalesce" => ExprKind::Coalesce(be(j, "left")?, be(j, "right")?),
        "orfail" => ExprKind::OrFail(be(j, "value")?),
        "orrecover" => ExprKind::OrRecover(be(j, "value")?, be(j, "fallback")?),
        "catch" => ExprKind::Catch { value: be(j, "value")?, bind: u32_of(j, "bind")?, handler: de_block(get(j, "handler")?)? },
        "ifexpr" => ExprKind::If { cond: be(j, "cond")?, then: de_block(get(j, "then")?)?, els: de_block(get(j, "else")?)? },
        "matchexpr" => ExprKind::Match { scrutinee: be(j, "scrutinee")?, arms: gvec(j, "arms", de_arm)? },
        "blockexpr" => ExprKind::Block(de_block(get(j, "body")?)?),
        "failexpr" => ExprKind::Fail(be(j, "value")?),
        "validate" => ExprKind::Validate { value: be(j, "value")?, lo: big("lo")?, hi: big("hi")?, length: gb(j, "length")? },
        "wrap" => ExprKind::Wrap { ty: gs(j, "type")?, value: be(j, "value")? },
        "await" => ExprKind::Await(be(j, "value")?),
        "todynamic" => ExprKind::ToDynamic { iface: gs(j, "iface")?, value: be(j, "value")?, borrowed: gb(j, "borrowed")? },
        "temp" => ExprKind::Temp { local: u32_of(j, "local")?, value: be(j, "value")? },
        k => return Err(format!("unknown expression kind `{k}`")),
    };
    let test_fail_site = match j.get("test_fail_site") {
        None => None,
        Some(v) => {
            let pair = v.as_arr().filter(|a| a.len() == 2).ok_or("test failure site must be a line and column")?;
            let read = |j: &Json| j.as_i64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).ok_or("test failure site must be positive");
            Some((read(&pair[0])?, read(&pair[1])?))
        }
    };
    Ok(Expr { source: de_source(j)?, kind, ty: t, line, test_fail_site, coverage_site: match j.get("coverage_site") { None => None, Some(v) => { let a = source_site(v, 3)?; if a[2]>5 { return Err("unknown coverage branch kind".into()); } Some((a[0],a[1],a[2] as u8)) } }, owner_args: if j.get("owner_args").is_some() { gvec(j, "owner_args", de_ty)? } else { vec![] } })
}

/// Parse a program from its JSON text.
pub fn parse_program(text: &str) -> R<Program> {
    de_program(&Json::parse(text)?)
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<String, Json>) {}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn captured_places_survive_a_serialised_aggregate() {
        let closure = Type::Fn { deferred: Default::default(), failures: None,
            params: vec![], ret: Box::new(fortis_types::types::named("Int")), kind: "fn".into(),
            modifiers: vec![], origin: String::new(), dynamic: true, identity: "unit:1:1".into(),
            param_modes: vec![], capture_origins: vec![("owner.field".into(), "alias".into()), ("other".into(), "editable".into())],
        };
        let aggregate = Type::Tuple(vec![Type::Optional(Box::new(closure))]);
        let restored = de_ty(&ty(&aggregate)).unwrap();
        let mut origins = Vec::new();
        fortis_types::typer::Typer::captured_loans(&restored, &mut origins);
        assert_eq!(origins, vec![("owner.field".into(), "alias".into()), ("other".into(), "editable".into())]);
    }
}

#[cfg(test)]
mod test_failure_sites {
    use super::*;
    #[test]
    fn site_round_trip_and_absent_legacy_site() {
        let mut e = Expr::new(ExprKind::OrFail(Box::new(Expr::void(12))), fortis_types::types::void(), 12);
        assert_eq!(de_expr(&expr(&e)).unwrap().test_fail_site, None);
        e.test_fail_site = Some((12, 18));
        assert_eq!(de_expr(&expr(&e)).unwrap(), e);
    }
    #[test]
    fn malformed_sites_are_refused() {
        for text in ["[]", "[1]", "[1,2,3]", "[0,2]", "[1,-1]", "[1,4294967296]", "[1,true]"] {
            let Json::Obj(mut fields) = expr(&Expr::void(1)) else { unreachable!() };
            fields.insert("test_fail_site".into(), Json::parse(text).unwrap());
            assert!(de_expr(&Json::Obj(fields)).is_err(), "{text}");
        }
    }
}

#[cfg(test)]
mod failure_set_tests {
    use super::*;
    use fortis_types::types::{FailureSet, failure_set, named, with_failures};

    #[test]
    fn failure_sets_round_trip_in_nested_types() {
        for fs in [FailureSet::default(), FailureSet::open(), FailureSet { identities: ["A@app".into(), "B@app".into()].into_iter().collect(), open: false }] {
            let value = with_failures(named("Failure"), fs.clone());
            let callback = Type::Fn { deferred: Default::default(),
                params: vec![value.clone()], ret: Box::new(value.clone()), kind: "fn".into(),
                modifiers: vec!["try".into()], origin: String::new(), dynamic: false, identity: String::new(),
                param_modes: vec![String::new()], capture_origins: vec![], failures: Some(fs.clone()),
            };
            let tuple = Type::Tuple(vec![value, callback]);
            let restored = de_ty(&ty(&tuple)).unwrap();
            assert_eq!(restored, tuple);
            let Type::Tuple(items) = restored else { unreachable!() };
            assert_eq!(failure_set(&items[0]), fs);
            assert_eq!(failure_set(&items[1]), fs);
            assert_eq!(ty(&de_ty(&ty(&tuple)).unwrap()), ty(&tuple));
        }
    }

    #[test]
    fn legacy_absent_failure_set_stays_open() {
        let value = named("Failure");
        assert!(failure_set(&de_ty(&ty(&value)).unwrap()).open);
    }
}

fn source_site(value: &Json, size: usize) -> R<Vec<u32>> {
    let a = value.as_arr().filter(|a| a.len()==size).ok_or("invalid coverage source site")?;
    a.iter().enumerate().map(|(i,x)| x.as_i64().and_then(|n|u32::try_from(n).ok()).filter(|n| i>=2 || *n>0).ok_or("invalid coverage source coordinate".to_string())).collect()
}

fn source(points: &[SourcePoint]) -> Json {
    Json::Arr(points.iter().map(|p| Json::Arr(vec![s(&p.module),int(p.line),int(p.column)])).collect())
}
fn de_source(j: &Json) -> R<Vec<SourcePoint>> {
    let Some(value) = j.get("source_points") else { return Ok(vec![]); };
    value.as_arr().ok_or("source points must be an array")?.iter().map(|v| {
        let a = v.as_arr().filter(|a|a.len()==3).ok_or("invalid source point")?;
        let coord = |x:&Json| x.as_i64().and_then(|n|u32::try_from(n).ok()).filter(|n|*n>0).ok_or("invalid source coordinate");
        Ok(SourcePoint { module: std::sync::Arc::from(a[0].as_str().ok_or("invalid source module")?), line: coord(&a[1])?,column:coord(&a[2])? })
    }).collect()
}

#[cfg(test)] mod coverage_tests {
    use super::*;
    #[test] fn source_and_branch_metadata_survive_ir_round_trip() {
        let f = Function { name:"main::function f".into(),label:"function f".into(),module:"main".into(),body_module:None,line:7,source:vec![SourcePoint {module:"main".into(),line:7,column:1}],params:vec![],ret:fortis_types::types::void(),modifiers:vec![],locals:vec![],body:None,effects:Effects::default(),observe:None,closure:None,bounds:vec![] };
        assert_eq!(de_function(&function(&f)).unwrap(),f);
        let mut e = Expr::void(7);
        e.source.push(SourcePoint { module: "main".into(), line: 7, column: 9 });
        e.coverage_site = Some((7,12,2));
        assert_eq!(de_expr(&expr(&e)).unwrap(),e);
        let mut st = Stmt::new(7,StmtKind::Return(Some(e)));
        st.source.push(SourcePoint {module:"main".into(),line:7,column:2});
        assert_eq!(de_stmt(&stmt(&st)).unwrap(),st);
        let a = Arm {coverage_site:Some((8,3)),pattern:Pattern::Wildcard,guard:None,locals:vec![],body:ArmBody::Block(Block::default())};
        assert_eq!(de_arm(&arm(&a)).unwrap(),a);
    }
    #[test] fn loop_source_and_source_points_are_distinct_fields() {
        for source in [ForSource::Items(Expr::void(4)),ForSource::Range {lo:Expr::void(4),hi:Expr::void(4),inclusive:false}] {
            let mut st=Stmt::new(4,StmtKind::For {label:None,binding:None,source,body:Block::default()});
            assert_eq!(de_stmt(&stmt(&st)).unwrap(),st);
            st.source.push(SourcePoint {module:"main".into(),line:4,column:2});
            assert_eq!(de_stmt(&stmt(&st)).unwrap(),st);
        }
    }
    #[test] fn malformed_source_metadata_is_rejected() {
        for text in ["null", "[0,1]", "[1]", "[1,2,9]", "[true,2,1]"] {
            let mut j=expr(&Expr::void(1));
            if let Json::Obj(m)=&mut j {m.insert("coverage_site".into(),Json::parse(text).unwrap());}
            assert!(de_expr(&j).is_err(),"{text}");
        }
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;
    use fortis_types::types::named;

    fn queue(job: usize) -> HttpParam {
        HttpParam { name: "receipts".into(), place: "queue".into(), job: Some(job), scalar: String::new(), optional: false, whole: false, lenient: false, ty: named("Queue"), coercion: None }
    }

    /// X-1410: a head's jobs and a route's or job's `Queue` parameter survive the IR's JSON; a head without jobs, and a
    /// parameter that is no queue, write no key, so a 1.0 program's IR is unchanged.
    #[test]
    fn jobs_round_trip_and_are_absent_without_jobs() {
        let send = HttpJob {
            kind: "job".into(), function: "main::method Book.send".into(), on_state: true, name: "main.Book.send".into(),
            payload: Some(named("Receipt")),
            params: vec![
                HttpParam { name: "receipt".into(), place: "payload".into(), job: None, scalar: "json".into(), optional: false, whole: false, lenient: false, ty: named("Receipt"), coercion: None },
                HttpParam { name: "run".into(), place: "task".into(), job: None, scalar: String::new(), optional: false, whole: false, lenient: false, ty: named("TaskContext"), coercion: None },
                queue(0),
            ],
            attempts: 5, backoff_ns: 2_000_000_000, max_backoff_ns: 600_000_000_000, timeout_ns: Some(10_000_000_000), concurrency: 2, queue: 1000,
            every_ns: None, cron: None,
        };
        let purge = HttpJob { kind: "schedule".into(), function: "main::function purge".into(), name: "main.purge".into(), attempts: 1, backoff_ns: 1_000_000_000,
            max_backoff_ns: 600_000_000_000, concurrency: 1, cron: Some("0 3 * * *".into()), ..HttpJob::default() };
        let tick = HttpJob { kind: "schedule".into(), every_ns: Some(3_600_000_000_000), cron: None, ..purge.clone() };
        let app = HttpApp { name: "Orders".into(), jobs: vec![send, purge, tick], ..HttpApp::default() };
        assert_eq!(de_http_app(&http_app(&app)).unwrap(), app);
        let plain = HttpApp { name: "Orders".into(), ..HttpApp::default() };
        let text = http_app(&plain).to_line();
        assert!(!text.contains("\"jobs\""), "{text}");
        assert_eq!(de_http_app(&http_app(&plain)).unwrap(), plain);
        assert!(!http_param(&HttpParam { job: None, ..queue(0) }).to_line().contains("\"job\""));
    }
}
