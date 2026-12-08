//! The HTTP kit's validator, the typer's side (Platform 4.1, 4.5; v0.3 R5, R10, R20; X-900 to X-902). The Python
//! peer is `checker/http.py`; the route rules over plain data are `crate::http`.

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;

use super::*;
use crate::decls::{named_of_decl, DeclRef, Sig};
use crate::http::{bind, conflict, parse_template, Domain, RouteSeg, Segment};
use crate::types::*;

pub const KIT: &str = "fortis.http.server";
const SECURITY: &str = "fortis.security";

struct Endpoint {
    label: String,
    method: String,
    path: String,
    segments: Vec<RouteSeg>,
    tok: Token,
    /// its parameters whose type implements `Identity`: (name, type), the caller (`who`)
    callers: Vec<(String, Type)>,
    /// each caller's type declaration (name, module, package), resolved where the endpoint is declared (D-1133)
    caller_decls: Vec<Option<(String, String, String)>>,
}

pub fn literal_text(e: Option<N>) -> Option<String> {
    let ts = e?.tokens();
    if ts.len() == 1 && ts[0].kind == Kind::Str && !ts[0].text.contains("${") && ts[0].text.len() >= 2 {
        return Some(ts[0].text[1..ts[0].text.len() - 1].to_string());
    }
    None
}

fn use_args<'a>(u: N<'a>) -> Vec<(Option<String>, Option<N<'a>>)> {
    let mut out = Vec::new();
    if let Some(al) = u.find("argList") {
        for a in al.child_nodes("arg") {
            let ats = a.direct_tokens();
            if ats.len() > 1 && ats[1].text == ":" {
                out.push((Some(ats[0].text.clone()), a.find("expr")));
            } else if ats.first().map_or(false, |t| t.text == "...") {
                continue;
            } else {
                out.push((None, a.find("expr")));
            }
        }
    }
    out
}

fn peel(t: &Type) -> &Type {
    let mut t = strip(t);
    while let Type::Optional(inner) = t {
        t = strip(inner);
    }
    t
}

pub fn is_routes_of(d: &DeclRef, m: &str) -> bool {
    d.kind == "class" && d.name == "Routes" && d.module == KIT && m == "of"
}

impl<'a> Typer<'a> {
    fn web_kit_type(&self, t: &Type, module: &str, names: &[&str]) -> bool {
        self.decl_of(t).is_some_and(|d| d.module == module && names.contains(&d.name.as_str()))
    }

    pub fn web_page_result(&self, t: &Type) -> bool {
        if self.web_kit_type(t, "fortis.web.ssr", &["Page"]) { return true; }
        matches!(t, Type::Named(n) if n.args.len() == 1
            && self.web_kit_type(t, "fortis.web.ssr", &["Html"])
            && self.web_kit_type(&n.args[0], "fortis.web.ssr", &["Body", "Flow"]))
    }

    pub fn web_local_path_literal(&mut self, have: &Type, want: &Type, tok: &Token, what: &str) -> bool {
        if !self.web_kit_type(peel(want), KIT, &["LocalPath"]) || crate::literals::assignable(have, want).0 == Some(true) { return false; }
        let text = if crate::literals::is_strlit(strip(have)) { web_decoded_literal(tok) } else { None };
        if text.is_some_and(|s| crate::http::local_path_text(&s)) { self.eff.add("alloc", "proved", Some(tok)); return true; }
        self.typ("E-TYP-040", format!("{what} needs a proved local path literal; use `LocalPath.parse(text) or fail` (Platform 4.1)"), tok, &want.show(), &have.show(), what, "LANG-06-01");
        true
    }

    fn web_form_fields(&self, t: &Type) -> Option<Vec<(String, Type)>> {
        let d = self.decl_of(t)?;
        if d.kind != "class" || d.module == "fortis.prelude" || d.model_key.is_some() { return None; }
        let subst = self.recv_subst(t, &d);
        Some(d.fields.iter().map(|(n, (ft, _, _))| (n.clone(), self.subst(ft, &subst))).collect())
    }

    fn web_form_field_supported(&self, t: &Type) -> bool {
        let t = if let Type::Optional(inner) = t { inner.as_ref() } else { t };
        if t.is_optional() { return false; }
        if self.web_kit_type(t, "fortis.host", &["Secret"]) {
            return matches!(t, Type::Named(n) if n.args.len() == 1 && (n.args[0] == string() || matches!(&n.args[0], Type::Refined { base, kind, .. } if Type::Named(base.clone()) == string() && kind == "scalars")));
        }
        self.http_domain(t).is_some()
    }

    fn web_check_form(&mut self, pt: &Type, place: &str, method: &str, body_count: usize, nm: &Token, label: &str, route: &str, pn: &str) -> bool {
        if !self.web_kit_type(pt, "fortis.web.forms", &["Form"]) { return false; }
        if place != "body" || !["POST", "PUT", "PATCH"].contains(&method) || body_count != 1 {
            self.http_rec("E-HTTP-002", format!("{label}: form parameter `{pn}` binds the whole body of POST, PUT or PATCH, beside no other body-bound parameter (Platform 4.1)"), nm, label, route, pn);
        }
        let fields = if let Type::Named(n) = pt { n.args.first().and_then(|t| self.web_form_fields(t)) } else { None };
        if let Some(fields) = fields {
            for (field, ft) in fields {
                if !self.web_form_field_supported(&ft) {
                    self.http_rec("E-HTTP-002", format!("{label}: form field `{field}: {}` is not an integer, String, Bool, payload-free enum, Secret[String] or one optional layer of those (Platform 4.1)", ft.show()), nm, label, route, &field);
                }
            }
        } else {
            self.http_rec("E-HTTP-002", format!("{label}: `{pn}` needs Form[T] with a class T (Platform 4.1)"), nm, label, route, pn);
        }
        true
    }

