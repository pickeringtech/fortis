//! The job kit's validator, the typer's side (Platform 5.5; v1.1, X-1410), a port of `checker/jobs.py`.
//!
//! The kit declares its aspects `job` and `schedule` in `fortis.jobs`; the generic aspect rules of LR 11.8 type each
//! application, and the HTTP kit's conversion (`http_limit_record`) turns `retry:`'s record into a `Retry`. This module
//! adds the kit's own rules: `E-JOB-001`, an application's values (a schedule's one of `every:` and `cron:`, whole
//! seconds, a cron text by `fortis_runtime::cron`, positive durations, constants), and `E-JOB-002`, the function's
//! signature (one payload of the program's own `Codec` class or enum for a `@job`, none for a `@schedule`, besides
//! `self`, one `TaskContext` and its queues; `Void`; one job aspect and no HTTP one). It also judges, for the head's
//! validator, every `Queue[T]` and `TaskContext` the head's routes and jobs take (`E-APP-005`). Both checkers run
//! tests/cases/jobs/aspects.json and tests/cases/heads/jobs.json.

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;

use super::*;
use crate::decls::{DeclRef, Sig};
use crate::types::*;

pub const KIT: &str = "fortis.jobs";
const RULE: &str = "PLAT-05-06";
const SECOND: i128 = 1_000_000_000;
/// a `Retry`'s defaults (the kit's declaration)
const BACKOFF: i128 = SECOND;
const MAX_BACKOFF: i128 = 600 * SECOND;

fn peel(t: &Type) -> &Type {
    let mut t = strip(t);
    while let Type::Optional(inner) = t {
        t = strip(inner);
    }
    t
}

