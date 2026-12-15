//! The `application` head's validator (Platform 2.3; v0.3 R2, X-895), a port of `checker/heads.py`'s `validate`.
//!
//! The head's schema and its elaboration are fortis-di's `application`; what the generated code cannot say is judged
//! here, over the declarations once they are loaded: the state is a class or enum and `Shareable` (LR 12.7), every
//! route is a method of the state's type or a function or a route group, and every readiness check is a method of
//! the state's type taking only `self` and returning `Bool`. Names the module cannot see are the resolver's.

use fortis_di::application::{Head, Ref, RULE};
use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{declarations, N};

use crate::decls::{named_of_decl, Decl, DeclChecker};
use crate::types::Type;

fn tok(kind: Kind, text: &str, line: usize, col: usize) -> Token {
    Token { generated: None, rewritten: "", kind, text: text.to_string(), line, col, interps: vec![], closes_type_args: false, holes: Default::default() }
}

fn upper(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase())
}

fn fields(application: &str, entry: &str, candidates: Vec<String>) -> Json {
    Json::obj([("application", Json::str(application)), ("entry", Json::str(entry)), ("candidates", Json::strs(candidates))])
}

const JOB_ENTRY: &str = "a job is a function or a method of the state's type that carries `@job` or `@schedule` of `fortis.jobs`, or an aspect that specialises one (Platform 2.3, 5.5)";

/// The host's job family a schema's counter may not take in a head that lists jobs (X-1410).
const JOB_COUNTER: &str = "job_runs_total";

const ENDPOINT: &str = "a route is an endpoint, a function or a method of the state's type that carries `@get`, `@post`, `@put`, `@patch` or `@delete`, or an aspect that specialises one (Platform 2.3, 4.1; D-1136)";

fn kind_name(kind: &str) -> String {
    match kind {
        "interface" => "an interface".into(),
        "error" => "an error".into(),
        "type" => "a newtype".into(),
        "mixin" => "a mixin".into(),
        "func" => "a function".into(),
        "const" => "a constant".into(),
        "contract" => "a contract".into(),
        "aspect" => "an aspect".into(),
        "observation" => "an observation schema".into(),
        "enum" => "an enum".into(),
        k => format!("a {k}"),
    }
}

/// The `application` heads of a module tree (the elaborated text keeps them where they are written), read from
/// their `headEntry` nodes (X-891).
pub fn heads_of_tree(mtree: N) -> Vec<Head> {
    fortis_di::application::heads_of_tree(mtree).into_iter().map(|(h, _)| h).collect()
}

/// Two routes the head lists from different entries of `routes:` that match one request are `E-HTTP-001`
/// (Platform 4.1, PLAT-04-09; X-901), by the HTTP kit's own rule; a port of checker/heads.py `route_conflicts`.
pub fn route_conflicts<'a>(ty: &mut crate::typer::Typer<'a>, mtree: N<'a>) {
    for d in declarations(mtree).iter().filter(|d| d.kind == "head" && fortis_di::application::is_application(d.node)) {
        let entry = d.node.child_nodes("headEntry").into_iter().find(|e| e.direct_tokens().first().is_some_and(|k| k.text == "routes"));
        let (h, _) = fortis_di::application::head_of_node(d.node, d.exported);
        endpoint_receivers(ty, &h);
        let Some(list) = entry.and_then(|e| e.child_node("headList")) else { continue };
        let head = fortis_di::application::head_of_node(d.node, d.exported).0;
        ty.http_head_routes(list.child_nodes("constExpr"), &head);
    }
}

/// Why a route's receiver is refused (R4, DQ7; X-933, D-1027).
const READS_STATE: &str = "a route reads the state through `self`, which every request shares, and changes it only through a `Mutex` or an atomic field (12.7; Platform 2.3; R4, DQ7)";