    pub fn web_shown_field(&mut self, recv: &Type, mtok: &Token, al: Option<N<'a>>) {
        if !["text", "error", "input"].contains(&mtok.text.as_str()) || !self.web_kit_type(recv, "fortis.web.forms", &["Shown"]) { return; }
        let args: Vec<_> = al.into_iter().flat_map(|a| a.kids().into_iter().filter_map(|c| c.node())).filter(|a| matches!(a.name(), "arg" | "constArg")).collect();
        let arg = args.iter().find(|a| { let ts = a.direct_tokens(); ts.len() > 1 && ts[0].text == "field" && ts[1].text == ":" })
            .or_else(|| args.iter().find(|a| { let ts = a.direct_tokens(); ts.len() < 2 || ts[1].text != ":" }));
        let ts = arg.and_then(|a| a.find("expr").or_else(|| a.find("constExpr"))).map(|e| e.tokens()).unwrap_or_default();
        let value = if ts.len() == 1 { web_decoded_literal(ts[0]) } else { None };
        let fields = if let Type::Named(n) = recv { n.args.first().and_then(|t| self.web_form_fields(t)) } else { None };
        if value.as_ref().zip(fields.as_ref()).is_none_or(|(v, fs)| !fs.iter().any(|(n, _)| n == v)) {
            self.typ("E-FORM-001", format!("Shown.{} needs a string literal naming a field of its form class; write the field name in quotes (Platform 4.1)", mtok.text), ts.first().copied().unwrap_or(mtok), "a literal field name", value.as_deref().unwrap_or("an expression"), &recv.show(), "PLAT-04-10");
        }
    }

    fn http_rec(&mut self, code: &str, msg: String, tok: &Token, endpoint: &str, route: &str, subject: &str) {
        let rule = match code {
            "E-HTTP-001" | "E-HTTP-003" => "PLAT-04-09",
            "E-HTTP-002" => "PLAT-04-10",
            "E-HTTP-004" => "PLAT-04-08",
            _ => "PLAT-04-01",
        };
        self.rec(code, msg, rule, tok, Json::obj([("endpoint", Json::str(endpoint)), ("route", Json::str(route)), ("subject", Json::str(subject))]));
    }

