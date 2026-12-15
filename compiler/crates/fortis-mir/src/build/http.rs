//! The route table of a module's `application` head (Platform 2.3, 4.1; v0.3 R5, R10; X-923), what the VM and native
//! code serve: the head's `routes:` followed by declaration (a function, `Type.method`, a `Routes.of` constant, the
//! kit's `operations`, `health`, `ready` and `metrics`), each endpoint's application of the kit's aspects (its method
//! and template, `status:`, `responses:`, `failures:`, `auth:` and `lenient:`), and the place each parameter is bound
//! from. interpreter/http_host.py reads the same from the tree; the typer's HTTP rules (fortis-types `typer::http`)
//! are reused for the template, the path-type domain and what a parameter is.

use std::collections::HashSet;

use fortis_di::application::Head;
use fortis_syntax::lexer::Kind;
use fortis_syntax::view::N;
use fortis_types::http::{parse_template, Domain, Segment};
use fortis_types::typer::http::literal_text;
use fortis_types::types::*;

use super::fb::Fb;
use super::{BResult, BuildError, Builder};
use crate::model::*;

pub const KIT: &str = "fortis.http.server";
const KIT_ENDPOINTS: [&str; 3] = ["health", "ready", "metrics"];

fn bad<T>(line: u32, message: String) -> BResult<T> {
    Err(BuildError { line, message })
}

/// `{ Key: value, ... }` as [(key, value text)].
fn map_literal(e: N) -> Vec<(String, String)> {
    let ts: Vec<_> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
    let inner = if ts.len() >= 2 { &ts[1..ts.len() - 1] } else { &ts[..] };
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < inner.len() {
        out.push((inner[i].text.clone(), inner[i + 2].text.clone()));
        i += 4;
    }
    out
}

/// One of the kit's `health`, `ready` and `metrics`, which the host answers itself.
fn kit_route(name: &str) -> HttpRoute {
    HttpRoute {
        body_bytes: None, file_bytes: None, timeout_ns: None, rate: None, page: false,
        method: "GET".into(),
        template: format!("/{name}"),
        kind: name.to_string(),
        function: String::new(),
        on_state: false,
        segments: vec![HttpSegment::Literal(name.to_string())],
        params: vec![],
        status: 200,
        responses: vec![],
        fallback: None,
        failures: vec![],
        auth: None,
        scopes: vec![],
    }
}

fn domain(d: Domain) -> HttpDomain {
    match d {
        Domain::Int(lo, hi) => HttpDomain::Int(lo, hi),
        Domain::Bool => HttpDomain::Bool,
        Domain::Enum(vs) => HttpDomain::Enum(vs),
        Domain::Str(lo, hi) => HttpDomain::Str(lo, hi),
    }
}

impl<'t, 'a> Builder<'t, 'a> {
    fn http_duration(&self, e: N<'a>) -> Option<u64> {
        u64::try_from(self.ty.http_constant_duration(e,&[])?).ok()
    }