/// An endpoint of the state's type (a method carrying the HTTP kit's aspect) that takes `editable self` or `owned self`
/// is E-APP-002 where it is declared, so no route group can serve it (R4, DQ7; X-933, D-1027); a port of
/// checker/heads.py `endpoint_receivers`. One the head lists itself is reported at its entry (`check_route`).
fn endpoint_receivers<'a>(ty: &mut crate::typer::Typer<'a>, h: &Head) {
    let Some(sref) = h.state.as_ref() else { return };
    let Some(state) = ty.dc.table.get(&sref.text()).cloned() else { return };
    if state.kind != "class" && state.kind != "enum" {
        return;
    }
    let short = sref.parts.last().cloned().unwrap_or_default();
    let listed: Vec<String> = h.routes.iter().filter(|r| r.parts.len() >= 2 && r.parts[r.parts.len() - 2] == short).map(|r| r.parts[r.parts.len() - 1].clone()).collect();
    let candidates = methods_of(&state);
    for (name, sig) in state.methods.iter() {
        let receiver = match sig.receiver.as_deref() {
            None | Some("self") => continue,
            Some(r) => r.to_string(),
        };
        if listed.contains(name) || !sig.aspects.iter().any(|u| ty.kit_application(*u).is_some()) {
            continue;
        }
        let Some(node) = sig.node else { continue };
        let Some(at) = node.tokens().into_iter().find(|t| t.text == *name) else { continue };
        ty.dc.rec(
            "E-APP-002",
            format!("the endpoint {}.{name} takes `{receiver}`: {READS_STATE}", state.name),
            RULE,
            Some(at),
            fields(&h.name, "routes", candidates.clone()),
            "violated",
        );
    }
}

fn same(a: &Decl, b: &Decl) -> bool {
    a.name == b.name && a.module == b.module && a.package == b.package
}

fn methods_of(d: &Decl) -> Vec<String> {
    let mut v: Vec<String> = d.methods.iter().filter(|(_, s)| s.receiver.is_some()).map(|(n, _)| n.clone()).collect();
    v.sort();
    v
}

/// Is `r` written `Type.method` (or `alias.Type.method`)?
fn method_form(r: &Ref) -> bool {
    (r.parts.len() == 2 && upper(&r.parts[0])) || r.parts.len() == 3
}

fn mentions(t: &Type, st: &Type) -> bool {
    let Type::Named(s) = st else { return false };
    match t {
        Type::Named(n) => (n.name == s.name && n.package == s.package && n.origin == s.origin) || n.args.iter().any(|a| mentions(a, st)),
        Type::Refined { base, .. } => mentions(&Type::Named(base.clone()), st),
        Type::Optional(inner) => mentions(inner, st),
        Type::Loan { inner, .. } => mentions(inner, st),
        _ => false,
    }
}

fn is_bool(t: &Type) -> bool {
    matches!(t, Type::Named(n) if n.name == "Bool" && n.args.is_empty())
}