    /// (method, path expression, arguments) when the aspect the use applies resolves, by declaration, to the kit's `http`.
    pub fn kit_application(&self, u: N<'a>) -> Option<(String, Option<N<'a>>, Vec<(Option<String>, Option<N<'a>>)>)> {
        let nm = u.direct_tokens()[1].text.clone();
        let mut d = self.dc.table.get(&nm).cloned();
        let mut method = String::new();
        let mut seen: Vec<String> = Vec::new();
        while let Some(cur) = d.clone() {
            if cur.kind != "aspect" || seen.contains(&cur.name) {
                break;
            }
            seen.push(cur.name.clone());
            let a = cur.aspect.as_ref()?;
            let (bname, bal, _) = match &a.base {
                None => break,
                Some(b) => b.clone(),
            };
            if let Some(bal) = bal {
                for c in bal.child_nodes("arg") {
                    let ats = c.direct_tokens();
                    if ats.len() > 1 && ats[0].text == "method" && ats[1].text == ":" {
                        let ets = c.find("expr").map(|e| e.tokens()).unwrap_or_default();
                        if ets.len() == 1 {
                            method = ets[0].text.clone();
                        }
                    }
                }
            }
            d = a.base_decl.borrow().clone().or_else(|| self.dc.table.get(&bname).cloned());
        }
        let d = d?;
        if d.kind != "aspect" || d.name != "http" || d.module != KIT {
            return None;
        }
        let args = use_args(u);
        let path = args.iter().find(|(l, _)| l.as_deref() == Some("path")).or_else(|| args.iter().find(|(l, _)| l.is_none())).and_then(|(_, e)| *e);
        for (l, e) in &args {
            if l.as_deref() == Some("method") {
                if let Some(t) = e.and_then(|e| e.tokens().last().cloned()) {
                    method = t.text.clone();
                }
            }
        }
        Some((method, path, args))
    }

    /// The interface among `names`, declared by the kit or `fortis.security` (or the core's `Authority`), that the
    /// type's declaration implements directly.
    pub fn kit_iface(&self, t: &Type, names: &[&str]) -> Option<NamedT> {
        let d = self.decl_of(t)?;
        for i in &d.implements {
            if names.contains(&i.name.as_str()) {
                if let Some(idecl) = self.dc.resolve_type(&Type::Named(i.clone()), None) {
                    if idecl.module == KIT || idecl.module == SECURITY || (i.name == "Authority" && idecl.module.starts_with("fortis")) {
                        return Some(i.clone());
                    }
                }
            }
        }
        None
    }

    fn http_is_context(&self, t: &Type) -> bool {
        let mut t = peel(t);
        if let Type::Named(n) = t {
            if n.name == "Shared" && !n.args.is_empty() {
                t = &n.args[0];
            }
        }
        self.kit_iface(t, &["ServerContext", "Identity", "Authority"]).is_some()
    }

    pub fn http_domain(&self, t: &Type) -> Option<Domain> {
        let mut t = t.clone();
        for _ in 0..8 {
            if let Some((lo, hi)) = int_bounds(&t) {
                return Some(Domain::Int(Some(lo), Some(hi)));
            }
            match &t {
                Type::Refined { base, lo, hi, kind } => {
                    if base.package.is_empty() && base.name == "String" && kind == "scalars" {
                        return Some(Domain::Str(*lo, *hi));
                    }
                    return None;
                }
                Type::Named(n) => {
                    if n.package.is_empty() && n.name == "Bool" {
                        return Some(Domain::Bool);
                    }
                    if n.package.is_empty() && n.name == "String" {
                        return Some(Domain::Str(None, None));
                    }
                    let d = self.decl_of(&t)?;
                    if d.kind == "enum" && !d.variants.is_empty() && d.variants.iter().all(|(_, p)| p.is_empty()) {
                        let mut vs: Vec<String> = d.variants.iter().map(|(k, _)| k.clone()).collect();
                        vs.sort();
                        return Some(Domain::Enum(vs));
                    }
                    if d.kind == "type" {
                        if let Some(a) = &d.alias {
                            t = a.clone();
                            continue;
                        }
                    }
                    return None;
                }
                _ => return None,
            }
        }
        None
    }

    /// The kit's rules for one endpoint, after the generic aspect rules have bound its arguments (LR 11.8).
    pub fn http_check_endpoint(&mut self, sig: &Sig<'a>, label: &str, u: N<'a>, nm: &Token) {
        let (method, path_e, args) = match self.kit_application(u) {
            Some(x) => x,
            None => return,
        };
        let path = match literal_text(path_e) {
            Some(p) => p,
            None => {
                let t = path_e.map(|e| e.tokens()[0].clone()).unwrap_or_else(|| nm.clone());
                self.asp_err(format!("@{}: the route template is a string literal (11.8)", nm.text), &t, "a string literal", "an expression", "path");
                return;
            }
        };
        let route = format!("{method} {path}");
        for (key, e) in &args {
            if key.as_deref() == Some("limits") {
                if let Some(e) = e { self.http_check_limits(*e, label, &route); }
            }
        }
        let ptok = path_e.unwrap().tokens()[0].clone();
        let segments = match parse_template(&path) {
            Ok(s) => s,
            Err(problem) => {
                self.http_rec("E-HTTP-003", format!("{label}: `{path}` is not a route template: {problem} (Platform 4.1)"), &ptok, label, &route, &path);
                return;
            }
        };
        let has: Vec<String> = args.iter().filter_map(|(l, _)| l.clone()).collect();
        let identities: Vec<(String, Type)> = sig.params.iter().filter(|(_, pt, _)| self.kit_iface(peel(pt), &["Identity"]).is_some()).map(|(pn, pt, _)| (pn.clone(), pt.clone())).collect();
        let auth_e = args.iter().find(|(l, _)| l.as_deref() == Some("auth")).and_then(|(_, e)| *e);
        let auth_null = auth_e.map_or(true, |e| e.tokens().iter().map(|t| t.text.as_str()).collect::<Vec<_>>() == ["null"]);
        if let (Some(ae), false) = (auth_e, auth_null) {
            let rule_t = self.infer(Some(ae), &env_new(None), None);
            let text = ae.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
            match self.kit_iface(&rule_t, &["Authorisation"]) {
                Some(g) if g.args.len() == 1 => {
                    let c = g.args[0].clone();
                    let whos: Vec<String> = sig.params.iter().filter(|(_, pt, _)| unrefined(peel(pt)) == unrefined(&c)).map(|(pn, _, _)| pn.clone()).collect();
                    if whos.is_empty() {
                        self.asp_err(format!("@{}: `auth: {text}` grants to {}, so {label} takes `who: {}`; it has none", nm.text, c.show(), c.show()), nm, &format!("who: {}", c.show()), "no such parameter", "who");
                    } else if whos.len() > 1 {
                        self.asp_err(format!("@{}: {label} takes {} twice ({}); the caller is one parameter", nm.text, c.show(), whos.join(" and ")), nm, &format!("one {} parameter", c.show()), &whos.join(", "), "who");
                    }
                    for (pn, pt) in &identities {
                        if unrefined(peel(pt)) != unrefined(&c) {
                            self.asp_err(format!("@{}: `{pn}: {}` is a caller, but `auth:` grants to {}", nm.text, pt.show(), c.show()), nm, &c.show(), &pt.show(), pn);
                        }
                    }
                }
                _ => {
                    let t0 = ae.tokens()[0].clone();
                    self.asp_err(format!("@{}: `auth:` names a value of {}, which does not implement Authorisation[C] (Platform 4.1)", nm.text, rule_t.show()), &t0, "a rule implementing Authorisation[C]", &rule_t.show(), "auth");
                }
            }
        } else if let Some((pn, pt)) = identities.first() {
            self.asp_err(format!("@{}: `{pn}: {}` is the caller, which an endpoint takes only with `auth:` (Platform 4.1)", nm.text, pt.show()), nm, "an `auth:` rule", "absent", pn);
        }
        if let Some(e) = args.iter().find(|(l, _)| l.as_deref() == Some("status")).and_then(|(_, e)| *e) {
            let ts = e.tokens();
            let status = self.infer(Some(e), &env_new(None), None);
            if !int_bounds(&status).is_some_and(|(lo, hi)| lo >= 200 && hi <= 299) {
                self.asp_err(format!("@{}: a success status must be proved from 200 to 299 (Platform 4.1)", nm.text), ts.first().copied().unwrap_or(nm), "200..299", &ts.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" "), "status");
            }
        }
        if has.iter().any(|h| h == "responses") && has.iter().any(|h| h == "status") {
            self.asp_err(format!("@{}: `status:` is the status of a body type; an envelope's statuses are its `responses:` map", nm.text), nm, "status: or responses:", "both", "status");
        }
        if !has.iter().any(|h| h == "responses") {
            let ret = sig.ret.clone();
            let shown = ret.show();
            if shown != "Void" && shown != "<unknown>" && !self.web_page_result(&ret) && !self.dc.implements(&ret, "Encodable") {
                self.http_rec("E-HTTP-002", format!("{label} returns {shown}, which is not Encodable, so it cannot be a response body (Platform 4.5)"), nm, label, &route, &shown);
            }
        }
        if let Some(fe) = args.iter().find(|(l, _)| l.as_deref() == Some("failures")).and_then(|(_, e)| *e) {
            self.http_check_failures(fe, nm);
        }
        if let Some(re) = args.iter().find(|(l, _)| l.as_deref() == Some("responses")).and_then(|(_, e)| *e) {
            self.http_check_responses(re, nm);
        }
        let kinds: Vec<(String, bool)> = sig.params.iter().map(|(pn, pt, _)| (pn.clone(), self.http_is_context(pt))).collect();
        let binding_method = if method == "HEAD" && self.web_page_result(&sig.ret) { "GET" } else { &method };
        let (places, problems) = bind(binding_method, &segments, &kinds);
        for (code, pn, msg) in problems {
            self.http_rec(code, format!("{label}: {msg} (Platform 4.1)"), &ptok, label, &route, &pn);
        }
        if let Some(le) = args.iter().find(|(l, _)| l.as_deref() == Some("lenient")).and_then(|(_, e)| *e) {
            self.http_check_lenient(le, nm, &places);
        }
        for (pn, pt, _) in sig.params.clone() {
            let place = places.iter().find(|(n, _)| *n == pn).map(|(_, p)| *p).unwrap_or("");
            if self.web_check_form(&pt, place, &method, places.iter().filter(|(_, p)| *p == "body").count(), nm, label, &route, &pn) { continue; }
            if place == "path" && self.http_domain(&pt).is_none() {
                self.http_rec("E-HTTP-003", format!("{label}: the path parameter `{pn}: {}` is outside the path-type domain (integers, Bool, enums without payloads, String and newtypes over them; Platform 4.1)", pt.show()), &ptok, label, &route, &pn);
            } else if (place == "query" || place == "body") && !self.dc.implements(peel(&pt), "Decodable") {
                self.http_rec("E-HTTP-002", format!("{label}: the {place} parameter `{pn}: {}` is not Decodable, so no request can supply it (Platform 4.5)", pt.show()), nm, label, &route, &pn);
            }
        }
    }

