//! `fortis openapi` (Platform 4.4; X-1409): the OpenAPI 3.1.1 document of a program's `application` head, written from
//! the route table the typed IR carries (`Program.http`, X-923), which the VM and native code serve, so the document
//! cannot describe another service than the one that runs. It reads the table, the types it reaches, the error
//! declarations behind each failure code, the authenticator builders the program calls (`security`) and the
//! declarations' documentation (`docs`). One implementation: the reference toolchain runs this one (`fortisc openapi`).
//!
//! - `write`: the ordered JSON writer; `schema`: types as JSON Schema; `security`: the schemes; `answers`: every
//!   status an operation can answer; `docs`: what is read from the source text.
//! - The document is deterministic: no time, no path of the machine, no hash order.

pub mod answers;
pub mod docs;
pub mod schema;
pub mod security;
pub mod write;

use std::collections::HashMap;

use fortis_diag::{Json, Record};
use fortis_mir::model::{HttpApp, HttpDomain, HttpParam, HttpRoute, HttpSegment, Program};
use fortis_types::types::{strip, Type};

use crate::docs::Docs;
use crate::schema::Schemas;
use crate::write::J;

/// The pinned version (PLAT-04-07).
pub const OPENAPI: &str = "3.1.1";

/// A module of the program, as the command read it.
#[derive(Clone, Debug)]
pub struct Module {
    /// its name in the typed IR (`showcase.persistent.main`; a one-file program's is `main`)
    pub ir: String,
    /// its name in the document: the IR's, or one file's own name (`http_dispatch_ok`)
    pub shown: String,
    /// its file, as a record names it
    pub file: String,
    pub text: String,
}

/// What the document is made from.
pub struct Input<'a> {
    /// the program, linked with the library (the data kit's errors are its declarations)
    pub program: &'a Program,
    /// the head described
    pub app: &'a HttpApp,
    /// the manifest's `name:`, or one file's own name
    pub package: String,
    /// the manifest's `version:`, or `0.0.0`
    pub version: String,
    pub modules: Vec<Module>,
}

/// A route as the document describes it: the table's route with the names the document gives it.
pub struct Operation<'a> {
    pub route: &'a HttpRoute,
    /// `health`, `ready`, `metrics`, or the handler's declaration (`OrderBook.placeOrder`, `release`)
    pub id: String,
    /// the handler's module in the typed IR, and its owner and name there
    pub module: String,
    pub owner: String,
    pub name: String,
}

/// What a parameter's coercion (LR 8.5; Platform 4.1, X-1413) adds to the document: the type the request carries,
/// which the document describes, and the coercion's failure codes, which are the route's 422 answers, named by
/// `x-fortis-coercion`. The typed IR's route table records the coercion (`HttpParam::coercion`); the body type the
/// handler sees is the service's own and never appears.
#[derive(Clone, Debug, PartialEq)]
pub struct Coercion {
    /// the coercion's declaration, module-qualified
    pub function: String,
    /// the type the request carries
    pub accepted: Type,
    /// its failure codes
    pub codes: Vec<String>,
}

/// The coercion a handler's parameter takes, when the typed IR records one (see `Coercion`). A failure code the route's
/// `failures:` maps is answered at that status instead of 422, so it is not among `codes` (Platform 4.1).
pub fn coercion_of(route: &HttpRoute, param: &HttpParam) -> Option<Coercion> {
    let c = param.coercion.as_ref()?;
    let codes = c.codes.iter().filter(|k| !route.failures.iter().any(|(f, _)| f == *k)).cloned().collect();
    Some(Coercion { function: c.name.clone(), accepted: param.ty.clone(), codes })
}

/// The type the request carries for a parameter: its coercion's accepted type, else its own.
pub fn wire_type<'a>(route: &HttpRoute, param: &'a HttpParam) -> std::borrow::Cow<'a, Type> {
    match coercion_of(route, param) {
        Some(c) => std::borrow::Cow::Owned(c.accepted),
        None => std::borrow::Cow::Borrowed(&param.ty),
    }
}

/// A handler's (module, owner, name) from its qualified function: `m::method Book.getOrder` is (`m`, `Book`,
/// `getOrder`), `m::function release` (`m`, ``, `release`).
fn split_function(f: &str) -> (String, String, String) {
    let (module, label) = f.rsplit_once("::").unwrap_or(("", f));
    let label = label.strip_prefix("method ").or_else(|| label.strip_prefix("function ")).unwrap_or(label);
    match label.rsplit_once('.') {
        Some((owner, name)) => (module.to_string(), owner.to_string(), name.to_string()),
        None => (module.to_string(), String::new(), label.to_string()),
    }
}