fn shown(e: Option<N>) -> String {
    e.map(|e| e.tokens().iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

/// One job the head lists, as the validator accepted it: its entry's token, label, signature, aspect and payload.
pub struct ListedJob<'a> {
    pub at: Token,
    pub label: String,
    pub sig: Sig<'a>,
    pub aspect: String,
    pub payload: Option<Type>,
}

impl<'a> Typer<'a> {
    /// The kit's `job` or `schedule` declaration the aspect `u` applies, through any specialisation.
    pub fn job_kit_aspect(&self, u: N<'a>) -> Option<DeclRef<'a>> {
        let nm = u.direct_tokens().get(1)?.text.clone();
        let mut d = self.dc.table.get(&nm).cloned();
        let mut seen: Vec<String> = Vec::new();
        while let Some(cur) = d.clone() {
            if cur.kind != "aspect" || seen.contains(&cur.name) {
                return None;
            }
            seen.push(cur.name.clone());
            if cur.module == KIT && (cur.name == "job" || cur.name == "schedule") {
                return Some(cur);
            }
            let a = cur.aspect.as_ref()?;
            let (bname, _, _) = a.base.clone()?;
            d = a.base_decl.borrow().clone().or_else(|| self.dc.table.get(&bname).cloned());
        }
        None
    }

    fn job_rec(&mut self, code: &str, msg: String, tok: &Token, job: &str, prop: &str, subject: &str) {
        self.rec(code, msg, RULE, tok, Json::obj([("job", Json::str(job)), ("property", Json::str(prop)), ("subject", Json::str(subject))]));
    }

    fn job_is_null(&self, e: Option<N<'a>>) -> bool {
        e.is_none_or(|e| self.http_limit_value(e).tokens().iter().map(|t| t.text.as_str()).collect::<Vec<_>>() == ["null"])
    }

    /// A constant string's text: a literal, or a constant initialised with one.
    fn job_text(&self, e: N<'a>) -> Option<String> {
        let v = self.http_limit_value(e);
        let ts: Vec<&Token> = v.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
        if ts.len() == 1 { super::http::decoded_literal(ts[0]) } else { None }
    }

    /// E-JOB-001 for one application of `job` or `schedule` (Platform 5.5).
    fn job_check_values(&mut self, label: &str, nm: &Token, aspect: &str, bound: &BTreeMap<String, (Option<N<'a>>, Env)>) {
        let arg = |pn: &str| bound.get(pn).and_then(|(e, _)| *e);
        let at = |e: Option<N<'a>>| e.and_then(|e| e.tokens().first().map(|t| (*t).clone())).unwrap_or_else(|| nm.clone());
        let bad = |me: &mut Self, msg: String, e: Option<N<'a>>, prop: &str| {
            me.job_rec("E-JOB-001", format!("{label}: {msg} (Platform 5.5)"), &at(e), label, prop, &shown(e));
        };
        if aspect == "schedule" {
            let (every_e, cron_e) = (arg("every"), arg("cron"));
            let (every_set, cron_set) = (!self.job_is_null(every_e), !self.job_is_null(cron_e));
            if every_set == cron_set {
                let which = if every_set { "both `every:` and `cron:`" } else { "neither `every:` nor `cron:`" };
                bad(self, format!("a schedule names exactly one of `every:` and `cron:`; `@schedule` here has {which}"), if every_set { cron_e } else { None }, "schedule");
            } else if every_set {
                match self.http_constant_duration(every_e.unwrap(), &[]) {
                    None => bad(self, "`every:` is a constant duration".into(), every_e, "every"),
                    Some(d) if d < SECOND || d % SECOND != 0 => {
                        bad(self, format!("`every:` is a duration of whole seconds, at least 1s; `{}` is not", shown(every_e)), every_e, "every")
                    }
                    _ => {}
                }
            } else {
                match self.job_text(cron_e.unwrap()) {
                    None => bad(self, "`cron:` is a string literal or a constant one".into(), cron_e, "cron"),
                    Some(text) => {
                        if let Some((field, why)) = fortis_runtime::cron::check(&text) {
                            self.job_rec("E-JOB-001", format!("{label}: {why} (Platform 5.5)"), &at(cron_e), label, "cron", &field);
                        }
                    }
                }
            }
        }
        let timeout_e = arg("timeout");
        if !self.job_is_null(timeout_e) && self.http_constant_duration(timeout_e.unwrap(), &[]).is_none_or(|d| d <= 0) {
            bad(self, "`timeout:` is a positive constant duration".into(), timeout_e, "timeout");
        }
        if let Some(e) = arg("retry") {
            self.job_check_retry(label, nm, e);
        }
        for pn in ["concurrency", "queue"] {
            if let Some(e) = arg(pn) {
                if self.http_constant_int(e).is_none() {
                    bad(self, format!("`{pn}:` is a constant integer"), Some(e), pn);
                }
            }
        }
    }

    /// The fields `retry:` gives, or None for a value that is no `Retry` record, constructor or `Retry.default()`.
    pub fn job_retry_fields(&self, e: N<'a>) -> Option<Vec<(String, N<'a>)>> {
        let v = self.http_limit_value(e);
        let texts: Vec<String> = v.tokens().iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).map(|t| t.text.clone()).collect();
        if texts.len() >= 3 && texts[texts.len() - 3..] == ["default", "(", ")"] && (texts.len() == 5 || texts.len() == 7) {
            return Some(vec![]); // `Retry.default()` or `alias.Retry.default()`
        }
        let kids = v.kids();
        let constructor = kids.len() >= 3
            && kids[0].node().is_some_and(|n| n.name() == "typeRef")
            && kids[1].tok().is_some_and(|t| t.text == "(")
            && kids.last().and_then(|k| k.tok()).is_some_and(|t| t.text == ")");
        if v.name() != "recordLit" && !constructor && texts.first().is_none_or(|t| t != "{") {
            return None;
        }
        Some(super::http::limit_fields(v))
    }

    /// `retry:`'s values: constant, `backoff` and `maxBackoff` positive and in order.
    fn job_check_retry(&mut self, label: &str, nm: &Token, e: N<'a>) {
        let bad = |me: &mut Self, msg: &str, e: N<'a>, prop: &str| {
            let at = e.tokens().first().map(|t| (*t).clone()).unwrap_or_else(|| nm.clone());
            me.job_rec("E-JOB-001", format!("{label}: {msg} (Platform 5.5)"), &at, label, prop, &shown(Some(e)));
        };
        let Some(fields) = self.job_retry_fields(e) else {
            bad(self, "`retry:` is a constant record, `{ attempts: 3, backoff: 2s }`", e, "retry");
            return;
        };
        let given = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| *v);
        if let Some(a) = given("attempts") {
            if self.http_constant_int(a).is_none() {
                bad(self, "`attempts` is a constant integer", a, "attempts");
            }
        }
        let mut durations: Vec<Option<i128>> = Vec::new();
        for (key, default) in [("backoff", BACKOFF), ("maxBackoff", MAX_BACKOFF)] {
            let Some(v) = given(key) else {
                durations.push(Some(default));
                continue;
            };
            match self.http_constant_duration(v, &[]) {
                Some(d) if d > 0 => durations.push(Some(d)),
                _ => {
                    bad(self, &format!("`{key}` is a positive constant duration"), v, key);
                    durations.push(None);
                }
            }
        }
        if let [Some(backoff), Some(max)] = durations[..] {
            if backoff > max {
                let culprit = given("backoff").or_else(|| given("maxBackoff")).unwrap_or(e);
                bad(self, "`backoff` is at most `maxBackoff` (10min unless written)", culprit, "backoff");
            }
        }
    }

    /// Whether `t` is the kit's class `name` (`TaskContext`, `Queue`).
    pub fn job_kit_class(&self, t: &Type, name: &str) -> bool {
        self.decl_of(peel(t)).is_some_and(|d| d.module == KIT && d.name == name)
    }

    /// A payload's type: a class or enum of the program (not the standard library), without type arguments,
    /// implementing `Encodable` and `Decodable`.
    fn job_payload_ok(&self, t: &Type) -> bool {
        let Type::Named(n) = strip(t) else { return false };
        if !n.args.is_empty() {
            return false;
        }
        let Some(d) = self.decl_of(t) else { return false };
        if !(d.kind == "class" || d.kind == "enum") || !d.type_params.is_empty() || self.dc.std_module_name(&d.module) {
            return false;
        }
        self.dc.implements(t, "Encodable") && self.dc.implements(t, "Decodable")
    }

    /// What a parameter that is no job's own is, for the record.
    fn job_param_kind(&self, t: &Type) -> String {
        let p = peel(t);
        if self.kit_iface(p, &["Identity"]).is_some() {
            return "a caller".into();
        }
        if let Some(d) = self.decl_of(p) {
            if d.module == super::http::KIT && matches!(d.name.as_str(), "RequestContext" | "Logger" | "Session") {
                return format!("a {}", d.name);
            }
        }
        if self.is_authority(p) {
            return "a capability or authority".into();
        }
        "a value no run is given".into()
    }

    /// E-JOB-002 for a function carrying `job` or `schedule` (Platform 5.5).
    fn job_check_signature(&mut self, sig: &Sig<'a>, label: &str, nm: &Token, aspect: &str) {
        let bad = |me: &mut Self, msg: String, prop: &str, subject: &str| {
            me.job_rec("E-JOB-002", format!("{label}: {msg} (Platform 5.5)"), nm, label, prop, subject);
        };
        if let Some(r) = sig.receiver.as_deref().filter(|r| *r == "editable self" || *r == "owned self") {
            bad(self, format!("a job takes `self`, a read loan of the state every request and run shares; this one takes `{r}`"), "receiver", r);
        }
        let ret = sig.ret.show();
        if ret != "Void" && ret != "<unknown>" {
            bad(self, format!("a job returns nothing, since no one receives a run's result; this one returns {ret}"), "result", &ret);
        }
        let mut payload: Option<String> = None;
        let mut task: Option<String> = None;
        for (pn, pt, _) in &sig.params {
            if self.job_kit_class(pt, "TaskContext") {
                if let Some(first) = &task {
                    bad(self, format!("a job takes at most one TaskContext; `{first}` and `{pn}` are two"), "parameter", pn);
                }
                task = Some(pn.clone());
                continue;
            }
            if self.job_kit_class(pt, "Queue") {
                continue;
            }
            if aspect == "job" && payload.is_none() {
                payload = Some(pn.clone());
                if !self.job_payload_ok(pt) {
                    bad(
                        self,
                        format!(
                            "the payload `{pn}: {}` is not a class or enum of the program, without type arguments, implementing Encodable and Decodable: the queue copies it as JSON (`derive Codec`)",
                            pt.show()
                        ),
                        "payload",
                        pn,
                    );
                }
                continue;
            }
            let what = if aspect == "schedule" { "a schedule takes no payload" } else { "a job takes one payload" };
            let kind = self.job_param_kind(pt);
            bad(self, format!("`{pn}: {}` is {kind}: {what}, besides `self`, one TaskContext and its queues, and takes what else it needs through `self`", pt.show()), "parameter", pn);
        }
        if aspect == "job" && payload.is_none() {
            bad(self, "a `@job` takes exactly one payload, the parameter whose type names the job: `func send(self, receipt: SendReceipt)`".into(), "payload", "");
        }
    }

    /// The kit's rules for one application of `job` or `schedule` (Platform 5.5), after the generic aspect rules have
    /// bound its arguments (LR 11.8): its values, and, at the function's first job aspect, its signature and its other
    /// aspects; a port of checker/jobs.py `check_job`.
    pub fn job_check(&mut self, sig: &Sig<'a>, label: &str, u: N<'a>, nm: &Token, aspect: &str, bound: &BTreeMap<String, (Option<N<'a>>, Env)>) {
        self.job_check_values(label, nm, aspect, bound);
        let uses = self.current_aspects.clone();
        let firsts: Vec<N<'a>> = uses.iter().copied().filter(|x| self.job_kit_aspect(*x).is_some()).collect();
        if firsts.first().is_none_or(|f| f.id() != u.id()) {
            return;
        }
        self.job_check_signature(sig, label, nm, aspect);
        if let Some(second) = firsts.get(1) {
            let t = second.direct_tokens()[1].clone();
            self.job_rec("E-JOB-002", format!("{label}: a function carries one of `@job` and `@schedule`, once (Platform 5.5)"), &t, label, "aspects", &t.text);
        }
        if let Some(h) = uses.iter().find(|x| self.kit_application(**x).is_some()) {
            let t = h.direct_tokens()[1].clone();
            self.job_rec("E-JOB-002", format!("{label}: a job is not a route; split the route from the job it enqueues (Platform 5.5)"), &t, label, "aspects", &t.text);
        }
    }

    /// The identity of a type's declaration, to tell payloads apart.
    fn job_identity(&self, t: &Type) -> Option<(String, String, String)> {
        self.decl_of(t).map(|d| (d.name.clone(), d.module.clone(), d.package.clone()))
    }

    /// The jobs the head lists that the validator accepted as jobs, in order; an entry it refused is left out (its record
    /// is E-APP-002's). A port of checker/heads.py `listed_jobs`.
    pub fn job_listed(&self, h: &fortis_di::application::Head) -> Vec<ListedJob<'a>> {
        let mut out = Vec::new();
        let state = h.state.as_ref().and_then(|s| self.dc.table.get(&s.text()).cloned());
        for r in &h.jobs {
            let upper = |s: &str| s.starts_with(|c: char| c.is_ascii_uppercase());
            let owner = match r.parts.len() {
                2 if upper(&r.parts[0]) => self.dc.table.get(&r.parts[0]).cloned(),
                3 => self.dc.table.get(&format!("{}.{}", r.parts[0], r.parts[1])).cloned(),
                _ => None,
            };
            let method_form = (r.parts.len() == 2 && upper(&r.parts[0])) || r.parts.len() == 3;
            let (sig, uses, label) = if method_form {
                let (Some(owner), Some(state)) = (owner, state.as_ref()) else { continue };
                if owner.name != state.name || owner.module != state.module || owner.package != state.package {
                    continue;
                }
                let member = r.parts.last().unwrap();
                let Some(sig) = owner.methods.get(member).filter(|s| s.receiver.is_some()).cloned() else { continue };
                let uses = sig.aspects.clone();
                (sig, uses, format!("method {}.{member}", owner.name))
            } else {
                let Some(d) = self.dc.table.get(&r.text()).cloned().filter(|d| d.kind == "func") else { continue };
                let Some(sig) = d.sig.clone() else { continue };
                (sig, d.aspects.clone(), format!("function {}", d.name))
            };
            let Some(kit) = uses.iter().find_map(|u| self.job_kit_aspect(*u)) else { continue };
            let payload = if kit.name == "job" {
                sig.params.iter().find(|(_, pt, _)| !self.job_kit_class(pt, "TaskContext") && !self.job_kit_class(pt, "Queue")).map(|(_, pt, _)| pt.clone())
            } else {
                None
            };
            let at = Token { generated: None, rewritten: "", kind: Kind::Lower, text: r.parts[0].clone(), line: r.line, col: r.col, interps: vec![], closes_type_args: false, holes: Default::default() };
            out.push(ListedJob { at, label, sig, aspect: kit.name.clone(), payload });
        }
        out
    }

    /// E-APP-005 (Platform 2.3, 5.5; X-1410): no two listed jobs take one payload type; every `Queue[T]` a route or a
    /// listed job takes names the payload of a listed job; no route takes a `TaskContext`. Each is reported at the
    /// entry that reaches it; `routes` holds each route's entry token, label and parameters. A port of
    /// checker/heads.py `_check_queues`.
    pub fn job_head_queues(&mut self, h: &fortis_di::application::Head, routes: &[(Token, String, Vec<(String, Type)>)]) {
        let app_rule = fortis_di::application::RULE;
        let fields = |entry: &str, candidates: Vec<String>| Json::obj([("application", Json::str(&h.name)), ("entry", Json::str(entry)), ("candidates", Json::strs(candidates))]);
        let listed = self.job_listed(h);
        let mut payloads: Vec<(Option<(String, String, String)>, Type, String)> = Vec::new();
        for j in &listed {
            let Some(p) = &j.payload else { continue };
            let id = self.job_identity(p);
            if let Some((_, _, first)) = payloads.iter().find(|(i, t, _)| if id.is_some() { *i == id } else { t.show() == p.show() }) {
                let msg = format!(
                    "the jobs {first} and {} both take the payload {}, so a Queue[{}] could mean either: give each job its own payload class (Platform 2.3, 5.5; X-1410)",
                    j.label,
                    p.show(),
                    p.show()
                );
                let f = fields("jobs", vec![first.clone()]);
                self.rec("E-APP-005", msg, app_rule, &j.at, f);
            } else {
                payloads.push((id, p.clone(), j.label.clone()));
            }
        }
        let names: Vec<String> = payloads.iter().map(|(_, _, l)| l.clone()).collect();
        let queue = |me: &mut Self, at: &Token, entry: &str, label: &str, pn: &str, pt: &Type| {
            let t = match peel(pt) {
                Type::Named(n) => n.args.first().cloned(),
                _ => None,
            };
            if let Some(t) = &t {
                let id = me.job_identity(t);
                if payloads.iter().any(|(i, p, _)| if id.is_some() { *i == id } else { p.show() == t.show() }) {
                    return;
                }
            }
            let shown = t.as_ref().map_or("?".to_string(), |t| t.show());
            let why = if h.jobs.is_empty() { format!("but the application {} lists no jobs", h.name) } else { format!("but no job the application {} lists takes the payload {shown}", h.name) };
            let msg = format!("the {label} takes `{pn}: Queue[{shown}]`, {why}: list the job whose payload is {shown} in `jobs:`, or take the queue only where the head lists its job (Platform 2.3, 5.5; X-1410)");
            me.rec("E-APP-005", msg, app_rule, at, fields(entry, names.clone()));
        };
        let mut seen: Vec<(String, String)> = Vec::new();
        for (at, label, params) in routes {
            for (pn, pt) in params {
                if seen.contains(&(label.clone(), pn.clone())) {
                    continue;
                }
                seen.push((label.clone(), pn.clone()));
                if self.job_kit_class(pt, "TaskContext") {
                    let msg = format!(
                        "the route {label} takes `{pn}: TaskContext`, which the host mints only for a run of a job: a request's own context is RequestContext (Platform 2.3, 5.5; X-1410)"
                    );
                    self.rec("E-APP-005", msg, app_rule, at, fields("routes", vec![]));
                } else if self.job_kit_class(pt, "Queue") {
                    queue(self, at, "routes", &format!("route {label}"), pn, pt);
                }
            }
        }
        for j in &listed {
            for (pn, pt, _) in &j.sig.params {
                if self.job_kit_class(pt, "Queue") {
                    queue(self, &j.at, "jobs", &format!("job {}", j.label), pn, pt);
                }
            }
        }
    }
}