    /// `lenient: { note: true }`: each key a body- or query-bound parameter, each value `true` (Platform 4.5; X-920).
    fn http_check_lenient(&mut self, e: N<'a>, nm: &Token, places: &[(String, &'static str)]) {
        let ts: Vec<&Token> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
        if ts.first().map_or(true, |t| t.text != "{") {
            let t0 = ts.first().map(|t| (*t).clone()).unwrap_or_else(|| nm.clone());
            let shown = ts.iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
            self.asp_err(format!("@{}: `lenient:` is written `{{ parameter: true }}`", nm.text), &t0, "{ parameter: true }", &shown, "lenient");
            return;
        }
        let inner: Vec<&Token> = ts[1..ts.len() - 1].to_vec();
        let mut i = 0;
        while i < inner.len() {
            if i + 2 >= inner.len() || inner[i + 1].text != ":" {
                let t = inner[i].clone();
                self.asp_err(format!("@{}: `lenient:` is written `{{ parameter: true }}`", nm.text), &t, "parameter: true", &t.text, "lenient");
                return;
            }
            let (k, v) = (inner[i].clone(), inner[i + 2].clone());
            let place = places.iter().find(|(n, _)| *n == k.text).map(|(_, p)| *p).unwrap_or("");
            if place != "body" && place != "query" {
                self.asp_err(format!("@{}: `{}` in `lenient:` is not a body- or query-bound parameter", nm.text, k.text), &k, "a request-bound parameter", &k.text, "lenient");
            }
            if v.text != "true" {
                self.asp_err(format!("@{}: `lenient:` lists a parameter with `true`; `{}` lists none", nm.text, v.text), &v, "true", &v.text, "lenient");
            }
            i += 3;
            if i < inner.len() && inner[i].text == "," {
                i += 1;
            }
        }
    }

    /// `responses: { Found: 200, Missing: 404 }`: the variant map's keys are judged as any VariantMap's (6.9; X-1173),
    /// and each value is the status of its variant, an integer literal from 100 to 599 (Platform 4.1; X-1182, D-1646).
    /// checker/http.py's `check_responses`.
    fn http_check_responses(&mut self, e: N<'a>, nm: &Token) {
        let ts: Vec<&Token> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
        let shape = |ts: &[&Token]| ts.iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
        if ts.len() == 1 && ts[0].text == "null" {
            return;
        }
        if ts.first().map_or(true, |t| t.text != "{") {
            let t0 = ts.first().map(|t| (*t).clone()).unwrap_or_else(|| nm.clone());
            self.asp_err(format!("@{}: `responses:` is a map written `{{ Variant: status }}`", nm.text), &t0, "{ Variant: status }", &shape(&ts), "responses");
            return;
        }
        // the literal below its single-node wrappers (`expr`, `constExpr` and the like)
        let mut lit = e;
        while lit.kids().first().and_then(|k| k.tok()).map_or(true, |t| t.text != "{") {
            let nodes: Vec<N<'a>> = lit.kids().into_iter().filter_map(|k| k.node()).collect();
            if nodes.len() != 1 {
                return; // not a map literal: the generic aspect rule has judged its type
            }
            lit = nodes[0];
        }
        let kids = lit.kids();
        let mut keys: Vec<Token> = kids.iter().filter(|k| k.is("ident")).filter_map(|k| k.node()).map(|n| n.tokens()[0].clone()).collect();
        if keys.is_empty() {
            keys = kids.iter().filter_map(|k| k.tok()).filter(|t| matches!(t.kind, Kind::Lower | Kind::Upper | Kind::Kw)).cloned().collect();
        }
        let values: Vec<N<'a>> = kids.iter().filter(|k| k.is("expr") || k.is("constExpr")).filter_map(|k| k.node()).collect();
        for (k, v) in keys.iter().zip(values) {
            let vts: Vec<&Token> = v.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
            let status = if vts.len() == 1 && vts[0].kind == Kind::Int { Some(crate::literals::parse_int(&vts[0].text)) } else { None };
            if !status.map_or(false, |s| (100..=599).contains(&s)) {
                let shown = shape(&vts);
                let at = vts.first().map(|t| (*t).clone()).unwrap_or_else(|| k.clone());
                self.asp_err(format!("@{}: the status of `{}` is `{shown}`; a response's status is an integer literal from 100 to 599 (Platform 4.1)", nm.text, k.text), &at, "100..599", &shown, "responses");
            }
        }
    }

    /// `failures: { NoSuchOrder: 404 }`: each key a declared error, named once, each value a status 400 to 599, in any
    /// integer literal spelling (3.5).
    fn http_check_failures(&mut self, e: N<'a>, nm: &Token) {
        let ts = e.tokens();
        let shape = |ts: &[&Token]| ts.iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
        if ts.first().map_or(true, |t| t.text != "{") {
            let t0 = ts.first().map(|t| (*t).clone()).unwrap_or_else(|| nm.clone());
            self.asp_err(format!("@{}: `failures:` is a map written `{{ ErrorType: status }}`", nm.text), &t0, "{ ErrorType: status }", &shape(&ts), "failures");
            return;
        }
        let inner: Vec<&Token> = ts[1..ts.len() - 1].iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).cloned().collect();
        let mut seen: Vec<String> = Vec::new();
        let mut i = 0;
        while i < inner.len() {
            if i + 2 >= inner.len() || inner[i + 1].text != ":" {
                let t = inner[i].clone();
                self.asp_err(format!("@{}: `failures:` is a map written `{{ ErrorType: status }}`", nm.text), &t, "ErrorType: status", &t.text, "failures");
                return;
            }
            let (k, v) = (inner[i].clone(), inner[i + 2].clone());
            let d = self.dc.table.get(&k.text).cloned();
            if d.as_ref().map_or(true, |d| d.kind != "error") {
                self.asp_err(format!("@{}: `{}` in `failures:` is not a declared error", nm.text, k.text), &k, "an error declaration", &k.text, "failures");
            } else if seen.contains(&k.text) {
                self.asp_err(format!("@{}: `{}` is in `failures:` twice", nm.text, k.text), &k, "one entry per error", &k.text, "failures");
            }
            seen.push(k.text.clone());
            let status = if v.kind == Kind::Int { Some(crate::literals::parse_int(&v.text)) } else { None };
            if !status.map_or(false, |s| (400..=599).contains(&s)) {
                self.asp_err(format!("@{}: the status of `{}` is `{}`; a failure's status is 400 to 599", nm.text, k.text, v.text), &v, "400..599", &v.text, "failures");
            }
            i += 3;
            if i < inner.len() && inner[i].text == "," {
                i += 1;
            }
        }
    }

    /// What a `Routes.of` argument names: Ok(Some(endpoint)), Ok(None) for a group (with its declaration when a
    /// constant), or Err for neither.
    fn http_endpoint_of(&mut self, e: N<'a>) -> Result<(Option<Endpoint>, Option<DeclRef<'a>>), ()> {
        let ts: Vec<&Token> = e.tokens().into_iter().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
        let texts: Vec<&str> = ts.iter().map(|t| t.text.as_str()).collect();
        let mut found: Option<(Sig<'a>, Vec<N<'a>>, String)> = None;
        if ts.len() == 1 && ts[0].kind == Kind::Lower {
            if let Some(d) = self.dc.table.get(texts[0]).cloned() {
                if d.kind == "const" {
                    return Ok((None, Some(d)));
                }
                if d.kind == "func" {
                    if let Some(s) = &d.sig {
                        found = Some((s.clone(), d.aspects.clone(), format!("function {}", d.name)));
                    }
                }
            }
        } else if ts.len() == 3 && texts[1] == "." && ts[2].kind == Kind::Lower {
            let key = format!("{}.{}", texts[0], texts[2]);
            if let Some(d) = self.dc.table.get(&key).cloned() {
                if d.kind == "const" {
                    return Ok((None, Some(d)));
                }
                if d.kind == "func" {
                    if let Some(s) = &d.sig {
                        found = Some((s.clone(), d.aspects.clone(), format!("function {key}")));
                    }
                }
            } else if ts[0].kind == Kind::Upper {
                if let Some(cd) = self.dc.table.get(texts[0]).cloned() {
                    if let Some(s) = cd.methods.get(texts[2]) {
                        found = Some((s.clone(), s.aspects.clone(), format!("method {key}")));
                    }
                }
            }
        }
        let (sig, uses, label) = found.ok_or(())?;
        for u in uses {
            if let Some((method, path_e, _)) = self.kit_application(u) {
                let path = literal_text(path_e).ok_or(())?;
                let segments = match parse_template(&path) {
                    Ok(s) => s,
                    Err(_) => return Ok((None, None)),
                };
                let segs = segments
                    .iter()
                    .map(|s| match s {
                        Segment::Literal(t) => RouteSeg::Literal(t.clone()),
                        Segment::Param(p) => RouteSeg::Domain(sig.params.iter().find(|(n, _, _)| n == p).and_then(|(_, pt, _)| self.http_domain(pt)).unwrap_or(Domain::Str(None, None))),
                    })
                    .collect();
                let callers: Vec<(String, Type)> = sig.params.iter().filter(|(_, pt, _)| self.kit_iface(peel(pt), &["Identity"]).is_some()).map(|(pn, pt, _)| (pn.clone(), pt.clone())).collect();
                let caller_decls = callers.iter().map(|(_, pt)| self.decl_of(peel(pt)).map(|d| (d.name.clone(), d.module.clone(), d.package.clone()))).collect();
                return Ok((Some(Endpoint { label, method, path, segments: segs, tok: ts[0].clone(), callers, caller_decls }), None));
            }
        }
        Err(())
    }

    /// The endpoints of the route group `g`, its own groups' included, in argument order, each group once (`seen` holds
    /// `module\0name` keys), wherever each group is declared: a group of another module names its endpoints and
    /// groups by that module's imports, so they are read in its table (Platform 2.3, 4.1; X-897, D-1133); a port of
    /// checker/http.py `group_routes`.
    fn http_group_routes(&mut self, g: &DeclRef<'a>, seen: &mut Vec<String>, at: &Token) -> Vec<Endpoint> {
        let key = format!("{}\0{}", g.module, g.name);
        if seen.contains(&key) {
            return Vec::new();
        }
        seen.push(key);
        if g.module == KIT && g.kind == "const" && g.name == "operations" {
            return Self::operations_routes(at);
        }
        let foreign = g.module != self.dc.module_name;
        let saved = foreign.then(|| {
            let home = self.dc.home_table(g);
            std::mem::replace(&mut self.dc.table, home)
        });
        let found: Vec<_> = Self::http_group_args(g).unwrap_or_default().into_iter().map(|e| self.http_endpoint_of(e)).collect();
        if let Some(table) = saved {
            self.dc.table = table;
        }
        let mut out = Vec::new();
        for f in found {
            match f {
                Ok((Some(ep), _)) => out.push(ep),
                Ok((None, Some(inner))) => {
                    let mut sub = self.http_group_routes(&inner, seen, at);
                    out.append(&mut sub);
                }
                _ => {}
            }
        }
        out
    }

    /// A route group is a constant initialised with `Routes.of(...)` (Platform 4.1, PLAT-04-09; D-1156): one initialised
    /// otherwise (`const extras: Routes = raw`) would name routes no checker sees and no backend serves, so naming it as a
    /// group is E-TYP-040, at the name. Returns whether it was refused. A port of checker/http.py `group_unformed`.
    pub fn http_group_unformed(&mut self, g: &DeclRef<'a>, tok: &Token) -> bool {
        if Self::http_group_args(g).is_some() {
            return false;
        }
        let name = g.name.clone();
        self.typ("E-TYP-040", format!("`{name}` is named as a route group, but a route group is a constant initialised with `Routes.of(...)`: write `const {name}: Routes = Routes.of(...)`, naming its endpoints and groups (Platform 4.1)"), tok, "a constant initialised with Routes.of", &name, "Routes group", "PLAT-04-09");
        true
    }

    /// The routes of the kit's `operations` group, `GET /health`, `/ready` and `/metrics` (Platform 6.6; D-1158). Its
    /// endpoints are declared in the kit, whose names a module loads only as it imports them, so they are given here, as
    /// both hosts give them, at `at`, where the group is named. A port of checker/http.py `operations_routes`.
    fn operations_routes(at: &Token) -> Vec<Endpoint> {
        [("health", "/health"), ("ready", "/ready"), ("metrics", "/metrics")]
            .iter()
            .map(|(n, path)| Endpoint {
                label: format!("the kit's operations route {n}"),
                method: "GET".into(),
                path: path.to_string(),
                segments: vec![RouteSeg::Literal(path[1..].to_string())],
                tok: at.clone(),
                callers: vec![],
                caller_decls: vec![],
            })
            .collect()
    }

    pub fn http_group_args(d: &DeclRef<'a>) -> Option<Vec<N<'a>>> {
        let node = d.node?;
        for n in node.walk() {
            let al = n.kids().into_iter().filter_map(|k| k.node()).find(|k| k.name() == "argList" || k.name() == "constArgList");
            let words: Vec<String> = n.tokens().iter().take(4).map(|t| t.text.clone()).collect();
            if let Some(al) = al {
                if words == ["Routes", ".", "of", "("] {
                    return Some(Self::arg_nodes(Some(al)).into_iter().filter_map(Self::arg_expr).collect());
                }
            }
        }
        None
    }

    /// `Routes.of(a, b, ...)`: each argument names an endpoint or a group; two routes of the group, its own groups'
    /// included, that match one request are `E-HTTP-001` (Platform 4.1, PLAT-04-09).
    pub fn http_route_group(&mut self, d: &DeclRef<'a>, al: Option<N<'a>>, env: &Env) -> Type {
        let mut routes: Vec<Endpoint> = Vec::new();
        let mut seen_groups: Vec<String> = Vec::new();
        let top: Vec<N<'a>> = Self::arg_nodes(al).into_iter().filter_map(Self::arg_expr).collect();
        let mut stack: Vec<(Vec<N<'a>>, bool)> = vec![(top, true)];
        while let Some((args, is_top)) = stack.pop() {
            for e in args {
                match self.http_endpoint_of(e) {
                    Err(()) => {
                        if is_top {
                            let text = e.tokens().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
                            let t0 = e.tokens()[0].clone();
                            self.typ("E-TYP-040", format!("`Routes.of` takes endpoints (functions or methods carrying @http or a specialisation) and route groups, named by declaration; `{text}` is neither"), &t0, "an endpoint or a Routes group", &text, "Routes.of", "PLAT-04-09");
                        }
                    }
                    Ok((Some(ep), _)) => routes.push(ep),
                    Ok((None, None)) => {}
                    Ok((None, Some(g))) => {
                        if is_top && self.http_group_unformed(&g, &e.tokens()[0].clone()) {
                            continue;
                        }
                        if is_top {
                            self.infer(Some(e), env, None);
                        }
                        // expand in place so the order of routes follows the arguments, as the Python peer does
                        let mut sub = self.http_group_routes(&g, &mut seen_groups, &e.tokens()[0].clone());
                        routes.append(&mut sub);
                    }
                }
            }
        }
        for i in 0..routes.len() {
            for j in i + 1..routes.len() {
                let (a, b) = (&routes[i], &routes[j]);
                if a.label != b.label && conflict((&a.method, &a.segments), (&b.method, &b.segments)) {
                    let msg = format!("{} ({} {}) and {} ({} {}) match the same request (Platform 4.1)", a.label, a.method, a.path, b.label, b.method, b.path);
                    let (tok, bl, route, al_) = (b.tok.clone(), b.label.clone(), format!("{} {}", b.method, b.path), a.label.clone());
                    self.http_rec("E-HTTP-001", msg, &tok, &bl, &route, &al_);
                }
            }
        }
        named_of_decl(d, vec![])
    }

    fn collect_group(me: &mut Self, args: Vec<N<'a>>, seen_groups: &mut Vec<String>, at: &Token) -> Vec<Endpoint> {
        let mut out = Vec::new();
        for e in args {
            match me.http_endpoint_of(e) {
                Ok((Some(ep), _)) => out.push(ep),
                Ok((None, Some(g))) => {
                    let mut sub = me.http_group_routes(&g, seen_groups, at);
                    out.append(&mut sub);
                }
                _ => {}
            }
        }
        out
    }

    /// An endpoint's caller (`who`, the parameter whose type implements `Identity`) has the type the head's `caller:`
    /// names, which `run(authenticate:)` gives (R19, AQ1; X-929): `E-APP-002` at the route's entry otherwise, and when
    /// the head names no caller; a port of checker/heads.py `_check_callers`. A name the module cannot see is the
    /// resolver's.
    fn http_head_callers(&mut self, h: &fortis_di::application::Head, routes: &[(usize, Token, Endpoint)]) {
        let want = h.caller.as_ref().and_then(|c| self.dc.table.get(&c.text()).cloned());
        if h.caller.is_some() && want.as_ref().map_or(true, |w| w.kind == "unknown") {
            return;
        }
        let mut seen: Vec<(String, String)> = Vec::new();
        for (_, at, ep) in routes {
            for (pn, pt) in &ep.callers {
                if seen.contains(&(ep.label.clone(), pn.clone())) {
                    continue;
                }
                seen.push((ep.label.clone(), pn.clone()));
                let shown = peel(pt).show();
                let candidates: Vec<String> = h.caller.iter().map(|c| c.text()).collect();
                let fields = Json::obj([("application", Json::str(&h.name)), ("entry", Json::str("routes")), ("candidates", Json::strs(candidates))]);
                let msg = match (&h.caller, &want) {
                    (None, _) => Some(format!(
                        "the route {} takes the caller `{pn}: {shown}`, but the application {} names no caller: write `caller: {shown}` in the head, so that `run(authenticate:)` takes an authenticator of it (Platform 2.3; AQ1, X-929)",
                        ep.label, h.name
                    )),
                    (Some(c), Some(w)) => {
                        let at_home = ep.callers.iter().position(|(n, _)| n == pn).and_then(|i| ep.caller_decls.get(i).cloned());
                        let ident = at_home.unwrap_or_else(|| self.decl_of(peel(pt)).map(|d| (d.name.clone(), d.module.clone(), d.package.clone())));
                        let same = ident.is_some_and(|(name, module, package)| name == w.name && module == w.module && package == w.package);
                        (!same).then(|| {
                            format!(
                                "the route {} takes the caller `{pn}: {shown}`, but the caller of the application {} is {}, which `run(authenticate:)` gives every endpoint (Platform 2.3; AQ1, X-929)",
                                ep.label,
                                h.name,
                                c.text()
                            )
                        })
                    }
                    _ => None,
                };
                if let Some(msg) = msg {
                    self.rec("E-APP-002", msg, fortis_di::application::RULE, at, fields);
                }
            }
        }
    }

    /// The `application` head's `routes:` entries (Platform 2.3; X-901): two routes from different entries that match
    /// one request are `E-HTTP-001`, at the later entry; a group entry's routes include those of every group of the
    /// module it names, and two routes of one group entry are that group's conflict, reported where it is declared
    /// (fortis-types `heads`, checker/heads.py `route_conflicts`).
    pub fn http_head_routes(&mut self, entries: Vec<N<'a>>, head: &fortis_di::application::Head) {
        let mut routes: Vec<(usize, Token, Endpoint)> = Vec::new();
        let mut seen_groups: Vec<String> = Vec::new();
        for (i, e) in entries.into_iter().enumerate() {
            let Some(at) = e.tokens().into_iter().find(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).cloned() else { continue };
            if let Ok((None, Some(g))) = self.http_endpoint_of(e) {
                if self.http_group_unformed(&g, &at) {
                    continue;
                }
            }
            for ep in Self::collect_group(self, vec![e], &mut seen_groups, &at) {
                routes.push((i, at.clone(), ep));
            }
        }
        self.http_head_callers(head, &routes);
        for i in 0..routes.len() {
            for j in i + 1..routes.len() {
                let ((ia, _, a), (ib, at, b)) = (&routes[i], &routes[j]);
                if ia != ib && a.label != b.label && conflict((&a.method, &a.segments), (&b.method, &b.segments)) {
                    let msg = format!(
                        "{} ({} {}) and {} ({} {}), both routes of the application, match the same request (Platform 4.1)",
                        a.label, a.method, a.path, b.label, b.method, b.path
                    );
                    let (tok, bl, route, al) = (at.clone(), b.label.clone(), format!("{} {}", b.method, b.path), a.label.clone());
                    self.http_rec("E-HTTP-001", msg, &tok, &bl, &route, &al);
                }
            }
        }
    }
}

fn web_decoded_literal(tok: &Token) -> Option<String> {
    if tok.kind == Kind::Raw { return Some(tok.text[3..tok.text.len()-3].to_string()); }
    if tok.kind != Kind::Str || tok.text.contains("${") { return None; }
    let mut chars = tok.text[1..tok.text.len()-1].chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { match chars.next()? { 'n' => '\n', 'r' => '\r', 't' => '\t', '0' => '\0', c => c } } else { c });
    }
    Some(out)
}