/// The routes of the head as the document describes them, each named, in the table's order. A route whose handler
/// another module declares takes that module's endpoint (D-1056).
pub fn operations<'a>(prog: &'a Program, app: &'a HttpApp, shown: &HashMap<String, String>) -> Vec<Operation<'a>> {
    let mut out: Vec<Operation<'a>> = Vec::new();
    for r in &app.routes {
        let route = if r.kind == "elsewhere" { prog.http_endpoints.iter().find(|e| e.function == r.function).unwrap_or(r) } else { r };
        let (module, owner, name, id) = if matches!(route.kind.as_str(), "health" | "ready" | "metrics") {
            (String::new(), String::new(), route.kind.clone(), route.kind.clone())
        } else {
            let (m, o, n) = split_function(&route.function);
            let id = if o.is_empty() { n.clone() } else { format!("{o}.{n}") };
            (m, o, n, id)
        };
        out.push(Operation { route, id, module, owner, name });
    }
    // two operations of one name are both qualified by their module path (`shop.orders.place`)
    let mut count: HashMap<String, usize> = HashMap::new();
    for o in &out {
        *count.entry(o.id.clone()).or_default() += 1;
    }
    for o in out.iter_mut() {
        if count[&o.id] > 1 && !o.module.is_empty() {
            o.id = format!("{}.{}", shown.get(&o.module).cloned().unwrap_or_else(|| o.module.clone()), o.id);
        }
    }
    out
}

/// A template with its parameters' names left out: two templates OpenAPI counts as one path have the same.
fn path_shape(route: &HttpRoute) -> String {
    route.segments.iter().map(|s| match s { HttpSegment::Literal(l) => l.clone(), HttpSegment::Param(..) => "{}".into() }).collect::<Vec<_>>().join("/")
}

fn record(code: &str, message: String, file: &str, at: (usize, usize), endpoint: &str, route: &str, subject: &str) -> Record {
    let fields = Json::obj([("endpoint", Json::str(endpoint)), ("route", Json::str(route)), ("subject", Json::str(subject))]);
    Record::new(code, message, "PLAT-04-11", file, at.0, at.1, fields)
}