    /// The route table of the head (see the module's comment).
    pub fn http_app(&mut self, h: &Head) -> BResult<HttpApp> {
        let mut app = HttpApp { name: h.name.clone(), ..HttpApp::default() };
        app.files = h.files.as_ref().zip(h.entry("files")).map(|(folder, (line, column))| HttpFiles { folder: folder.clone(), line: line as u32, column: column as u32, ..HttpFiles::default() });
        let mut seen: HashSet<String> = HashSet::new();
        let here = self.module.clone();
        for r in &h.routes {
            self.http_add(&r.parts, &here, r.line as u32, &mut seen, &mut app)?;
        }
        let mut readiness = h.readiness.clone();
        if let Some(state) = &h.state {
            if self.ty.dc.table.get(&state.text()).is_some_and(|d| d.methods.contains("fortisDatabaseReadiness")) {
                let mut parts = state.parts.clone(); parts.push("fortisDatabaseReadiness".into());
                readiness.insert(0,fortis_di::application::Ref { parts, line: state.line, col: state.col });
            }
        }
        for r in &readiness {
            let line = r.line as u32;
            let parts = self.http_resolved(&r.parts, &here);
            let (label, on_state) = if parts.len() == 2 { (format!("method {}.{}", parts[0], parts[1]), true) } else { (format!("function {}", parts.join(".")), false) };
            // a check of a state type another module of the package declares is that module's function (D-1056)
            let elsewhere = || {
                let cd = self.ty.dc.table.get(&parts[0]).filter(|d| d.module != self.module)?;
                let sig = cd.methods.get(&parts[1])?;
                self.member_function(cd, &parts[1], sig)
            };
            let f = self.http_function(&label).or_else(|| if parts.len() == 2 { elsewhere() } else { None });
            let f = f.ok_or_else(|| BuildError { line, message: format!("the readiness check `{}` is not built", r.text()) })?;
            app.readiness.push((f, on_state));
        }
        for r in &h.jobs {
            let job = self.http_job_entry(&r.parts, &here, r.line as u32)?;
            app.jobs.push(job);
        }
        assign_queues(&mut app);
        Ok(app)
    }

    /// A `jobs:` entry's job (Platform 5.5; X-1410): built here from its aspect when this module declares it, else a
    /// placeholder of kind `elsewhere` that assembling the program replaces with the job its module built (as routes,
    /// D-1056).
    fn http_job_entry(&mut self, parts: &[String], scope: &str, line: u32) -> BResult<HttpJob> {
        let parts = &self.http_resolved(parts, scope)[..];
        let key = parts.join(".");
        if parts.len() == 2 {
            if let Some(cd) = self.http_decl(scope, &parts[0]) {
                if let Some(sig) = cd.methods.get(&parts[1]).cloned() {
                    if cd.module != self.module {
                        let function = self.member_function(&cd, &parts[1], &sig).ok_or_else(|| BuildError { line, message: format!("the job `{key}` is not built") })?;
                        return Ok(HttpJob { kind: "elsewhere".into(), function, on_state: true, ..HttpJob::default() });
                    }
                    let name = format!("{}.{}.{}", self.module, cd.name, parts[1]);
                    return self.http_job(&format!("method {}.{}", cd.name, parts[1]), &sig, &sig.aspects, true, name, line);
                }
            }
        }
        if parts.len() == 1 {
            if let Some(d) = self.http_decl(scope, &parts[0]).filter(|d| d.kind == "func") {
                if d.module != self.module {
                    let function = self.free_function(&d).ok_or_else(|| BuildError { line, message: format!("the job `{key}` is not built") })?;
                    return Ok(HttpJob { kind: "elsewhere".into(), function, ..HttpJob::default() });
                }
                let sig = d.sig.clone().ok_or_else(|| BuildError { line, message: format!("the job `{key}` has no signature") })?;
                let name = format!("{}.{}", self.module, d.name);
                return self.http_job(&format!("function {}", d.name), &sig, &d.aspects, false, name, line);
            }
        }
        bad(line, format!("the job `{key}` names no job the route table can find"))
    }