/// Direct metadata fields, excluding fields of nested records.
pub fn limit_fields(e: N<'_>) -> Vec<(String, N<'_>)> {
    if e.tokens().first().is_some_and(|t| t.text == "{") {
        if let Some(r) = e.find("recordLit") {
            let keys: Vec<_> = r.child_nodes("ident").iter().map(|k| k.tokens()[0].text.clone()).collect();
            return keys.into_iter().zip(r.child_nodes("expr")).collect();
        }
    }
    e.find("argList").or_else(|| e.find("constArgList")).map(|a| {
        a.child_nodes("arg").into_iter().chain(a.child_nodes("constArg")).filter_map(|a| {
            let t = a.direct_tokens();
            if t.len() > 1 && t[1].text == ":" {
                Some((t[0].text.clone(), a.find("expr").or_else(|| a.find("constExpr"))?))
            } else { None }
        }).collect()
    }).unwrap_or_default()
}

impl<'a> Typer<'a> {
    pub fn http_limit_record(&mut self, pt: &Type, e: N<'a>, env: &Env, aspect: &str) -> bool {
        let Some(d) = self.decl_of(peel(pt)) else { return false };
        if d.module != KIT || !matches!(d.name.as_str(), "HttpLimits" | "Rate") || e.tokens()[0].text != "{" { return false }
        let mut given = BTreeSet::new();
        for (key, value) in limit_fields(e) {
            if !given.insert(key.clone()) || !d.fields.contains(&key) {
                self.asp_err(format!("@{aspect}: unknown or repeated limit field `{key}`"), value.tokens()[0], "a declared field once", &key, &key);
                continue;
            }
            let ft = &d.fields.get(&key).unwrap().0;
            if !self.http_limit_record(ft, value, env, aspect) {
                self.type_aspect_arg(&key, ft, Some(value), env, aspect, Some(key.as_str()));
                let t = self.infer(Some(value), env, Some(ft));
                self.expect(&t, ft, value.tokens()[0], &format!("limit `{key}`"));
            }
        }
        for (key, (_, _, default)) in d.fields.iter() {
            if !default && !given.contains(key) {
                self.asp_err(format!("@{aspect}: limit field `{key}` is required"), e.tokens()[0], key, "absent", key);
            }
        }
        true
    }