/// What the document cannot describe (Platform 4.4, `E-HTTP-006`): two routes whose templates OpenAPI counts as one
/// path while Fortis serves both (their parameters' names differ, or, with one method, their domains are disjoint),
/// and an `ApiKeys.header` or `ApiKeys.scoped` whose header name is not a constant. Each record is at the later route's
/// aspect, or at the call.
pub fn refusals(input: &Input, ops: &[Operation], docs: &HashMap<String, Docs>, found: &security::Found) -> Vec<Record> {
    let file = |m: &str| input.modules.iter().find(|x| x.ir == m).map(|x| x.file.clone()).unwrap_or_default();
    let mut out = Vec::new();
    for (j, b) in ops.iter().enumerate() {
        for a in &ops[..j] {
            if path_shape(a.route) != path_shape(b.route) || (a.route.template == b.route.template && a.route.method != b.route.method) {
                continue;
            }
            let (ra, rb) = (format!("{} {}", a.route.method, a.route.template), format!("{} {}", b.route.method, b.route.template));
            let message = if a.route.method == b.route.method {
                format!("OpenAPI cannot describe {rb} beside {ra}: OpenAPI 3.1.1 has one operation for a method and a path, and their paths differ only in their parameters; add a literal segment to one template (Platform 4.4)")
            } else {
                let names: Vec<&str> = a.route.segments.iter().filter_map(|s| if let HttpSegment::Param(n, _) = s { Some(n.as_str()) } else { None }).collect();
                format!("OpenAPI cannot describe {rb} beside {ra}: their paths differ only in the parameters' names, which OpenAPI 3.1.1 counts as one path; name the parameters as {ra} does ({}) (Platform 4.4)", names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "))
            };
            let at = docs.get(&b.module).and_then(|d| d.aspect(&b.owner, &b.name)).unwrap_or((1, 1));
            out.push(record("E-HTTP-006", message, &file(&b.module), at, &b.id, &rb, &ra));
            break;
        }
    }
    for u in &found.unnamed {
        let (_, owner, name) = split_function(&u.function);
        let at = docs.get(&u.module).and_then(|d| d.key_call(&owner, &name, u.index)).unwrap_or((u.line as usize, u.column as usize));
        let endpoint = if owner.is_empty() { name } else { format!("{owner}.{name}") };
        let message = format!("OpenAPI cannot name the header of this `{}`: its name is not a constant; give the header as a string literal or a `const` (Platform 4.4)", u.builder);
        out.push(record("E-HTTP-006", message, &file(&u.module), at, &endpoint, "", u.builder));
    }
    out
}

/// The schema of a path parameter's text: its path-type domain (Platform 4.1), exact.
fn domain_schema(d: &HttpDomain) -> J {
    match d {
        HttpDomain::Int(lo, hi) => schema::integer_text(lo.unwrap_or(i64::MIN as i128), hi.unwrap_or(i64::MAX as i128)),
        HttpDomain::Bool => J::obj().with("type", J::str("boolean")),
        HttpDomain::Enum(names) => J::obj().with("type", J::str("string")).with("enum", J::Arr(names.iter().map(J::str).collect())),
        HttpDomain::Str(lo, hi) => {
            let mut s = J::obj().with("type", J::str("string"));
            if let Some(lo) = lo.filter(|l| *l > 0) {
                s.set("minLength", J::Int(lo));
            }
            if let Some(hi) = hi {
                s.set("maxLength", J::Int(*hi));
            }
            s
        }
    }
}

/// The schema of a query value written as text (an integer, `Bool`, an enum without payloads or a `String`, through
/// any newtype), or None for a value the dispatcher reads as JSON.
fn text_schema(prog: &Program, t: &Type) -> Option<J> {
    let t = strip(t);
    match t {
        Type::Optional(i) => text_schema(prog, i),
        Type::Refined { base, lo, hi, kind } if base.package.is_empty() => {
            if let Some((l, h)) = fortis_types::types::int_types(&base.name).filter(|_| kind == "range" || kind == "exact") {
                return Some(schema::integer_text(lo.unwrap_or(l), hi.unwrap_or(h)));
            }
            if base.name == "String" && kind == "scalars" {
                return Some(domain_schema(&HttpDomain::Str(*lo, *hi)));
            }
            None
        }
        Type::Named(n) if n.package.is_empty() && prog.type_def(&n.name).is_none_or(|d| !fortis_mir::model::is_user_module(&d.module)) => {
            if let Some((l, h)) = fortis_types::types::int_types(&n.name) {
                return Some(schema::integer_text(l, h));
            }
            match n.name.as_str() {
                "Bool" => Some(J::obj().with("type", J::str("boolean"))),
                "String" | "StringView" => Some(J::obj().with("type", J::str("string"))),
                "Scalar" => Some(domain_schema(&HttpDomain::Str(Some(1), Some(1)))),
                _ => None,
            }
        }
        Type::Named(n) => {
            let d = type_def_of(prog, n)?;
            match &d.kind {
                fortis_mir::model::TypeKind::Enum { variants } if variants.iter().all(|v| v.fields.is_empty()) => {
                    Some(J::obj().with("type", J::str("string")).with("enum", J::Arr(variants.iter().map(|v| J::str(&v.name)).collect())))
                }
                fortis_mir::model::TypeKind::Newtype { repr } => text_schema(prog, repr),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The declaration a nominal type names: the one of its module, when two modules declare the name.
pub fn type_def_of<'p>(prog: &'p Program, n: &fortis_types::types::NamedT) -> Option<&'p fortis_mir::model::TypeDef> {
    let module = n.package.rsplit_once('/').map(|(_, m)| m);
    module.and_then(|m| prog.types.iter().find(|t| schema::own_name(&t.name) == n.name && t.module == m)).or_else(|| prog.type_def(&n.name))
}

/// `Form[T]`'s `T`, for a parameter of the forms kit's `Form` (Platform 4.1).
pub fn form_of(prog: &Program, t: &Type) -> Option<Type> {
    let Type::Named(n) = strip(t) else { return None };
    let is_form = n.name == "Form" && n.args.len() == 1 && prog.type_def("Form").is_none_or(|d| d.module == "fortis.web.forms" || !fortis_mir::model::is_user_module(&d.module));
    (is_form && (n.package.is_empty() || n.package.contains("fortis.web.forms"))).then(|| n.args[0].clone())
}

fn parameters(prog: &Program, route: &HttpRoute, schemas: &mut Schemas) -> Vec<J> {
    let mut out = Vec::new();
    let ordered = route.params.iter().filter(|p| p.place == "path").chain(route.params.iter().filter(|p| p.place == "query"));
    for p in ordered {
        let mut j = J::obj().with("name", J::str(&p.name)).with("in", J::str(&p.place));
        if p.place == "path" {
            j.set("required", J::Bool(true));
            let d = route.segments.iter().find_map(|s| match s { HttpSegment::Param(n, d) if *n == p.name => Some(d), _ => None });
            j.set("schema", d.map_or_else(J::obj, domain_schema));
        } else {
            j.set("required", J::Bool(!p.optional));
            let wire = wire_type(route, p);
            let inner = match strip(&wire) { Type::Optional(i) => (**i).clone(), t => t.clone() };
            if p.scalar == "never" {
                j.set("schema", J::obj().with("not", J::obj()));
            } else if let Some(s) = text_schema(prog, &inner) {
                j.set("schema", s);
            } else {
                let s = schemas.schema(&inner, p.lenient);
                j.set("content", J::obj().with("application/json", J::obj().with("schema", s)));
            }
        }
        out.push(j);
    }
    out
}

fn request_body(prog: &Program, route: &HttpRoute, schemas: &mut Schemas) -> Option<J> {
    let body: Vec<&HttpParam> = route.params.iter().filter(|p| p.place == "body").collect();
    if body.is_empty() {
        return None;
    }
    let required = !body.iter().all(|p| p.optional);
    let content = if let Some(t) = body.iter().find_map(|p| form_of(prog, &p.ty)) {
        let s = schemas.schema(&t, false);
        J::obj().with("application/x-www-form-urlencoded", J::obj().with("schema", s))
    } else if body.len() == 1 && body[0].whole {
        let wire = wire_type(route, body[0]);
        let inner = match strip(&wire) { Type::Optional(i) => (**i).clone(), t => t.clone() };
        let s = schemas.schema(&inner, body[0].lenient);
        J::obj().with("application/json", J::obj().with("schema", s))
    } else {
        let mut members = Vec::new();
        let mut names = Vec::new();
        for p in &body {
            let s = if p.scalar == "never" { J::obj().with("not", J::obj()) } else { schemas.schema(&wire_type(route, p), p.lenient) };
            members.push((p.name.clone(), s));
            if !p.optional {
                names.push(p.name.clone());
            }
        }
        J::obj().with("application/json", J::obj().with("schema", schema::object(members, names)))
    };
    Some(J::obj().with("required", J::Bool(required)).with("content", content))
}

/// The tokens of a constant written in an aspect's argument as JSON: a record literal an object, an integer literal a
/// number, `true` and `false`, anything else (a duration, a name) its text.
fn written(tokens: &[String]) -> J {
    fn value(ts: &[String], i: &mut usize) -> J {
        match ts.get(*i).map(String::as_str) {
            Some("{") => {
                *i += 1;
                let mut o = J::obj();
                while *i < ts.len() && ts[*i] != "}" {
                    if ts[*i] == "," {
                        *i += 1;
                        continue;
                    }
                    let key = ts[*i].clone();
                    *i += 2; // the key and its `:`
                    let v = value(ts, i);
                    o.set(&key, v);
                }
                *i += 1;
                o
            }
            Some(t) => {
                *i += 1;
                let mut text = t.to_string();
                // a qualified name or a call stays one text
                while *i < ts.len() && !matches!(ts[*i].as_str(), "," | "}") {
                    text.push_str(&ts[*i]);
                    *i += 1;
                }
                let digits = text.replace('_', "");
                match digits.parse::<i128>() {
                    Ok(n) if !digits.starts_with('0') || digits == "0" => J::Int(n),
                    _ if text == "true" || text == "false" => J::Bool(text == "true"),
                    _ => J::Str(text),
                }
            }
            None => J::Null,
        }
    }
    let mut i = 0;
    value(tokens, &mut i)
}

/// The document of the program's head, or the records of what it cannot describe.
pub fn document(input: &Input) -> Result<String, Vec<Record>> {
    let prog = input.program;
    let shown: HashMap<String, String> = input.modules.iter().map(|m| (m.ir.clone(), m.shown.clone())).collect();
    let docs: HashMap<String, Docs> = input.modules.iter().map(|m| (m.ir.clone(), Docs::read(&m.text))).collect();
    let ops = operations(prog, input.app, &shown);
    let found = security::found(prog);
    let refused = refusals(input, &ops, &docs, &found);
    if !refused.is_empty() {
        return Err(refused);
    }
    // the schemes an operation with `auth:` or `scopes:` names; a service none of whose routes takes either names none
    let schemes = if ops.iter().any(|o| answers::needs_caller(o.route)) { found.schemes() } else { Vec::new() };
    let mut schemas = Schemas::new(prog, &shown, &docs);
    let answers_of = answers::Context { prog, found: &found, files: input.app.files.is_some() };

    // paths: one Path Item per template, keyed in code point order; its operations in OpenAPI's order
    let mut templates: Vec<&str> = ops.iter().map(|o| o.route.template.as_str()).collect();
    templates.sort();
    templates.dedup();
    let mut paths = J::obj();
    for t in templates {
        let mut item = J::obj();
        // the Path Item's own order (OpenAPI 3.1.1 4.8.9)
        for method in ["GET", "PUT", "POST", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE"] {
            for o in ops.iter().filter(|o| o.route.template == t && o.route.method == method) {
                let op = operation(input, o, &docs, &shown, &schemes, &mut schemas, &answers_of);
                item.set(&method.to_ascii_lowercase(), op);
            }
        }
        paths.set(t, item);
    }

    let mut info = J::obj().with("title", J::str(&input.app.name)).with("version", J::str(&input.version));
    let head_module = prog.type_def(&input.app.name).map(|d| d.module.clone()).unwrap_or_default();
    if let Some(d) = docs.get(&head_module).and_then(|d| d.doc("", &input.app.name)) {
        info.set("description", J::str(d));
    }
    info.set("x-fortis-package", J::str(&input.package));

    let mut doc = J::obj().with("openapi", J::str(OPENAPI)).with("info", info).with("paths", paths);
    let host = answers::host_responses(&mut schemas, input.app.files.is_some());
    let mut components = J::obj();
    let named = schemas.finish(&mut doc);
    components.set("schemas", J::Obj(named));
    components.set("responses", J::Obj(host.iter().map(|(n, r)| (n.clone(), r.clone())).collect()));
    components.set("headers", answers::headers());
    if !schemes.is_empty() {
        components.set("securitySchemes", J::Obj(schemes.iter().map(|s| (s.name(), s.schema())).collect()));
    }
    doc.set("components", components);
    if let Some(f) = &input.app.files {
        doc.set("x-fortis-files", J::str(&f.folder));
    }
    doc.set("x-fortis-host-responses", J::Arr(host.iter().map(|(n, _)| J::str(format!("#/components/responses/{n}"))).collect()));
    Ok(doc.pretty())
}

fn operation(input: &Input, o: &Operation, docs: &HashMap<String, Docs>, shown: &HashMap<String, String>, schemes: &[security::Scheme], schemas: &mut Schemas, ctx: &answers::Context) -> J {
    let prog = input.program;
    let route = o.route;
    let mut op = J::obj().with("operationId", J::str(&o.id));
    let module_docs = docs.get(&o.module);
    if let Some(d) = module_docs.and_then(|d| d.doc(&o.owner, &o.name)) {
        op.set("description", J::str(d));
    }
    let params = parameters(prog, route, schemas);
    if !params.is_empty() {
        op.set("parameters", J::Arr(params));
    }
    if let Some(b) = request_body(prog, route, schemas) {
        op.set("requestBody", b);
    }
    op.set("responses", answers::responses(ctx, o, schemas));
    if answers::needs_caller(route) {
        // each alternative lists the endpoint's scopes (design-auth 2.3.5; X-1417)
        op.set("security", security::requirement(schemes, &route.scopes));
    }
    if route.kind == "handler" {
        let module = shown.get(&o.module).cloned().unwrap_or_else(|| o.module.clone());
        let decl = if o.owner.is_empty() { o.name.clone() } else { format!("{}.{}", o.owner, o.name) };
        op.set("x-fortis-handler", J::str(format!("{module}.{decl}")));
        let args = module_docs.map(|d| d.arguments(&o.owner, &o.name)).unwrap_or_default();
        if route.auth.is_some() {
            let rule = args.iter().find(|(k, _)| k == "auth").map(|(_, v)| v.join("")).unwrap_or_else(|| answers::rule_text(route));
            op.set("x-fortis-auth", J::str(rule));
        }
        if let Some((_, limits)) = args.iter().find(|(k, _)| k == "limits") {
            op.set("x-fortis-limits", written(limits));
        }
    }
    op
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handler_is_named_by_its_declaration() {
        assert_eq!(split_function("shop.main::method Book.getOrder"), ("shop.main".into(), "Book".into(), "getOrder".into()));
        assert_eq!(split_function("main::function release"), ("main".into(), String::new(), "release".into()));
    }

    #[test]
    fn a_written_limit_is_an_object_of_its_entries() {
        let ts: Vec<String> = "{ bodyBytes : 65_536 , timeout : 5s , rate : { requests : 5 , per : 1min } }".split(' ').map(String::from).collect();
        assert_eq!(written(&ts).line(), "{\"bodyBytes\": 65536, \"timeout\": \"5s\", \"rate\": {\"requests\": 5, \"per\": \"1min\"}}");
    }
}