    /// The module's own jobs, each built where it is declared, for a head in another module of the package to list
    /// (Platform 5.5; X-1410), as `http_endpoints` builds its routes (D-1056).
    pub fn http_jobs(&mut self) -> Vec<HttpJob> {
        let mut out = Vec::new();
        let own: Vec<_> = self.ty.dc.table.decls.values().filter(|d| d.module == self.module).cloned().collect();
        for d in own {
            match d.kind.as_str() {
                "func" if !d.aspects.is_empty() => {
                    if let Some(sig) = d.sig.clone() {
                        let name = format!("{}.{}", self.module, d.name);
                        if let Ok(j) = self.http_job(&format!("function {}", d.name), &sig, &d.aspects, false, name, 0) {
                            out.push(j);
                        }
                    }
                }
                "class" | "enum" => {
                    let methods: Vec<(String, fortis_types::decls::Sig<'a>)> = d.methods.iter().filter(|(_, s)| !s.aspects.is_empty()).map(|(m, s)| (m.clone(), s.clone())).collect();
                    for (m, sig) in methods {
                        let name = format!("{}.{}.{m}", self.module, d.name);
                        if let Ok(j) = self.http_job(&format!("method {}.{m}", d.name), &sig, &sig.aspects, true, name, 0) {
                            out.push(j);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// One job from its function and its application of `job` or `schedule` (Platform 5.5; X-1410): the aspect's values,
    /// each a constant the checkers have judged (E-JOB-001), with the kit's defaults for what is not written, and the
    /// place of each parameter.
    fn http_job(&mut self, label: &str, sig: &fortis_types::decls::Sig<'a>, aspects: &[N<'a>], on_state: bool, name: String, line: u32) -> BResult<HttpJob> {
        let (u, kit) = aspects
            .iter()
            .find_map(|u| self.ty.job_kit_aspect(*u).map(|k| (*u, k)))
            .ok_or_else(|| BuildError { line, message: format!("`{label}` carries no aspect of the job kit") })?;
        let function = self.http_function(label).ok_or_else(|| BuildError { line, message: format!("the job `{label}` is not built") })?;
        let kind = kit.name.clone();
        // the application's arguments by name, through a specialisation's own (`aspect nightly = schedule(cron: ...)`)
        let mut args: Vec<(String, N<'a>)> = Vec::new();
        let named = |al: Option<N<'a>>, args: &mut Vec<(String, N<'a>)>| {
            for a in al.map(|al| al.child_nodes("arg")).unwrap_or_default() {
                let ts = a.direct_tokens();
                if ts.len() > 1 && ts[1].text == ":" && !args.iter().any(|(k, _)| *k == ts[0].text) {
                    if let Some(e) = a.find("expr") {
                        args.push((ts[0].text.clone(), e));
                    }
                }
            }
        };
        named(u.find("argList"), &mut args);
        let mut d = self.ty.dc.table.get(&u.direct_tokens()[1].text).cloned();
        while let Some(cur) = d.clone() {
            if cur.module == fortis_types::typer::jobs::KIT {
                break;
            }
            let Some((bname, bal, _)) = cur.aspect.as_ref().and_then(|a| a.base.clone()) else { break };
            named(bal, &mut args);
            d = cur.aspect.as_ref().and_then(|a| a.base_decl.borrow().clone()).or_else(|| self.ty.dc.table.get(&bname).cloned());
        }
        let arg = |k: &str| args.iter().find(|(n, _)| n == k).map(|(_, e)| *e);
        let duration = |me: &Self, e: Option<N<'a>>| e.and_then(|e| me.http_duration(e));
        let mut job = HttpJob { kind: kind.clone(), function, on_state, name, attempts: 1, backoff_ns: 1_000_000_000, max_backoff_ns: 600_000_000_000, concurrency: 1, queue: 1000, ..HttpJob::default() };
        if let Some(e) = arg("retry") {
            for (k, v) in self.ty.job_retry_fields(e).unwrap_or_default() {
                match k.as_str() {
                    "attempts" => job.attempts = self.ty.http_constant_int(v).map_or(1, |n| n as u32),
                    "backoff" => job.backoff_ns = self.http_duration(v).unwrap_or(job.backoff_ns),
                    "maxBackoff" => job.max_backoff_ns = self.http_duration(v).unwrap_or(job.max_backoff_ns),
                    _ => {}
                }
            }
        }
        job.timeout_ns = duration(self, arg("timeout"));
        if kind == "job" {
            job.concurrency = arg("concurrency").and_then(|e| self.ty.http_constant_int(e)).map_or(1, |n| n as u32);
            job.queue = arg("queue").and_then(|e| self.ty.http_constant_int(e)).map_or(1000, |n| n as u32);
        } else {
            job.queue = 0;
            job.every_ns = duration(self, arg("every"));
            job.cron = arg("cron").and_then(|e| {
                let v = self.ty.http_limit_value(e);
                let ts = v.tokens();
                (ts.len() == 1).then(|| fortis_types::typer::http::decoded_literal(ts[0])).flatten()
            });
        }
        for (pname, pty, _) in &sig.params {
            let t = strip(pty).clone();
            let place = if self.ty.job_kit_class(&t, "TaskContext") {
                "task"
            } else if self.ty.job_kit_class(&t, "Queue") {
                "queue"
            } else {
                "payload"
            };
            if place == "payload" {
                job.payload = Some(t.clone());
            }
            let scalar = if place == "payload" { "json" } else { "" };
            job.params.push(HttpParam { name: pname.clone(), place: place.into(), job: None, scalar: scalar.into(), optional: false, whole: place == "payload", lenient: false, ty: t, coercion: None });
        }
        Ok(job)
    }

    /// The routes of the module's own endpoints, each with its aspects, `failures:` errors and `auth:` rule read
    /// where it is declared, for a head in another module of the package (D-1056). A function whose aspects are not
    /// the HTTP kit's is not one.
    pub fn http_endpoints(&mut self) -> Vec<HttpRoute> {
        let mut out = Vec::new();
        let own: Vec<_> = self.ty.dc.table.decls.values().filter(|d| d.module == self.module).cloned().collect();
        for d in own {
            match d.kind.as_str() {
                "func" if !d.aspects.is_empty() => {
                    if let Some(sig) = d.sig.clone() {
                        if let Ok(r) = self.http_endpoint(&format!("function {}", d.name), &sig, &d.aspects, false, 0) {
                            out.push(r);
                        }
                    }
                }
                "class" | "enum" => {
                    let methods: Vec<(String, fortis_types::decls::Sig<'a>)> = d.methods.iter().filter(|(_, s)| !s.aspects.is_empty()).map(|(m, s)| (m.clone(), s.clone())).collect();
                    for (m, sig) in methods {
                        if let Ok(r) = self.http_endpoint(&format!("method {}.{m}", d.name), &sig, &sig.aspects, true, 0) {
                            out.push(r);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The qualified name of the module's function with this label.
    fn http_function(&self, label: &str) -> Option<String> {
        self.prog.functions.iter().find(|f| f.label == label && f.module == self.ir_module).map(|f| f.name.clone())
    }

    /// A name as the module `scope` declares or imports it: this module's table, or another module's of the package
    /// (a route group's routes are named where the group is declared; D-1056).
    fn http_decl(&self, scope: &str, name: &str) -> Option<fortis_types::decls::DeclRef<'a>> {
        if scope == self.module {
            return self.ty.dc.table.get(name).cloned();
        }
        let loaded = self.ty.dc.sess.loaded.borrow();
        loaded.iter().find(|((_, m), _)| m == scope).and_then(|(_, t)| t.get(name).cloned())
    }

    /// A route whose handler another module of the package declares: that module builds it (`http_endpoints`), and
    /// assembling the program puts it here (D-1056).
    fn http_elsewhere(function: String, on_state: bool) -> HttpRoute {
        HttpRoute {
            body_bytes: None, file_bytes: None, timeout_ns: None, rate: None, page: false,
            method: String::new(),
            template: String::new(),
            kind: "elsewhere".into(),
            function,
            on_state,
            segments: vec![],
            params: vec![],
            status: 200,
            responses: vec![],
        fallback: None,
            failures: vec![],
            auth: None,
            scopes: vec![],
        }
    }

    /// A route's or check's name as the module `scope` keys it: a member of a module imported whole (`s.Shelf.item`,
    /// `s.extras`) is the declaration that module's table holds as `s.Shelf` or `s.extras` (D-1111).
    fn http_resolved(&self, parts: &[String], scope: &str) -> Vec<String> {
        if parts.len() >= 2 {
            let qualified = format!("{}.{}", parts[0], parts[1]);
            if self.http_decl(scope, &qualified).is_some() {
                return std::iter::once(qualified).chain(parts[2..].iter().cloned()).collect();
            }
        }
        parts.to_vec()
    }

    fn http_add(&mut self, parts: &[String], scope: &str, line: u32, seen: &mut HashSet<String>, app: &mut HttpApp) -> BResult<()> {
        let parts = &self.http_resolved(parts, scope)[..];
        let key = parts.join(".");
        // a route is seen once, however it is named: through an alias, plainly, or in a group
        let identity = match self.http_decl(scope, &parts[0]) {
            Some(d) if d.module != KIT => std::iter::once(format!("{}:{}", d.module, d.name)).chain(parts[1..].iter().cloned()).collect::<Vec<_>>().join("."),
            _ => key.clone(),
        };
        if !seen.insert(identity) {
            return Ok(());
        }
        if parts.len() == 1 {
            let n = &parts[0];
            let d = self.http_decl(scope, n);
            match d {
                Some(d) if d.module == KIT && d.kind == "const" && d.name == "operations" => {
                    // `operations` is `Routes.of(health, ready, metrics)` in the kit
                    for k in KIT_ENDPOINTS {
                        if seen.insert(k.to_string()) {
                            app.routes.push(kit_route(k));
                        }
                    }
                    return Ok(());
                }
                Some(d) if d.module == KIT && d.kind == "func" && KIT_ENDPOINTS.contains(&d.name.as_str()) => {
                    app.routes.push(kit_route(&d.name));
                    return Ok(());
                }
                Some(d) if d.kind == "const" => {
                    let args = fortis_types::typer::Typer::http_group_args(&d).unwrap_or_default();
                    let group = d.module.clone();
                    for a in args {
                        let ps: Vec<String> = a.tokens().iter().filter(|t| t.text != "." && t.kind != Kind::Nl && t.kind != Kind::Newline).map(|t| t.text.clone()).collect();
                        self.http_add(&ps, &group, line, seen, app)?;
                    }
                    return Ok(());
                }
                Some(d) if d.kind == "func" && d.module != self.module => {
                    let f = self.free_function(&d).ok_or_else(|| BuildError { line, message: format!("the endpoint `{key}` is not built") })?;
                    app.routes.push(Self::http_elsewhere(f, false));
                    return Ok(());
                }
                Some(d) if d.kind == "func" => {
                    let sig = d.sig.clone().ok_or_else(|| BuildError { line, message: format!("the route `{key}` has no signature") })?;
                    let route = self.http_endpoint(&format!("function {}", d.name), &sig, &d.aspects, false, line)?;
                    app.routes.push(route);
                    return Ok(());
                }
                _ => {}
            }
        }
        if parts.len() == 2 {
            if let Some(cd) = self.http_decl(scope, &parts[0]) {
                if let Some(sig) = cd.methods.get(&parts[1]).cloned() {
                    if cd.module != self.module {
                        let f = self.member_function(&cd, &parts[1], &sig).ok_or_else(|| BuildError { line, message: format!("the endpoint `{key}` is not built") })?;
                        app.routes.push(Self::http_elsewhere(f, true));
                        return Ok(());
                    }
                    let route = self.http_endpoint(&format!("method {}.{}", cd.name, parts[1]), &sig, &sig.aspects, true, line)?;
                    app.routes.push(route);
                    return Ok(());
                }
            }
        }
        bad(line, format!("the route `{key}` names no endpoint the route table can find"))
    }

    /// Whether `t` implements the kit's `ServerContext`, in its own declaration or in an `implement` block (LR 9.5).
    fn is_server_context(&self, t: &Type) -> bool {
        self.ty.kit_iface(t, &["ServerContext"]).is_some() || self.ty.decl_of(t).is_some_and(|d| {
            self.ty.dc.table.implement_blocks.iter().any(|(iface, target, _, _)| {
                iface.interface_key() == "ServerContext"
                    && self.ty.dc.named_decl(&iface.as_type()).is_some_and(|i| i.module == KIT)
                    && self.ty.dc.named_decl(&target.as_type()).is_some_and(|c| c.name == d.name && c.type_identity() == d.type_identity())
            })
        })
    }

    fn http_endpoint(&mut self, label: &str, sig: &fortis_types::decls::Sig<'a>, aspects: &[N<'a>], on_state: bool, line: u32) -> BResult<HttpRoute> {
        let (method, path_e, args) = aspects
            .iter()
            .find_map(|u| self.ty.kit_application(*u))
            .ok_or_else(|| BuildError { line, message: format!("`{label}` carries no aspect of the HTTP kit") })?;
        let template = literal_text(path_e).ok_or_else(|| BuildError { line, message: format!("`{label}`: the route template is not a string literal") })?;
        let segs = parse_template(&template).map_err(|m| BuildError { line, message: format!("`{label}`: {m}") })?;
        let function = self.http_function(label).ok_or_else(|| BuildError { line, message: format!("the endpoint `{label}` is not built") })?;
        let named = |k: &str| args.iter().find(|(l, _)| l.as_deref() == Some(k)).and_then(|(_, e)| *e);
        let status = match named("status") {
            Some(e) => e.tokens()[0].text.replace('_', "").parse().unwrap_or(200),
            None => 200,
        };
        let fallback = named("fallback").and_then(|e| e.tokens().last().filter(|t| t.kind == Kind::Upper).map(|t| t.text.clone()));
        let responses: Vec<(String, u16)> = named("responses").map(map_literal).unwrap_or_default().into_iter().map(|(k, v)| (k, v.replace('_', "").parse().unwrap_or(500))).collect();
        let mut failures = Vec::new();
        for (k, v) in named("failures").map(map_literal).unwrap_or_default() {
            let code = self.ty.dc.table.get(&k).filter(|d| d.kind == "error").map(|d| d.code.clone()).ok_or_else(|| BuildError { line, message: format!("`{k}` in `failures:` is not a declared error") })?;
            failures.push((code, v.replace('_', "").parse().unwrap_or(500)));
        }
        let lenient: Vec<String> = named("lenient").map(map_literal).unwrap_or_default().into_iter().filter(|(_, v)| v == "true").map(|(k, _)| k).collect();
        let auth = match named("auth") {
            Some(e) if e.tokens().iter().map(|t| t.text.as_str()).collect::<Vec<_>>() != ["null"] => {
                self.fbs.push(Fb::new("aspect arguments", &self.ir_module, void(), false));
                let v = self.const_expr(e);
                self.fbs.pop();
                Some(v?)
            }
            _ => None,
        };
        // `scopes:`, the checked literal's texts in order (X-1417)
        let scopes = fortis_types::typer::http::scopes_of(named("scopes"));
        let template_params: Vec<&String> = segs.iter().filter_map(|s| if let Segment::Param(n) = s { Some(n) } else { None }).collect();
        let mut params = Vec::new();
        for (pname, pty, _) in &sig.params {
            let t = strip(pty).clone();
            let (optional, inner) = match &t {
                Type::Optional(i) => (true, strip(i).clone()),
                _ => (false, t.clone()),
            };
            // the server makes the kit's own contexts; a program's class that implements `ServerContext` it cannot make, and
            // no request supplies one either (Platform 4.1; D-2355)
            let server_context = self.is_server_context(&inner);
            let place = if self.ty.kit_iface(&inner, &["Identity"]).is_some() {
                "who"
            } else if self.ty.job_kit_class(&inner, "Queue") {
                "queue" // minted by the host for the request, the queue of the job whose payload it names (X-1410)
            } else if server_context && self.ty.decl_of(&inner).is_some_and(|d| d.module == KIT) {
                "context"
            } else if template_params.iter().any(|n| *n == pname) {
                "path"
            } else if method == "GET" || method == "DELETE" || (method == "HEAD" && self.ty.web_page_result(&sig.ret)) {
                "query"
            } else {
                "body"
            };
            // an authority, at any depth, is made from no request (LR 11.6; D-2346)
            let never = !matches!(place, "who" | "context" | "queue") && (server_context || self.ty.dc.contains_authority(&t));
            let scalar = if never { "never".to_string() } else if place == "body" { "json".to_string() } else { self.http_scalar(&inner) };
            // a coerced parameter is decoded as its accepted type, `sig.params`' type, then coerced (LR 8.5; Platform 4.1)
            let coercion = match sig.coercion(pname).filter(|c| c.target.is_some()) {
                Some(c) => Some(self.http_coercion(sig, label, c, line)?),
                None => None,
            };
            params.push(HttpParam { name: pname.clone(), place: place.into(), job: None, scalar, optional, whole: false, lenient: lenient.contains(pname), ty: t, coercion });
        }
        let body: Vec<usize> = (0..params.len()).filter(|i| params[*i].place == "body").collect();
        if body.len() == 1 {
            let p = &params[body[0]];
            let inner = match strip(&p.ty) {
                Type::Optional(i) => strip(i).clone(),
                t => t.clone(),
            };
            // a class the program or a library module declares; the prelude's classes are its scalars and collections
            params[body[0]].whole = self.ty.decl_of(&inner).map_or(false, |d| d.kind == "class" && d.module != "fortis.prelude");
        }
        let segments = segs
            .iter()
            .map(|s| match s {
                Segment::Literal(t) => HttpSegment::Literal(t.clone()),
                Segment::Param(p) => {
                    let d = sig.params.iter().find(|(n, _, _)| n == p).and_then(|(_, pt, _)| {
                        let t = strip(pt).clone();
                        let t = if let Type::Optional(i) = &t { strip(i).clone() } else { t };
                        self.ty.http_domain(&t)
                    });
                    HttpSegment::Param(p.clone(), domain(d.unwrap_or(Domain::Str(None, None))))
                }
            })
            .collect();
        let limit = named("limits").map(|e| self.ty.http_limit_value(e));
        let fields = limit.map(fortis_types::typer::http::limit_fields).unwrap_or_default();
        let field = |key: &str| fields.iter().find(|(k,_)| k == key).map(|(_,v)| *v);
        let body_bytes = if limit.is_some() { Some(field("bodyBytes").and_then(|e| self.ty.http_constant_int(e)).unwrap_or(8388608) as usize) } else { None };
        let file_bytes = field("fileBytes").and_then(|e| self.ty.http_constant_int(e)).map(|n| n as usize);
        let timeout_ns = field("timeout").and_then(|e| self.http_duration(e));
        let rate = field("rate").and_then(|e| {
            let fields = fortis_types::typer::http::limit_fields(self.ty.http_limit_value(e));
            let requests = fields.iter().find(|(k,_)| k == "requests").and_then(|(_,e)| self.ty.http_constant_int(*e))?;
            let per = fields.iter().find(|(k,_)| k == "per").and_then(|(_,e)| self.http_duration(*e))?;
            Some((requests as u32, per))
        });
        let page = self.ty.web_page_result(&sig.ret);
        Ok(HttpRoute { body_bytes, file_bytes, timeout_ns, rate, page, method, template, kind: "handler".into(), function, on_state, segments, params, status, responses, fallback, failures, auth, scopes })
    }

    /// The JSON form a path segment's or query value's text takes before it is decoded (interpreter `_scalar`).
    fn http_scalar(&self, t: &Type) -> String {
        let mut t = strip(t).clone();
        for _ in 0..8 {
            if int_bounds(&t).is_some() {
                return "int".into();
            }
            match &t {
                Type::Refined { base, kind, .. } if base.package.is_empty() && base.name == "String" && kind == "scalars" => return "text".into(),
                Type::Named(n) if n.package.is_empty() && n.name == "Bool" => return "bool".into(),
                Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "String" | "Scalar" | "StringView") => return "text".into(),
                Type::Named(_) => match self.ty.decl_of(&t) {
                    Some(d) if d.kind == "enum" => return "text".into(),
                    Some(d) if d.kind == "type" || d.kind == "newtype" => match &d.alias {
                        Some(a) => {
                            t = a.clone();
                            continue;
                        }
                        None => return "json".into(),
                    },
                    _ => return "json".into(),
                },
                _ => return "json".into(),
            }
        }
        "json".into()
    }
}