    /// Aspect values have ordinary expression precedence; fold their integer subexpressions without locals.
    pub fn http_constant_int(&self, e: N<'a>) -> Option<i128> {
        if let Some(n) = self.dc.const_int(C::N(e), &[], None) { return Some(n); }
        let ts = e.tokens();
        if ts.len() == 1 && ts[0].kind == Kind::Lower {
            let d = self.dc.table.get(&ts[0].text).filter(|d| d.kind == "const")?;
            let ce = d.node?.child_node("constExpr")?;
            return self.dc.const_int(C::N(ce), &[d.name.clone()], None);
        }
        let kids = e.kids();
        if kids.len() == 1 { return kids[0].node().and_then(|n| self.http_constant_int(n)); }
        if kids.len() == 3 && kids[0].tok().is_some_and(|t| t.text == "(") {
            return kids[1].node().and_then(|n| self.http_constant_int(n));
        }
        let mut value = kids.first()?.node().and_then(|n| self.http_constant_int(n))?;
        if kids.len() % 2 == 0 { return None; }
        for pair in kids[1..].chunks(2) {
            let rhs = self.http_constant_int(pair[1].node()?)?;
            value = match pair[0].tok()?.text.as_str() {
                "+" => value.checked_add(rhs)?, "-" => value.checked_sub(rhs)?,
                "*" => value.checked_mul(rhs)?, "/" => value.checked_div(rhs)?, "%" => value.checked_rem(rhs)?,
                _ => return None,
            };
        }
        Some(value)
    }