impl<'a> DeclChecker<'a> {
    fn lookup(&self, key: &str) -> Option<std::rc::Rc<Decl<'a>>> {
        self.table.get(key).cloned()
    }

    /// The declaration a `Type.method` entry's type names and the method name, or none and the function's key.
    fn target(&self, r: &Ref) -> (Option<std::rc::Rc<Decl<'a>>>, String) {
        match r.parts.len() {
            1 => (None, r.parts[0].clone()),
            2 if upper(&r.parts[0]) => (self.lookup(&r.parts[0]), r.parts[1].clone()),
            2 => (None, r.text()),
            _ => (self.lookup(&format!("{}.{}", r.parts[0], r.parts[1])), r.parts[2].clone()),
        }
    }

    /// What the generated code cannot say (Platform 2.3), for every `application` head of the module.
    pub fn validate_heads(&mut self, mtree: N) {
        for h in heads_of_tree(mtree) {
            if let Some(c) = h.caller.clone() {
                self.check_caller(&h, &c);
            }
            let Some(sref) = h.state.clone() else { continue };
            let mut counters: Vec<(String, String, String, String)> = Vec::new();
            for r in &h.metrics {
                self.check_metric(&h, r, &mut counters);
            }
            let Some(state) = self.lookup(&sref.text()) else { continue };
            if state.kind == "unknown" {
                continue;
            }
            let at = tok(Kind::Upper, &sref.text(), sref.line, sref.col);
            if state.kind != "class" && state.kind != "enum" {
                self.rec(
                    "E-APP-002",
                    format!("`state: {}` names {}: the state of the application {} is a class or enum, whose methods are its routes (Platform 2.3)", sref.text(), kind_name(&state.kind), h.name),
                    RULE,
                    Some(&at),
                    fields(&h.name, "state", vec![]),
                    "violated",
                );
                continue;
            }
            let st = named_of_decl(&state, vec![]);
            if !self.is_shareable(&st) {
                self.rec(
                    "E-ASY-003",
                    format!("the state of the application {}, {}, is not Shareable: every request is a task on a host thread, so the state crosses to it (12.7; R1, X-886)", h.name, sref.text()),
                    "LANG-12-05",
                    Some(&at),
                    Json::obj([("offending_statement", Json::str(format!("state: {}", sref.text()))), ("rule_reference", Json::str("12.7"))]),
                    "violated",
                );
            }
            for r in &h.routes {
                self.check_route(&h, &state, &st, r);
            }
            for r in &h.readiness {
                self.check_readiness(&h, &state, r);
            }
            for r in &h.jobs {
                self.check_job_entry(&h, &state, &st, r);
            }
        }
    }

    /// A `jobs:` entry names a method of the state's type taking `self`, or a function that takes no parameter of the
    /// state's type, carrying a job aspect (E-APP-002 at the entry; Platform 2.3, 5.5; X-1410). Its signature is the
    /// job kit's (E-JOB-002). A port of checker/heads.py `_check_job_entry`.
    fn check_job_entry(&mut self, h: &Head, state: &Decl<'a>, st: &Type, r: &Ref) {
        let (owner, member) = self.target(r);
        let at = tok(if upper(&r.parts[0]) { Kind::Upper } else { Kind::Lower }, &r.parts[0], r.line, r.col);
        if owner.is_some() || method_form(r) {
            let Some(owner) = owner else { return };
            let f = fields(&h.name, "jobs", methods_of(state));
            if !same(&owner, state) {
                let msg = format!("the job `{}` is a method of {}, not of the state's type {}: a job is a method of the state's type or a function (Platform 2.3, 5.5)", r.text(), owner.name, state.name);
                self.rec("E-APP-002", msg, RULE, Some(&at), f, "violated");
                return;
            }
            let sig = state.methods.get(&member);
            if sig.map_or(true, |s| s.receiver.is_none()) {
                let what = if sig.is_some() { "an associated function" } else { "no method" };
                let msg = format!("`{}` is {what} of {}: a job listed as `Type.method` is a method of the state's type taking `self` (Platform 2.3, 5.5)", r.text(), state.name);
                self.rec("E-APP-002", msg, RULE, Some(&at), f, "violated");
            } else if !self.carries_job(state, sig.map(|s| s.aspects.as_slice()).unwrap_or(&[])) {
                self.rec("E-APP-002", format!("the job `{}` carries no aspect of the job kit: {JOB_ENTRY}", r.text()), RULE, Some(&at), f, "violated");
            }
            return;
        }
        let Some(d) = self.lookup(&member) else { return };
        if d.kind == "unknown" {
            return;
        }
        if d.kind != "func" {
            self.rec("E-APP-002", format!("the job `{}` names {}: {JOB_ENTRY}", r.text(), kind_name(&d.kind)), RULE, Some(&at), fields(&h.name, "jobs", vec![]), "violated");
            return;
        }
        let taken = d.sig.as_ref().and_then(|s| s.params.iter().find(|(_, t, _)| mentions(t, st)).map(|(n, _, _)| n.clone()));
        if let Some(pn) = taken {
            let msg = format!("the job `{}` takes `{pn}`, of the state's type: a job that uses the state is a method of {}, so that `self` is the shared state (Platform 2.3, 5.5)", r.text(), state.name);
            self.rec("E-APP-002", msg, RULE, Some(&at), fields(&h.name, "jobs", vec![]), "violated");
            return;
        }
        if !self.carries_job(&d, &d.aspects) {
            self.rec("E-APP-002", format!("the job `{}` carries no aspect of the job kit: {JOB_ENTRY}", r.text()), RULE, Some(&at), fields(&h.name, "jobs", vec![]), "violated");
        }
    }

    /// Whether `d` may be a job: one of its aspect `uses` applies the job kit's `job` or `schedule`, through any
    /// specialisation, or names an aspect this module cannot resolve (unknown, never a refusal); a port of
    /// checker/heads.py `_carries_job`.
    fn carries_job(&self, d: &Decl<'a>, uses: &[N<'a>]) -> bool {
        uses.iter().any(|u| {
            let Some(nm) = u.direct_tokens().get(1).map(|t| t.text.clone()) else { return true };
            let mut cur = self.decl_in_module(&d.module, &nm);
            if cur.is_none() {
                return true;
            }
            let mut seen: Vec<String> = Vec::new();
            while let Some(c) = cur.clone() {
                if c.kind != "aspect" || seen.contains(&c.name) {
                    break;
                }
                seen.push(c.name.clone());
                if c.module == "fortis.jobs" && (c.name == "job" || c.name == "schedule") {
                    return true;
                }
                let Some(a) = c.aspect.as_ref() else { break };
                let Some((bname, _, _)) = a.base.clone() else { break };
                cur = a.base_decl.borrow().clone().or_else(|| self.decl_in_module(&c.module, &bname));
            }
            cur.is_none()
        })
    }

    /// `caller:` names a class or enum implementing `fortis.security`'s `Identity` (R19, AQ2; X-929).
    fn check_caller(&mut self, h: &Head, c: &Ref) {
        let Some(d) = self.lookup(&c.text()) else { return };
        if d.kind == "unknown" {
            return;
        }
        let identity = (d.kind == "class" || d.kind == "enum")
            && d.implements.iter().any(|i| {
                i.name == "Identity" && self.resolve_type(&Type::Named(i.clone()), None).is_some_and(|r| r.module == "fortis.security" || r.module == "fortis.http.server")
            });
        if !identity {
            let at = tok(Kind::Upper, c.parts.last().map_or("", |s| s.as_str()), c.line, c.col);
            self.rec(
                "E-APP-002",
                format!(
                    "`caller: {}` names {} that does not implement Identity: the caller is the application's class or enum implementing Identity, which its endpoints take as `who` (Platform 2.3, 4.1; AQ2, X-929)",
                    c.text(),
                    kind_name(&d.kind)
                ),
                RULE,
                Some(&at),
                fields(&h.name, "caller", vec![]),
                "violated",
            );
        }
    }

    fn check_route(&mut self, h: &Head, state: &Decl<'a>, st: &Type, r: &Ref) {
        let (owner, member) = self.target(r);
        let at = tok(if upper(&r.parts[0]) { Kind::Upper } else { Kind::Lower }, &r.parts[0], r.line, r.col);
        if owner.is_some() || method_form(r) {
            let Some(owner) = owner else { return };
            if !same(&owner, state) {
                self.rec(
                    "E-APP-002",
                    format!("the route `{}` is a method of {}, not of the state's type {}: a route is a method of the state's type or a function (Platform 2.3; MM-Q2)", r.text(), owner.name, state.name),
                    RULE,
                    Some(&at),
                    fields(&h.name, "routes", methods_of(state)),
                    "violated",
                );
                return;
            }
            let sig = state.methods.get(&member);
            if sig.map_or(true, |s| s.receiver.is_none()) {
                let what = if sig.is_some() { "an associated function" } else { "no method" };
                self.rec(
                    "E-APP-002",
                    format!("`{}` is {what} of {}: a route listed as `Type.method` is a method of the state's type taking `self` (Platform 2.3; MM-Q2)", r.text(), state.name),
                    RULE,
                    Some(&at),
                    fields(&h.name, "routes", methods_of(state)),
                    "violated",
                );
            } else if let Some(receiver) = sig.and_then(|s| s.receiver.as_deref()).filter(|r| *r != "self") {
                self.rec("E-APP-002", format!("`{}` takes `{receiver}`: {READS_STATE}", r.text()), RULE, Some(&at), fields(&h.name, "routes", methods_of(state)), "violated");
            } else if !self.carries_http(state, sig.map(|s| s.aspects.as_slice()).unwrap_or(&[])) {
                self.rec("E-APP-002", format!("the route `{}` carries no aspect of the HTTP kit: {ENDPOINT}", r.text()), RULE, Some(&at), fields(&h.name, "routes", methods_of(state)), "violated");
            }
            return;
        }
        let Some(d) = self.lookup(&member) else { return };
        if d.kind == "unknown" || d.kind == "const" {
            return; // unknown: the resolver's; a constant: a route group (`Routes`), whose members the HTTP kit checks (R10)
        }
        if d.kind != "func" {
            self.rec(
                "E-APP-002",
                format!("the route `{}` names {}: a route is a function, a method of the state's type or a route group (Platform 2.3)", r.text(), kind_name(&d.kind)),
                RULE,
                Some(&at),
                fields(&h.name, "routes", vec![]),
                "violated",
            );
            return;
        }
        let taken = d.sig.as_ref().and_then(|s| s.params.iter().find(|(_, t, _)| mentions(t, st)).map(|(n, _, _)| n.clone()));
        if let Some(pn) = taken {
            self.rec(
                "E-APP-002",
                format!("the route `{}` takes `{pn}`, of the state's type: a route that uses the state is a method of {}, so that `self` is the shared state (Platform 2.3; MM-Q2)", r.text(), state.name),
                RULE,
                Some(&at),
                fields(&h.name, "routes", vec![]),
                "violated",
            );
            return;
        }
        if !self.carries_http(&d, &d.aspects) {
            self.rec("E-APP-002", format!("the route `{}` carries no aspect of the HTTP kit: {ENDPOINT}", r.text()), RULE, Some(&at), fields(&h.name, "routes", vec![]), "violated");
        }
    }

    /// Whether the route `d` may be an endpoint (D-1136): one of its aspect `uses` applies the HTTP kit's `http`, or
    /// names an aspect this module cannot resolve (unknown, never a refusal). A route with no aspect, or with only other
    /// aspects, is not one. Each name is read in the module that declares it; a port of checker/heads.py
    /// `_carries_http`.
    fn carries_http(&self, d: &Decl<'a>, uses: &[N<'a>]) -> bool {
        uses.iter().any(|u| {
            let Some(nm) = u.direct_tokens().get(1).map(|t| t.text.clone()) else { return true };
            let mut cur = self.decl_in_module(&d.module, &nm);
            if cur.is_none() {
                return true;
            }
            let mut seen: Vec<String> = Vec::new();
            while let Some(c) = cur.clone() {
                if c.kind != "aspect" || seen.contains(&c.name) {
                    break;
                }
                seen.push(c.name.clone());
                let Some(a) = c.aspect.as_ref() else { break };
                let Some((bname, _, _)) = a.base.clone() else { break };
                cur = a.base_decl.borrow().clone().or_else(|| self.decl_in_module(&c.module, &bname));
            }
            cur.is_none_or(|c| c.kind == "aspect" && c.name == "http" && c.module == "fortis.http.server")
        })
    }

    /// A `metrics:` entry (X-930): an observation schema whose every field is a label with a finite domain known at
    /// check, so `/metrics` never holds an unbounded series. A name the module cannot see is the resolver's.
    fn check_metric(&mut self, h: &Head, r: &Ref, counters: &mut Vec<(String, String, String, String)>) {
        let Some(d) = self.lookup(&r.text()) else { return };
        let at = tok(Kind::Upper, &r.parts[r.parts.len() - 1], r.line, r.col);
        if d.kind == "unknown" {
            return;
        }
        if d.kind != "observation" {
            self.rec(
                "E-APP-004",
                format!("`metrics:` lists `{}`, which names {}: an entry is an observation schema, whose `record` the registry counts (Platform 2.3; X-930)", r.text(), kind_name(&d.kind)),
                RULE,
                Some(&at),
                fields(&h.name, "metrics", vec![]),
                "violated",
            );
            return;
        }
        let counter = format!("{}_total", crate::literals::snake_case(&d.name));
        if !h.jobs.is_empty() && counter == JOB_COUNTER {
            self.rec(
                "E-APP-004",
                format!("the metric `{}` is counted as `{counter}`, the host's own counter of the application's job runs: name the schema otherwise (Platform 5.5, 6.6; X-1410)", r.text()),
                RULE,
                Some(&at),
                fields(&h.name, "metrics", vec![]),
                "violated",
            );
            return;
        }
        if counter.starts_with("http_") || counter == "telemetry_spans_dropped_total" {
            let reserved = if counter.starts_with("http_") { "`http_` families" } else { "`telemetry_spans_dropped_total` counter" };
            self.rec(
                "E-APP-004",
                format!("the metric `{}` is counted as `{counter}`, a name of the host's own {reserved}: name the schema otherwise (Platform 6.6; D-1137)", r.text()),
                RULE,
                Some(&at),
                fields(&h.name, "metrics", vec![]),
                "violated",
            );
            return;
        }
        if let Some((_, module, name, text)) = counters.iter().find(|(c, _, _, _)| *c == counter) {
            if (module.as_str(), name.as_str()) != (d.module.as_str(), d.name.as_str()) {
                let msg = format!(
                    "the metrics `{text}` and `{}` are both counted as `{counter}`, so their events would be one series: name one of the schemas otherwise (Platform 6.6; D-1137)",
                    r.text()
                );
                self.rec("E-APP-004", msg, RULE, Some(&at), fields(&h.name, "metrics", vec![]), "violated");
                return;
            }
        } else {
            counters.push((counter.clone(), d.module.clone(), d.name.clone(), r.text()));
        }
        let mut labels: Vec<(String, String)> = Vec::new();
        for (fname, (ft, _)) in d.obs_fields.iter() {
            if !self.finite_label(ft) {
                self.rec(
                    "E-APP-004",
                    format!(
                        "the metric `{}` has the label `{fname}: {}`, whose values are not a finite set known at check: a label is Bool, an enum without payloads or an integer type refined to at most 64 values (Platform 6.6; X-930)",
                        r.text(),
                        ft.show()
                    ),
                    RULE,
                    Some(&at),
                    fields(&h.name, "metrics", vec![]),
                    "violated",
                );
                return;
            }
            let label = crate::literals::snake_case(fname);
            if let Some((_, first)) = labels.iter().find(|(l, _)| *l == label) {
                let msg = format!("the metric `{}` has the fields `{first}` and `{fname}`, both the label `{label}`: name one of them otherwise (Platform 6.6; D-1137)", r.text());
                self.rec("E-APP-004", msg, RULE, Some(&at), fields(&h.name, "metrics", vec![]), "violated");
                return;
            }
            labels.push((label, fname.clone()));
        }
    }

    /// A metric label's type (X-930): `Bool`, an enum without type parameters whose variants carry no payload, or an
    /// integer type whose refinement leaves at most 64 values; never optional.
    pub fn finite_label(&self, t: &Type) -> bool {
        match crate::types::strip(t) {
            Type::Refined { base, lo, hi, kind } => {
                let Some((tlo, thi)) = crate::types::int_types(&base.name) else { return false };
                if kind != "range" {
                    return false;
                }
                let lo = lo.map_or(tlo, |l| l.max(tlo));
                let hi = hi.map_or(thi, |h| h.min(thi));
                hi - lo + 1 <= 64
            }
            Type::Named(n) => {
                if !n.args.is_empty() {
                    return false;
                }
                if n.name == "Bool" && n.package.is_empty() {
                    return true;
                }
                let s = crate::types::strip(t).clone();
                self.resolve_type(&s, None).is_some_and(|d| d.kind == "enum" && d.type_params.is_empty() && d.variants.values().all(|p| p.is_empty()))
            }
            _ => false,
        }
    }

    fn check_readiness(&mut self, h: &Head, state: &Decl<'a>, r: &Ref) {
        let (owner, member) = self.target(r);
        let at = tok(if upper(&r.parts[0]) { Kind::Upper } else { Kind::Lower }, &r.parts[0], r.line, r.col);
        let f = fields(&h.name, "readiness", methods_of(state));
        if owner.is_none() && !method_form(r) {
            if self.lookup(&member).map_or(true, |d| d.kind == "unknown") {
                return;
            }
            self.rec(
                "E-APP-003",
                format!("the readiness check `{}` is not a method of the state's type: `/ready` asks the state, so a check is written `{}.method` (Platform 2.3; MM-R10)", r.text(), state.name),
                RULE,
                Some(&at),
                f,
                "violated",
            );
            return;
        }
        let Some(owner) = owner else { return };
        if !same(&owner, state) {
            self.rec(
                "E-APP-003",
                format!("the readiness check `{}` is a method of {}, not of the state's type {} (Platform 2.3; MM-R10)", r.text(), owner.name, state.name),
                RULE,
                Some(&at),
                f,
                "violated",
            );
            return;
        }
        let ok = state.methods.get(&member).is_some_and(|s| s.receiver.as_deref() == Some("self") && s.params.is_empty() && is_bool(&s.ret) && !s.modifiers.iter().any(|m| m == "async"));
        if !ok {
            self.rec(
                "E-APP-003",
                format!("the readiness check `{}` is not `func {member}(self) Bool` (`try` allowed): `/ready` calls it on the state and answers 503 unless it gives true (Platform 2.3; MM-R10)", r.text()),
                RULE,
                Some(&at),
                f,
                "violated",
            );
        }
    }
}