    pub fn http_limit_value(&self, mut e: N<'a>) -> N<'a> {
        let mut seen = BTreeSet::new();
        loop {
            let kids = e.kids();
            if kids.len() == 1 {
                if let Some(inner) = kids[0].node() { e = inner; continue; }
            }
            if kids.len() == 3 && kids[0].tok().is_some_and(|t| t.text == "(") && kids[2].tok().is_some_and(|t| t.text == ")") {
                if let Some(inner) = kids[1].node() { e = inner; continue; }
            }
            let ts = e.tokens();
            let key = ts.iter().map(|t| t.text.as_str()).collect::<String>();
            if !seen.insert(key.clone()) { break }
            let Some(d) = self.dc.table.get(&key).filter(|d| d.kind == "const") else { break };
            let Some(value) = d.node.and_then(|n| n.find("constExpr")) else { break };
            e = value;
        }
        e
    }

    pub fn http_constant_duration(&self, e: N<'a>, seen: &[String]) -> Option<i128> {
        let ts=e.tokens();
        if ts.len()==1 {
            let token=ts[0]; let text=token.text.replace('_', "");
            if token.kind==Kind::Dur {
                let pos=text.find(|c:char| c.is_ascii_alphabetic())?;
                let scale:i128=match &text[pos..] { "ns"=>1,"us"=>1000,"ms"=>1_000_000,"s"=>1_000_000_000,"min"=>60_000_000_000,"h"=>3_600_000_000_000,_=>return None };
                return text[..pos].parse::<i128>().ok()?.checked_mul(scale);
            }
            if token.kind==Kind::Int { return text.parse().ok() }
            if !seen.contains(&token.text) {
                let decl=self.dc.table.get(&token.text).filter(|d| d.kind=="const")?;
                let value=decl.node?.find("constExpr")?;
                let mut seen=seen.to_vec();seen.push(token.text.clone());
                return self.http_constant_duration(value,&seen);
            }
            return None
        }
        let kids=e.kids();
        if kids.len()==1 { return self.http_constant_duration(kids[0].node()?,seen) }
        if kids.len()==3 && kids[0].tok().is_some_and(|t| t.text=="(") { return self.http_constant_duration(kids[1].node()?,seen) }
        if kids.len()==2 && kids[0].tok().is_some_and(|t| t.text=="-" || t.text=="+") {
            let value=self.http_constant_duration(kids[1].node()?,seen)?;
            return if kids[0].tok()?.text=="-" {value.checked_neg()} else {Some(value)};
        }
        None
    }

    fn http_check_limits(&mut self, e: N<'a>, label: &str, route: &str) {
        let e = self.http_limit_value(e);
        let ts = e.tokens();
        if ts.len() == 1 && ts[0].text == "null" { return; }
        let kids = e.kids();
        let constructor = kids.len() >= 3 && kids[0].node().is_some_and(|n| n.name() == "typeRef")
            && kids[1].tok().is_some_and(|t| t.text == "(") && kids.last().and_then(|k| k.tok()).is_some_and(|t| t.text == ")");
        if e.name() != "recordLit" && !constructor {
            self.http_rec("E-HTTP-005", format!("{label}: limits must have an evaluable constant value (Platform 4.1)"), ts[0], label, route, "limits");
            return;
        }
        for (key, value) in limit_fields(e) {
            if key == "rate" {
                self.http_check_limits(value, label, route);
            } else if matches!(key.as_str(), "bodyBytes" | "requests") && self.http_constant_int(value).is_none() {
                self.http_rec("E-HTTP-005", format!("{label}: `{key}` must have an evaluable constant value (Platform 4.1)"), value.tokens()[0], label, route, &key);
            } else if matches!(key.as_str(), "timeout" | "per") {
                if self.http_constant_duration(value,&[]).is_some_and(|n| n <= 0) || (self.http_constant_duration(value,&[]).is_none() && self.http_limit_value(value).tokens().iter().map(|t|t.text.as_str()).collect::<String>() != "null") {
                    self.http_rec("E-HTTP-005", format!("{label}: `{key}` must be an evaluable positive constant duration (Platform 4.1; X-1050)"), value.tokens()[0], label, route, &key);
                }
            }
        }
    }
}
