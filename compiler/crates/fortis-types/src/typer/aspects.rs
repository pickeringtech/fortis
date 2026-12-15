//! Aspects (11.8), observation (13), pool launches (12.5), unsupported shapes (C.2) and defer (12.1).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};

use super::*;
use crate::decls::{tok_of, Decl, DeclChecker, DeclRef, Sig};
use crate::effects::Summary;
use crate::intervals::Facts;
use crate::owners::{root_of, Owners};
use crate::types::*;

pub type AspectChain<'a> = Vec<(DeclRef<'a>, BTreeMap<String, (Option<N<'a>>, Env)>, Token)>;

pub type AspectArg<'a> = (Option<String>, Option<N<'a>>, bool, Env);

/// A hook's scope keeps only the target's `self` of its target's parameters: the hook reaches the others through
/// `needs`, which binds them after, and every other name it writes is its aspect module's, a constant that shares a
/// target parameter's name included, on a function and on a method alike (LR 11.8; D-2368). checker/typer.py's
/// `hook_scope`.
fn hook_scope(e: &Env) {
    e.vars.borrow_mut().retain(|n, _| n == "self");
}

/// Moves and receiver reads inside interpolated expressions obey the same hook rules.
fn hook_tokens(block: N<'_>) -> Vec<Token> {
    fn visit(tokens: &[Token], out: &mut Vec<Token>) {
        for token in tokens {
            out.push(token.clone());
            for (source, _, _) in &token.interps {
                if let Ok(nested) = fortis_syntax::lexer::lex(source) { visit(&nested, out); }
            }
        }
    }
    let mut out = Vec::new();
    visit(&block.tokens().into_iter().cloned().collect::<Vec<_>>(), &mut out);
    out
}

impl<'a> Typer<'a> {
    pub fn asp_err(&mut self, msg: String, tok: &Token, expected: &str, actual: &str, span: &str) {
        self.typ("E-TYP-150", msg, tok, expected, actual, span, "LANG-11-09");
    }

    pub fn aspect_args(&self, al: Option<N<'a>>, env: &Env) -> Vec<AspectArg<'a>> {
        let mut out = Vec::new();
        let al = match al {
            Some(a) => a,
            None => return out,
        };
        for a in al.child_nodes("arg") {
            let ats = a.direct_tokens();
            let e = a.find("expr");
            if ats.first().map_or(false, |t| t.text == "...") {
                out.push((Some(ats[1].text.clone()), None, true, env.clone()));
            } else if ats.len() > 1 && ats[1].text == ":" {
                out.push((Some(ats[0].text.clone()), e, false, env.clone()));
            } else {
                out.push((None, e, false, env.clone()));
            }
        }
        out
    }

    /// `ret` is the target's success type: at every level the aspect's own type parameter `R` stands for it, in the
    /// level's parameters and so in the names it passes on, before any argument is judged (X-1334; checker/typer.py
    /// `resolve_aspect`).
    pub fn resolve_aspect(&mut self, d: &DeclRef<'a>, args: Vec<AspectArg<'a>>, tok: &Token, seen: &BTreeSet<String>, ret: Option<&Type>) -> (Option<DeclRef<'a>>, BTreeMap<String, (Option<N<'a>>, Env)>) {
        let a = d.aspect.as_ref().unwrap();
        let params: Vec<_> = match (&a.type_param, ret) {
            (Some(tp), Some(r)) => {
                let m = BTreeMap::from([(tp.clone(), r.clone())]);
                a.params.iter().map(|(pn, pt, hd)| (pn.clone(), self.subst(pt, &m), *hd)).collect()
            }
            _ => a.params.clone(),
        };
        let names_: Vec<String> = params.iter().map(|p| p.0.clone()).collect();
        let mut bound: BTreeMap<String, (Option<N<'a>>, Env)> = BTreeMap::new();
        let mut extra: Vec<AspectArg<'a>> = Vec::new();
        let mut positional = false;
        for (lbl, e, rest, env) in args {
            if rest {
                self.asp_err(format!("`...{}` forwards arguments only inside a specialisation `aspect x(...) = base(...)`", lbl.clone().unwrap_or_default()), tok, "named arguments", "...rest", &d.name);
                continue;
            }
            match lbl {
                None => {
                    if positional || params.is_empty() {
                        let t = e.map(ftok).cloned().unwrap_or_else(|| tok.clone());
                        self.asp_err(format!("@{}: only the first declared parameter may be passed positionally", d.name), &t, &format!("a named argument of {:?}", names_), "positional", &d.name);
                        continue;
                    }
                    bound.insert(names_[0].clone(), (e, env));
                    positional = true;
                }
                Some(l) if names_.contains(&l) => {
                    bound.insert(l, (e, env));
                }
                Some(l) if a.rest => extra.push((Some(l), e, false, env)),
                Some(l) => {
                    let t = e.map(ftok).cloned().unwrap_or_else(|| tok.clone());
                    self.asp_err(format!("@{} has no parameter `{l}`", d.name), &t, &format!("one of {:?}", names_), &l, &d.name);
                }
            }
        }
        for (pn, _, has_default) in &params {
            if !bound.contains_key(pn) && !has_default {
                self.asp_err(format!("@{}: argument `{pn}` is required", d.name), tok, pn, "absent", &d.name);
            }
        }
        let level = env_new(None);
        for (pn, pt, _) in &params {
            env_set(&level, pn, pt.clone(), false, "let");
        }
        let (bname, bal, btok) = match &a.base {
            None => {
                if let Some(x) = extra.first() {
                    let l = x.0.clone().unwrap_or_default();
                    self.asp_err(format!("@{} has no parameter `{l}`", d.name), tok, &format!("one of {:?}", names_), &l, &d.name);
                }
                return (Some(d.clone()), bound);
            }
            Some(b) => b.clone(),
        };
        let bd = a.base_decl.borrow().clone().or_else(|| self.dc.table.get(&bname).cloned());
        let bd = match bd {
            Some(bd) if bd.kind == "aspect" && !seen.contains(&bname) => bd,
            _ => {
                self.asp_err(format!("aspect {} specialises `{bname}`, which is not a declared aspect", d.name), &btok, "an aspect", &bname, &d.name);
                return (None, BTreeMap::new());
            }
        };
        // a specialisation's own parameters are parameters like the base's: each argument bound to one has its type
        // (11.8; X-1320, D-2082), whether the application wrote it or a specialisation above passed it on
        for (pn, pt, _) in &params {
            if let Some((e, env)) = bound.get(pn).cloned() {
                let mut peeled = strip(pt);
                while let Type::Optional(i) = peeled {
                    peeled = strip(i);
                }
                if matches!(peeled, Type::Fn { .. }) {
                    self.aspect_callback(&d.name, pn, pt, e, &env);
                } else {
                    self.type_aspect_arg(pn, pt, e, &env, &d.name, None);
                }
            }
        }
        let mut fargs = Vec::new();
        for (lbl, e, rest, _) in self.aspect_args(bal, &level) {
            if rest {
                fargs.extend(extra.iter().cloned());
            } else {
                fargs.push((lbl, e, false, level.clone()));
            }
        }
        self.level_values.push(bound);
        let mut seen2 = seen.clone();
        seen2.insert(d.name.clone());
        let r = self.resolve_aspect(&bd, fargs, tok, &seen2, ret);
        self.level_values.pop();
        r
    }

    /// A specialisation's own callback parameter (`aspect via(g: fn() Int) = call(f: g)`): its argument, the
    /// application's function or a name a specialisation above passes on, has the parameter's type, as the base's
    /// callback argument has (`callback ... has type`, E-TYP-150), so a `fn() String` is never passed on as a
    /// `fn() Int` (11.8; X-1334; checker/typer.py `aspect_callback`).
    fn aspect_callback(&mut self, aspect: &str, pn: &str, pt: &Type, e: Option<N<'a>>, env: &Env) {
        let e = match e {
            Some(e) => e,
            None => return,
        };
        let mut inner = strip(pt);
        while let Type::Optional(value) = inner {
            inner = strip(value);
        }
        let inner = inner.clone();
        let actual = self.infer(Some(e), env, Some(&inner));
        if known(&actual) && !has_free(pt) && crate::literals::assignable(&actual, pt).0 != Some(true) {
            self.asp_err(format!("@{aspect}: callback `{pn}` has type {}, expected {}", actual.show(), pt.show()), ftok(e), &pt.show(), &actual.show(), pn);
        }
    }

    /// An aspect's argument against its parameter's type (11.8). `kit_param` names the parameter when the aspect is
    /// the HTTP kit's own `http` (Platform 4.1), whose `failures:`, `lenient:`, `fallback:` and `auth:` forms and
    /// `responses:` statuses the kit's validator checks (typer/http.rs); every other aspect's argument has its
    /// parameter's type, whatever that type is (X-1182; D-1661). checker/typer.py's `type_aspect_arg`.
    pub fn type_aspect_arg(&mut self, pn: &str, pt: &Type, e: Option<N<'a>>, env: &Env, aspect: &str, kit_param: Option<&str>) {
        let e = match e {
            Some(e) => e,
            None => return,
        };
        let ts = e.tokens();
        let (schema_type, optional_schema) = match strip(pt) { Type::Optional(inner) => (strip(inner), true), t => (t, false) };
        if let Type::Named(n) = schema_type {
            if n.package.is_empty() && n.name == "ObservationSchema" {
                if optional_schema && ts.len() == 1 && ts[0].text == "null" { return; }
                let d = if ts.len() == 1 && ts[0].kind == Kind::Upper { self.dc.table.get(&ts[0].text).cloned() } else { None };
                if let Some(d) = &d {
                    if d.kind == "unknown" {
                        self.schema_unknown = true;
                        return;
                    }
                }
                match d {
                    Some(d) if d.kind == "observation" => self.schema = Some(d),
                    _ => {
                        let text = ts.iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
                        self.asp_err(format!("@{aspect}: `{pn}` names an observation schema; `{text}` is not one"), ts[0], "an observation declaration", &ts[0].text, pn);
                    }
                }
                return;
            }
        }
        if ts.len() == 1 && ts[0].kind == Kind::Lower {
            if let Some(b) = env_lookup(env, &ts[0].text) {
                if kit_param.is_none() {
                    self.forwarded_aspect_arg(pn, pt, &b.ty, ts[0]);
                }
                return;
            }
        }
        if kit_param.is_some() && ts.len() == 1 && ts[0].kind == Kind::Upper && self.dc.table.get(&ts[0].text).is_some() {
            return; // the HTTP kit's own forms name declarations; its validator judges them
        }
        if kit_param == Some("scopes") {
            return; // a list of scope literals, which the kit's validator judges (X-1417)
        }
        // Any other aspect's argument is a value of its parameter's type, so a declaration name is typed as every value
        // is: a variant or a constructor where the type expects one, and a type name is E-TYP-040 (D-1678, X-1313)
        if let Some(call) = self.nonconstant_call(e) {
            self.asp_err(
                format!("@{aspect}: the argument `{pn}` makes a call (`{}`); aspect arguments are compile-time constants, evaluated by no code (11.8)", call.text),
                &call,
                "a compile-time constant",
                "a call",
                pn,
            );
            return;
        }
        if self.http_limit_record(pt, e, env, aspect) { return; }
        self.last_closure = None;
        self.kit_argument = kit_param.map(str::to_string); // the kit's own `responses:` and `failures:` maps (X-1173, X-1182)
        let t = self.infer(Some(e), env, Some(pt));
        self.kit_argument = None;
        if self.last_closure.as_ref().map_or(false, |c| !c.captures.is_empty()) {
            self.asp_err(format!("@{aspect}: the `fn` argument `{pn}` captures; aspect arguments are compile-time constants"), ts[0], "a capture-free fn literal", "a closure with captures", pn);
        }
        if !known(&t) || has_free(pt) {
            return;
        }
        let mut peeled = strip(pt);
        while let Type::Optional(i) = peeled {
            peeled = strip(i);
        }
        if matches!(peeled, Type::Fn { .. }) {
            return; // a callback's type is the aspect rule's (`callback ... has type`, E-TYP-150)
        }
        let kit_form = |pt: &Type| match strip(pt) {
            Type::Named(s) => s.args.is_empty() && !(s.package.is_empty() && s.name == "VariantMap") && !matches!(pt, Type::Optional(_) | Type::Fn { .. } | Type::Dynamic(_)),
            _ => false,
        };
        if kit_param.is_none() || kit_form(pt) {
            let start = self.dc.records.len();
            self.expect(&t, pt, ts[0], &format!("aspect argument `{pn}`"));
            let produced = self.dc.records.split_off(start);
            for mut record in produced {
                if record.code == "E-TYP-040" {
                    record.code = "E-TYP-150".into();
                    record.rule = "LANG-11-09".into();
                }
                // Reused specialisations share the argument site: retain the ordinary record identity.
                if !self.dc.records.iter().any(|r| r.code == record.code && r.line == record.line && r.message == record.message) {
                    self.dc.records.push(record);
                }
            }
        }
    }

    /// A parameter a specialisation passes on to its base (`aspect wide(m: Int<0..100>) = lim(n: m)`): an argument of
    /// the base's parameter like any other, judged by its written type, interval and count included, since that type is
    /// all the forwarded value is known to hold: a type mismatch is the aspect rule's E-TYP-150 and an interval or count
    /// not within the parameter's E-REF-001, as for a literal argument, at the forwarded name (11.8; X-1320, D-2082).
    /// checker/typer.py's `forwarded_aspect_arg`.
    fn forwarded_aspect_arg(&mut self, pn: &str, pt: &Type, t: &Type, tok: &Token) {
        if !known(t) || !known(pt) || has_free(pt) || has_free(t) {
            return;
        }
        let mut peeled = strip(pt);
        while let Type::Optional(i) = peeled {
            peeled = strip(i);
        }
        if matches!(peeled, Type::Fn { .. }) {
            return; // a callback's type is the aspect rule's (`callback ... has type`, E-TYP-150), forwarded or not
        }
        let start = self.dc.records.len();
        self.expect(t, pt, tok, &format!("aspect argument `{pn}`"));
        let produced = self.dc.records.split_off(start);
        let refused = !produced.is_empty();
        for mut record in produced {
            if record.code == "E-TYP-040" {
                record.code = "E-TYP-150".into();
                record.rule = "LANG-11-09".into();
            }
            if !self.dc.records.iter().any(|r| r.code == record.code && r.line == record.line && r.message == record.message) {
                self.dc.records.push(record);
            }
        }
        if refused {
            return;
        }
        if let Some(outside) = crate::literals::declared_outside(t, pt) {
            self.asp_err(
                format!("aspect argument `{pn}` is the forwarded parameter `{}` of type {}: {outside}, and its written type is all it is known to hold (11.8)", tok.text, strip(t).show()),
                tok,
                &strip(pt).show(),
                &strip(t).show(),
                pn,
            );
        }
    }

    /// A hook of the aspect `base`: the hook is written in the aspect's declaration, so only the aspect's own type
    /// parameter (`R`, the target's result) is in scope, never the target's (a class the aspect names `T` is that
    /// class); an associated call on `R` is E-TYP-170 like one on any type parameter (X-180).
    #[allow(clippy::too_many_arguments)]
    fn aspect_hook(&mut self, base: &Decl<'a>, blk: N<'a>, env: &Env, ret: Type, in_try: bool, what: &str, owned: Option<&str>, tok: Option<&Token>, frame: Option<crate::owners::Ordered<String>>) -> Summary {
        let saved_names = (self.dc.table.clone(), self.aliases.clone());
        if base.module != self.module {
            let home = self.dc.body_context(base);
            for (name, declaration) in home.table.decls.iter() {
                self.dc.table.decls.insert(name, declaration.clone());
            }
            self.aliases.extend(Self::body_aliases(&home));
        }
        let tp = base.aspect.as_ref().and_then(|a| a.type_param.clone());
        let scope: std::collections::BTreeSet<String> = tp.into_iter().collect();
        // an annotation in the hook names only the aspect's own parameter, never the target's (D-52.7)
        let saved_tp = std::mem::replace(&mut self.dc.type_params, scope.clone());
        let saved_scope = (std::mem::replace(&mut self.tparams_in_scope, scope), std::mem::take(&mut self.where_in_scope));
        let out = self.hook(blk, env, ret, in_try, what, owned, tok, frame);
        self.dc.type_params = saved_tp;
        self.tparams_in_scope = saved_scope.0;
        self.where_in_scope = saved_scope.1;
        self.dc.table = saved_names.0;
        self.aliases = saved_names.1;
        out
    }

    /// Type one hook block in the elaborated outer function: its own ownership state, the function's summary. Its
    /// `return` and `fail` are exits of the activation, judged against `frame`, the fields the body has captured on
    /// every path that reaches the hook (13; D-1448).
    #[allow(clippy::too_many_arguments)]
    pub fn hook(&mut self, blk: N<'a>, env: &Env, ret: Type, in_try: bool, what: &str, owned: Option<&str>, tok: Option<&Token>, frame: Option<crate::owners::Ordered<String>>) -> Summary {
        let saved = (std::mem::take(&mut self.own), std::mem::take(&mut self.facts), self.ret_type.clone(), self.in_try, std::mem::take(&mut self.ctx), self.depth, std::mem::take(&mut self.eff));
        self.own.captured = frame.unwrap_or_default();
        self.ret_type = Some(ret.clone());
        self.in_try = in_try;
        self.ctx = vec!["function".into(), "hook".into()];
        self.depth = 0;
        let saved_guards = std::mem::take(&mut self.guards);
        crate::journal::enter(what);
        // Needs names denote the target's existing loan, without taking another loan.
        for b in env.vars.borrow().values() {
            if let Some(place) = b.hook_place.as_ref().filter(|p| self.own.holders.get(p).is_none()) {
                if matches!(b.kind.as_str(), "param" | "editable") {
                    self.own.add_loan(place, if b.kind == "editable" { "editable" } else { "alias" }, Some(place), 0, ftok(blk).line);
                }
            }
        }
        for (pn, b) in env.vars.borrow().iter() {
            if let Some(place) = b.hook_place.as_ref().filter(|p| *p != pn) {
                if let Some(loan) = self.own.holders.get(place).cloned() {
                    self.own.holders.insert(pn, loan);
                }
            }
        }
        if let Some(o) = owned {
            let t = tok.cloned().unwrap_or_else(|| ftok(blk).clone());
            self.own.open_obligation(o, t, 0);
        }
        self.walk_block(blk, env);
        if ret != void() && !self.terminates(blk) {
            self.typ("E-TYP-110", format!("the {what} must end every path in `return` or `fail`"), ftok(blk), &ret.show(), "fall-through", what, "LANG-11-09");
        } else if owned.is_some() && !self.terminates(blk) {
            self.report_open(0, &format!("at the end of the {what}"));
        }
        crate::journal::leave();
        let out = std::mem::take(&mut self.eff);
        self.own = saved.0;
        self.facts = saved.1;
        self.ret_type = saved.2;
        self.in_try = saved.3;
        self.ctx = saved.4;
        self.depth = saved.5;
        self.guards = saved_guards;
        self.eff = saved.6;
        self.eff.imports(&out, None, &[]);
        // a hook's failure enters the function at its `@name` (`apply_aspects`; D-2325)
        for (k, v) in out.sites.iter().filter(|(k, _)| !k.starts_with("fail ")) {
            self.eff.sites.entry(k.clone()).or_insert_with(|| v.clone());
        }
        self.eff.footprint.extend(out.footprint.iter().cloned());
        out
    }

    fn aspect_params(&self, sig: &Sig<'a>) -> Vec<(String, Type, String)> {
        let mut params = sig.params.clone();
        if let (Some(st), Some(mode)) = (&self.self_type, &sig.receiver) {
            params.insert(0, ("self".into(), st.clone(), mode.strip_suffix(" self").unwrap_or("").into()));
        }
        params
    }

    pub fn prepare_aspects(&mut self, sig: &Sig<'a>, label: &str) -> AspectChain<'a> {
        let uses = self.current_aspects.clone();
        if uses.is_empty() {
            return Vec::new();
        }
        let mut chain: Vec<(DeclRef<'a>, BTreeMap<String, (Option<N<'a>>, Env)>, Token)> = Vec::new();
        for u in uses {
            let uts = u.direct_tokens();
            let nm = uts[1].clone();
            let d = match self.dc.table.get(&nm.text) {
                Some(d) if d.kind == "aspect" => d.clone(),
                _ => {
                    self.asp_err(format!("`@{}` is not a declared aspect", nm.text), &nm, "an aspect", &nm.text, &nm.text);
                    continue;
                }
            };
            let args = self.aspect_args(u.find("argList"), &env_new(None));
            let (base, bound) = self.resolve_aspect(&d, args, &nm, &BTreeSet::new(), Some(&sig.ret));
            let base = match base {
                Some(b) => b,
                None => continue,
            };
            let a = base.aspect.as_ref().unwrap();
            let mut hook_blocks = a.before.clone();
            if let Some((_, _, Some(b))) = a.after { hook_blocks.push(b); }
            if let Some((_, _, Some(b), _)) = a.on_failure { hook_blocks.push(b); }
            let uses_self = hook_blocks.iter().any(|b| hook_tokens(*b).iter().any(|t| t.text == "self"));
            if uses_self && sig.receiver.is_none() {
                self.asp_err(format!("@{}: a hook using self needs a method receiver", nm.text), &nm, "a method with self", "no receiver", &nm.text);
            }
            let tp = a.type_param.clone();
            let kit = base.name == "http" && base.module == super::http::KIT;
            for (pn, pt, _) in a.params.clone() {
                if let Some((e, env)) = bound.get(&pn).cloned() {
                    let pt = match &tp {
                        // the aspect's type parameter is the target's result (11.8): a `responses:` map is checked
                        // against that enum's variants (6.9; X-1173, D-1643), and a user aspect's argument against its
                        // parameter's type with that result (X-1182; D-1661)
                        Some(tp) if !kit || self.variant_map_expected(Some(&pt)).is_some() => self.subst(&pt, &BTreeMap::from([(tp.clone(), sig.ret.clone())])),
                        _ => pt,
                    };
                    self.type_aspect_arg(&pn, &pt, e, &env, &nm.text, if kit { Some(pn.as_str()) } else { None });
                }
            }
            let mut bindings = BTreeMap::new();
            for (n2, ty, mode) in a.needs.clone() {
                let matches: Vec<(String, String)> = self.aspect_params(sig).iter().filter(|(_, pt, _)| unrefined(pt) == unrefined(&ty) && crate::literals::origin_clash(pt, &ty).is_empty()).map(|(pn, _, pm)| (pn.clone(), pm.clone())).collect();
                if matches.is_empty() {
                    self.asp_err(format!("@{} needs a parameter of type {} ({n2}); {label} has none", nm.text, ty.show()), &nm, &ty.show(), "no such parameter", &n2);
                } else if matches.len() > 1 {
                    let names = matches.iter().map(|m| m.0.clone()).collect::<Vec<_>>();
                    self.asp_err(format!("@{} needs exactly one parameter of type {}; {label} has {}", nm.text, ty.show(), names.join(" and ")), &nm, &format!("one {} parameter", ty.show()), &names.join(", "), &n2);
                } else if mode == "editable" && matches[0].1.trim_start_matches('.') != "editable" {
                    let actual = if matches[0].1.is_empty() { "read loan".to_string() } else { matches[0].1.clone() };
                    self.asp_err(format!("@{} needs `{n2}: editable {}`; parameter `{}` is not editable", nm.text, ty.show(), matches[0].0), &nm, &format!("editable {}", ty.show()), &actual, &n2);
                }
                if matches.len() == 1 {
                    if matches[0].1.trim_start_matches('.') == "owned" && (a.after.is_some() || a.on_failure.is_some()) {
                        self.asp_err(format!("@{}: after/on failure needs `{n2}` binds owned parameter `{}`, which ends with the body", nm.text, matches[0].0), &nm, "a loaned parameter or before-only hooks", "owned parameter after body", &n2);
                    }
                    bindings.insert(n2, matches[0].clone());
                }
            }
            self.aspect_bindings.insert((nm.line, nm.col), bindings);
            for c in a.needs_contracts.clone() {
                if !sig.contracts.contains(&c) {
                    self.asp_err(format!("@{} needs contract {c} on its target; {label} does not carry it", nm.text), &nm, &c, "absent", &c);
                }
            }
            if label.starts_with("method ") && (!a.before.is_empty() || a.after.is_some() || a.on_failure.is_some()) {
                let params = self.aspect_params(sig);
                let owned = params.iter().any(|(_, _, pm)| pm == "owned");
                if (owned && (a.after.is_some() || a.on_failure.is_some())) || params.iter().any(|(_, pt, pm)| pm == "owned" && self.is_linear(pt)) {
                    self.asp_err(format!("@{}: method hooks cannot consume target parameters, wrap an owned linear parameter, or run after/on failure with owned parameters yet", nm.text), &nm, "loan-only hooks; owned non-linear parameters with before hooks only", "unsupported ownership across method hooks", &nm.text);
                }
            }
            if base.name == "http" && base.module == super::http::KIT {
                self.http_check_endpoint(sig, label, u, &nm);
            } else if base.module == super::jobs::KIT && (base.name == "job" || base.name == "schedule") {
                // the job kit's rules (Platform 5.5; X-1410)
                let aspect = base.name.clone();
                self.job_check(sig, label, u, &nm, &aspect, &bound);
            }
            chain.push((base.clone(), bound, nm));
        }
        chain
    }

    pub fn apply_aspects(&mut self, sig: &Sig<'a>, head_tok: &Token, label: &str, chain: AspectChain<'a>) {
        let target_try = self.expanded_mods(sig).contains("try");
        if chain.is_empty() {
            return;
        }
        let hook_env = |me: &mut Self, base: &Decl<'a>, bound: &BTreeMap<String, (Option<N<'a>>, Env)>, nm: &Token| -> Env {
            let e = me.params_env(sig, &env_new(None));
            for (pn, pt, mode) in me.aspect_params(sig) {
                if pn == "self" {
                    let kind = match mode.as_str() { "editable" => "editable", "owned" => "owned", _ => "param" };
                    env_set(&e, &pn, pt, false, kind);
                }
                env_update(&e, &pn, |b| { b.hook_place = Some(pn.clone()); b.hook_borrow_only = true; });
            }
            let targets = e.vars.borrow().clone();
            hook_scope(&e);
            let a = base.aspect.as_ref().unwrap();
            let mut m = BTreeMap::new();
            m.insert("R".to_string(), sig.ret.clone());
            for (pn, pt, has_default) in &a.params {
                let mut pt = me.subst(pt, &m);
                let mut absent = false;
                let mut inner = strip(&pt);
                while let Type::Optional(value) = inner { inner = strip(value); }
                if matches!(inner, Type::Fn { .. }) {
                    if !bound.contains_key(pn) && *has_default {
                        absent = base.node.and_then(|n| n.find("aspectParams")).and_then(|n| n.child_nodes("param").into_iter().find(|p| p.direct_tokens().first().is_some_and(|t| t.text == *pn))).and_then(|p| p.find("constExpr")).is_some_and(|n| n.tokens().iter().filter(|t| t.text != "(" && t.text != ")").map(|t| t.text.as_str()).collect::<Vec<_>>() == ["null"]);
                    }
                    if let Some((Some(expression), context)) = bound.get(pn) {
                        absent = expression.tokens().iter().filter(|t| t.text != "(" && t.text != ")").map(|t| t.text.as_str()).collect::<Vec<_>>() == ["null"];
                        let actual = me.infer(Some(*expression), context, Some(inner));
                        if crate::literals::assignable(&actual, &pt).0 != Some(true) {
                            me.asp_err(format!("@{}: callback `{pn}` has type {}, expected {}", base.name, actual.show(), pt.show()), ftok(*expression), &pt.show(), &actual.show(), pn);
                        } else {
                            let mut inner = strip(&actual);
                            while let Type::Optional(value) = inner { inner = strip(value); }
                            if matches!(inner, Type::Fn { .. }) {
                                // LR 11.8 elaborates constant arguments before effect checking.
                                pt = if matches!(pt, Type::Optional(_)) && !matches!(actual, Type::Optional(_)) { optional(actual) } else { actual };
                            }
                        }
                    }
                }
                env_set(&e, pn, pt, false, "let");
                e.vars.borrow_mut().get_mut(pn).unwrap().absent_callable = absent;
            }
            for (n2, (pn, _)) in me.aspect_bindings.get(&(nm.line, nm.col)).into_iter().flatten() {
                if let Some(target) = targets.get(pn) {
                    e.vars.borrow_mut().insert(n2.clone(), target.clone());
                }
            }
            e
        };
        let mut escaping = self.eff.failures.clone();
        let mut handler_above = false;
        let (mut before_names, mut after_names, mut handler_names) = (vec![], vec![], vec![]);
        // 13 (D-1448): the frame a hook's exits are judged against. A before hook runs before the body, so it has no
        // captured field; an after hook has the body's success exits'; a failure handler those of every failure it may
        // handle: the body's, a failing before hook's (none) and a failing after hook's
        let success_frame = Self::frame_meet(&self.body_exits.0);
        let body_succeeds = !self.body_exits.0.is_empty();
        let mut failure_frames = self.body_exits.1.clone();
        for (base, bound, nm) in &chain {
            let a = base.aspect.as_ref().unwrap();
            if a.on_failure.is_some() {
                handler_above = true;
            }
            for blk in a.before.clone() {
                let e = hook_env(self, base, bound, nm);
                let out = self.aspect_hook(base, blk, &e, void(), target_try || handler_above, &format!("before hook of @{}", nm.text), None, None, None);
                if out.has("fail") {
                    failure_frames.push(crate::owners::Ordered::default());
                }
                for (pn, pt, mode) in self.aspect_params(sig) {
                    if mode.trim_start_matches('.') == "owned" {
                        self.live_at_cancellation(&pt, head_tok, &pn, nm, "before hook", out.cancels, &out.cancel_params);
                    }
                }
                escaping = escaping.join(&out.failures);
                self.eff.fail_sites(&out.failures, nm);
                before_names.push(nm.text.clone());
            }
        }
        let handler_at_or_above: Vec<bool> = (0..chain.len()).map(|i| chain[..=i].iter().any(|c| c.0.aspect.as_ref().unwrap().on_failure.is_some())).collect();
        for i in (0..chain.len()).rev() {
            let (base, bound, nm) = chain[i].clone();
            let a = base.aspect.as_ref().unwrap();
            if let Some((rn, _, blk)) = a.after.clone() {
                let e = hook_env(self, &base, &bound, &nm);
                env_set(&e, &rn, sig.ret.clone(), false, "param");
                if let Some(blk) = blk {
                    let out = self.aspect_hook(&base, blk, &e, void(), target_try || handler_at_or_above[i], &format!("after hook of @{}", nm.text), None, None, Some(success_frame.clone()));
                    if out.has("fail") && body_succeeds {
                        failure_frames.push(success_frame.clone());
                    }
                    self.live_at_cancellation(&sig.ret, head_tok, &rn, &nm, "after hook", out.cancels, &out.cancel_params);
                    escaping = escaping.join(&out.failures);
                    self.eff.fail_sites(&out.failures, &nm);
                    if out.has("fail") && self.is_linear(&sig.ret) {
                        let site = out.sites.get("fail").cloned().unwrap_or_else(|| nm.clone());
                        self.obl_err(
                            "E-OBL-008",
                            format!("the after hook of @{} may fail, but the result type {} is linear: a failing `after` would leave the result with no consumer (11.8)", nm.text, sig.ret.show()),
                            &site,
                            &format!("{}:{}", nm.line, nm.col),
                            &rn,
                            "LANG-11-09",
                        );
                    }
                }
                after_names.push(nm.text.clone());
            }
        }
        for i in (0..chain.len()).rev() {
            let (base, bound, nm) = chain[i].clone();
            let a = base.aspect.as_ref().unwrap();
            if let Some((fname, _, blk, ftok_)) = a.on_failure.clone() {
                let e = hook_env(self, &base, &bound, &nm);
                env_set(&e, &fname, with_failures(named("Failure"), escaping.clone()), false, "owned");
                if let Some(blk) = blk {
                    let frame = Self::frame_meet(&failure_frames);
                    let out = self.aspect_hook(&base, blk, &e, sig.ret.clone(), true, &format!("failure handler of @{}", nm.text), Some(&fname), Some(&ftok_), Some(frame));
                    self.eff.fail_sites(&out.failures, &nm);
                    escaping = if escaping.open || !escaping.identities.is_empty() { out.failures } else { FailureSet::default() };
                }
                handler_names.push(nm.text.clone());
            }
        }
        self.eff.failures = escaping;
        if !target_try && !self.eff.failures.open && self.eff.failures.identities.is_empty() {
            self.eff.remove("fail");
        }
        self.elaborations.push(format!("{label}: before {:?} -> body -> after {:?}; on failure {:?} (innermost first)", before_names, after_names, handler_names));
        let _ = head_tok;
    }

    pub fn check_aspect_decl(&mut self, d: &DeclRef<'a>) {
        let a = d.aspect.as_ref().unwrap();
        if a.rest && a.base.is_none() {
            self.asp_err(format!("aspect {} declares `...rest` but is not a specialisation", d.name), &tok_of(d), "aspect x(...) = base(...)", "a full declaration with ...rest", &d.name);
        }
        if let Some((bname, _, btok)) = &a.base {
            let bd = a.base_decl.borrow().clone().or_else(|| self.dc.table.get(bname).cloned());
            if !bd.map_or(false, |b| b.kind == "aspect") {
                self.asp_err(format!("aspect {} specialises `{bname}`, which is not a declared aspect", d.name), btok, "an aspect", bname, &d.name);
            }
        }
    }

    // ---- observation (13) -------------------------------------------------------------
    pub fn obs_err(&mut self, code: &str, msg: String, tok: &Token, fld: &str, exit_path: &str, rule: &str) {
        self.rec(code, msg, rule, tok, Json::obj([("frame_field", Json::str(fld)), ("exit_path", Json::str(exit_path))]));
    }

    /// A `capture` or `record` expression is pure (13): every effect it causes counts, its temporaries' destruction
    /// included, so it is typed as a statement of its own whose temporaries are destroyed, and charged, before the
    /// effects it added are measured (7.9, 11.3; R28, X-862; v0.2.0-rc.3 A1).
    pub fn pure_snapshot(&mut self, e: Option<N<'a>>, env: &Env, expected: Option<&Type>, what: &str, tok: &Token, fld: &str) -> Type {
        let before = self.eff.effect_set();
        let outer_tag = self.begin_statement();
        let t = self.infer(e, env, expected);
        self.end_statement(outer_tag);
        let new: BTreeSet<String> = self.eff.effect_set().difference(&before).cloned().collect();
        let bad: Vec<String> = new.into_iter().filter(|x| ["io", "mutate", "nondet", "suspend", "fail", "block"].contains(&x.as_str())).collect();
        if !bad.is_empty() {
            self.obs_err("E-OBS-012", format!("the {what} expression has the {} effect; it must be pure, infallible and non-suspending (13)", bad.join(", ")), tok, fld, "statement", "LANG-13-01");
        }
        t
    }

    pub fn capture_stmt(&mut self, inner: N<'a>, env: &Env) {
        let ts = inner.direct_tokens();
        let fld = ts[1].clone();
        let e = inner.find("expr");
        if self.ctx.iter().any(|c| c == "lambda") {
            self.obs_err("E-OBS-012", "`capture` is not allowed inside a closure; bind the closure's result in the observed function or method body, then `capture` that value (13)".into(), &fld, &fld.text, "statement", "LANG-13-01");
            self.pure_snapshot(e, env, None, "capture", &fld, &fld.text);
            return;
        }
        if self.ctx.iter().any(|c| c == "hook") {
            self.obs_err("E-OBS-012", "`capture` belongs to the observed function or method body, not an aspect hook; use `record` with a schema (13)".into(), &fld, &fld.text, "statement", "LANG-13-01");
            self.pure_snapshot(e, env, None, "capture", &fld, &fld.text);
            return;
        }
        let schema = match self.schema.clone() {
            None => {
                if !self.schema_unknown {
                    self.obs_err("E-OBS-012", format!("`capture {}` needs an observation schema attached with @observe(Schema) (13)", fld.text), &fld, &fld.text, "statement", "LANG-13-01");
                }
                self.pure_snapshot(e, env, None, "capture", &fld, &fld.text);
                return;
            }
            Some(s) => s,
        };
        let (mut ft, _) = match schema.obs_fields.get(&fld.text) {
            Some(v) => v.clone(),
            None => {
                self.obs_err("E-OBS-012", format!("`{}` is not a field of observation schema {}", fld.text, schema.name), &fld, &fld.text, "statement", "LANG-13-01");
                self.infer(e, env, None);
                return;
            }
        };
        if let Type::Refined { base, .. } = &ft {
            if base.package.is_empty() && base.name == "String" {
                ft = Type::Named(base.clone());
            }
        }
        if self.ctx.iter().any(|c| c == "loop") {
            self.obs_err("E-OBS-011", format!("`capture {}` inside a loop body; a repeated measurement is `record` (13)", fld.text), &fld, &fld.text, "loop body", "LANG-13-02");
        } else if self.own.captured.contains(&fld.text) {
            let first = inner.direct_tokens()[0].clone();
            let last = inner.tokens().into_iter().filter(|x| x.kind != Kind::Nl).last().unwrap().clone();
            let corr = if first.line == last.line {
                let f = self.dc.file.clone();
                Some(crate::decls::correction("remove the second capture", vec![crate::decls::edit(&f, first.line, first.col, crate::decls::tok_end(&last), "")]))
            } else {
                None
            };
            self.rec_c(
                "E-OBS-010",
                format!("`{}` is captured a second time on this path", fld.text),
                "LANG-13-02",
                &fld,
                Json::obj([("frame_field", Json::str(&fld.text)), ("exit_path", Json::str("statement"))]),
                corr,
            );
        }
        let t = self.pure_snapshot(e, env, Some(&ft), "capture", &fld, &fld.text);
        if known(&t) && known(&ft) {
            self.expect(&t, &ft, ftok(e.unwrap()), &format!("capture {}", fld.text));
        }
        self.own.captured.insert(&fld.text, "all".into());
        self.capture_tokens.insert(fld.text.clone(), fld.clone());
        crate::journal::observe("capture", &fld.text, fld.line, vec![]);
    }

    /// The frame on joining paths: a field is captured on every path when every state has it so (13).
    pub fn frame_meet(states: &[crate::owners::Ordered<String>]) -> crate::owners::Ordered<String> {
        let mut out = crate::owners::Ordered::default();
        for s in states {
            for f in s.keys() {
                let all = states.iter().all(|x| x.get(&f).map(|v| v.as_str()) == Some("all"));
                out.insert(&f, if all { "all".into() } else { "some".into() });
            }
        }
        out
    }

    /// The frame's fields at an exit that leaves every block deeper than `min_depth`: those captured on the path, then
    /// those the deferred blocks that run there capture (12.1, 13; D-1449). A field both capture is captured a second
    /// time on the path (`E-OBS-010`, at the deferred `capture`).
    pub fn frame_at_exit(&mut self, min_depth: i64) -> crate::owners::Ordered<String> {
        let mut captured = self.own.captured.clone();
        for (depth, blk) in self.defer_bodies.clone().into_iter().rev() {
            if depth >= min_depth {
                self.merge_deferred_captures(&mut captured, blk);
            }
        }
        captured
    }

    pub fn merge_deferred_captures(&mut self, captured: &mut crate::owners::Ordered<String>, blk: N<'a>) {
        let site = ftok(blk);
        for (f, state, ctok) in self.defer_captures.get(&(site.line, site.col)).cloned().unwrap_or_default() {
            if let Some(ctok) = ctok.filter(|t| captured.contains(&f) && !self.second_captures.contains(&(t.line, t.col))) {
                self.second_captures.insert((ctok.line, ctok.col));
                self.obs_err("E-OBS-010", format!("`{f}` is captured a second time on this path: the deferred block captures it again where it runs (12.1)"), &ctok, &f, "statement", "LANG-13-02");
            }
            let all = state == "all" || captured.get(&f).map(|v| v.as_str()) == Some("all");
            captured.insert(&f, if all { "all".into() } else { "some".into() });
        }
    }

    pub fn record_stmt(&mut self, inner: N<'a>, env: &Env) {
        if crate::effects::lowering_allocates("diagnostic_event") { self.eff.add("alloc", "proved", inner.tokens().first().copied()); }
        let ts = inner.direct_tokens();
        let nm = ts[1].clone();
        let al = inner.find("argList");
        let d = match self.dc.table.get(&nm.text) {
            Some(d) if d.kind == "observation" => d.clone(),
            _ => {
                self.obs_err("E-OBS-012", format!("`record {}` names no observation schema", nm.text), &nm, &nm.text, "statement", "LANG-13-01");
                if let Some(al) = al {
                    self.infer(Some(al), env, None);
                }
                return;
            }
        };
        let given: Vec<String> = self.aspect_args(al, env).into_iter().filter_map(|a| a.0).collect();
        crate::journal::observe("record", &d.name, nm.line, given);
        let mut seen: Vec<String> = Vec::new();
        for (lbl, e, _, _) in self.aspect_args(al, env) {
            let fd = lbl.as_ref().and_then(|l| d.obs_fields.get(l)).cloned();
            match (lbl, fd) {
                (Some(l), Some((ft, _))) => {
                    let et = e.map(ftok).cloned().unwrap_or_else(|| nm.clone());
                    if seen.contains(&l) {
                        // each field once, as a call binds each parameter once (5.8, 13; D-1137)
                        self.typ("E-TYP-130", format!("field `{l}` of {} is given twice", d.name), &et, "each field once", &l, &l, "LANG-05-09");
                    }
                    seen.push(l.clone());
                    let t = self.pure_snapshot(e, env, Some(&ft), "record", &et, &l);
                    if known(&t) && known(&ft) {
                        let tf = self.fine_type(e, &t);
                        self.expect(&tf, &ft, &et, &format!("record field {l}"));
                    }
                }
                (lbl, _) => {
                    let t = e.map(ftok).cloned().unwrap_or_else(|| nm.clone());
                    let l = lbl.clone().unwrap_or_else(|| "positional".into());
                    self.obs_err("E-OBS-012", format!("`record {}`: `{l}` is not a field of the schema", nm.text), &t, &lbl.unwrap_or_default(), "statement", "LANG-13-01");
                    if e.is_some() {
                        self.infer(e, env, None);
                    }
                }
            }
        }
    }

    pub fn obs_exit(&mut self, kind: &str, tok: &Token, where_: &str) {
        let schema = match &self.schema {
            Some(s) => s.clone(),
            None => return,
        };
        if self.ctx.iter().any(|c| c == "lambda") {
            return;
        }
        let required: Vec<String> = schema.obs_fields.iter().filter(|(_, (_, req))| req == "all" || req == kind).map(|(f, _)| f.clone()).collect();
        crate::journal::observe(&format!("exit {kind}"), where_, tok.line, required);
        // a hook's frame is the body's at the exits that reach the hook (apply_aspects); the body's own exits record theirs
        let in_hook = self.ctx.iter().any(|c| c == "hook");
        let captured = if in_hook { self.own.captured.clone() } else { self.frame_at_exit(0) };
        if !in_hook {
            match kind {
                "success" => self.body_exits.0.push(captured.clone()),
                "failure" => self.body_exits.1.push(captured.clone()),
                _ => {}
            }
        }
        for (fld, (_, req)) in schema.obs_fields.iter() {
            if req == "all" || req == kind {
                if captured.get(fld).map(|s| s.as_str()) != Some("all") {
                    self.obs_err("E-OBS-001", format!("required field `{fld}` ({req}) is not captured on every path before {where_}"), tok, fld, where_, "LANG-13-02");
                }
            }
        }
    }

    pub fn asy_err(&mut self, msg: String, tok: &Token, statement: &str) {
        self.rec("E-ASY-003", msg, "LANG-12-05", tok, Json::obj([("offending_statement", Json::str(statement)), ("rule_reference", Json::str("12.7"))]));
    }

    /// The `scope` block of this function that `sname` names, as (name, depth), or None: a scope handle taken as a
    /// parameter, or a name a later binding shadows, is not one (12.5; X-956). A port of checker/typer.py `scope_here`.
    pub fn scope_here(&self, sname: Option<&str>, env: &Env) -> Option<(String, i64)> {
        let sname = sname.filter(|s| !s.contains('.'))?;
        let b = env_lookup(env, sname)?;
        if !(strip(&b.ty).is_named("Scope") && b.kind == "mut") {
            return None;
        }
        let depth = self.scope_depths.iter().rev().find(|(s, _)| s == sname).map(|(_, d)| *d)?;
        Some((sname.to_string(), depth))
    }

    /// `S.launch(…)` or `S.launchBlocking(…)` written whole as `e` on a scope block `S` of this function: (the scope as
    /// `scope_here` gives it, the method's token, its argument), or None (12.5; X-956). A port of checker/typer.py
    /// `launch_form`.
    pub fn launch_form(&self, e: Option<N<'a>>, env: &Env) -> Option<((String, i64), &'a Token, Option<N<'a>>)> {
        let n = self.core_expr(e?);
        if n.name() != "postfixExpr" {
            return None;
        }
        let kids = n.kids();
        let post = match kids.as_slice() {
            [_, C::N(p)] if p.name() == "postfix" => *p,
            _ => return None,
        };
        let pts = kids[0].node()?.kids();
        let mc = post.kids().first().and_then(|c| c.node()).filter(|m| m.name() == "methodCall")?;
        let recv = match pts.as_slice() {
            [C::T(t)] if t.kind == Kind::Lower => t.text.as_str(),
            _ => return None,
        };
        let mtok = mc.find("memberName")?.tokens()[0];
        let args = mc.find("argList").map(|a| a.child_nodes("arg")).unwrap_or_default();
        let scope = self.scope_here(Some(recv), env)?;
        if !["launch", "launchBlocking"].contains(&mtok.text.as_str()) || args.len() != 1 {
            return None;
        }
        Some((scope, mtok, args[0].find("expr")))
    }

    /// Can a value of type `t` hold a loan its type does not show (12.5; X-956)? What a future or a task borrows is not
    /// part of its type, nor what a closure, a `dynamic` value or a type parameter's value holds; a value holding one of
    /// them anywhere, or a loan, may hold one too. A port of checker/typer.py `hides_loan`.
    pub fn hides_loan(&self, t: &Type, seen: &mut BTreeSet<String>) -> bool {
        let s = strip(t);
        let n = match s {
            Type::Loan { .. } | Type::Fn { .. } | Type::Dynamic(_) | Type::TypeParam(_) | Type::Unknown(_) => return true,
            Type::Optional(i) => return self.hides_loan(i, seen),
            Type::Tuple(xs) => return xs.iter().any(|x| self.hides_loan(x, seen)),
            Type::Record(fs) => return fs.iter().any(|(_, x)| self.hides_loan(x, seen)),
            Type::Named(n) | Type::Refined { base: n, .. } => n,
        };
        if (n.package.is_empty() && (n.name == "Future" || n.name == "Task")) || self.loan_carrying_or_cursor(&Type::Named(n.clone())) || n.args.iter().any(|a| self.hides_loan(a, seen)) {
            return true;
        }
        let Some(d) = self.decl_of(&Type::Named(n.clone())) else { return false };
        if d.kind != "class" && d.kind != "enum" {
            return false;
        }
        if !seen.insert(format!("{}.{}", d.module, d.name)) {
            return false;
        }
        let m: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
        let parts: Vec<Type> = d.fields.iter().map(|(_, (ft, _, _))| ft.clone()).chain(d.variants.iter().flat_map(|(_, payload)| payload.iter().map(|(_, pt)| pt.clone()))).collect();
        parts.iter().any(|p| self.hides_loan(&self.subst(p, &m), seen))
    }

    /// Why what a launched task's future borrows is not seen at its launch, or None (12.5; X-956). `launch` takes a call
    /// written there, of a declared function or method, that moves or copies in no value whose type can hide a loan;
    /// `launchBlocking` takes a lambda written there, whose captures the pool rule already judges (12.7). A port of
    /// checker/typer.py `launch_problem`.
    pub fn launch_problem(&self, method: &str, arg: Option<N<'a>>, env: &Env) -> Option<String> {
        let Some(arg) = arg else { return Some("its argument is not written there".into()) };
        let core = self.core_expr(arg);
        if method == "launchBlocking" {
            return (core.name() != "lambda").then(|| format!("`{}` is not a lambda written there", source_text(arg)));
        }
        if fortis_names::reading::call_name_token(arg).is_none() {
            return Some(format!("`{}` is not a call written there", source_text(arg)));
        }
        for pf in core.find_all("postfixExpr") {
            let ks = pf.kids();
            let (Some(prim), Some(post)) = (ks.first().and_then(|c| c.node()), ks.get(1).and_then(|c| c.node())) else { continue };
            if prim.name() != "primaryExpr" {
                continue;
            }
            let pts = prim.kids();
            if let ([C::T(t)], Some(C::T(first))) = (pts.as_slice(), post.kids().first()) {
                if t.kind == Kind::Lower && first.text == "(" && env_lookup(env, &t.text).is_some() {
                    return Some(format!("it calls `{}`, a function value", t.text));
                }
            }
            if let ([C::T(t)], Some(C::N(mc))) = (pts.as_slice(), post.kids().first()) {
                let scope = env_lookup(env, &t.text).is_some_and(|b| strip(&b.ty).is_named("Scope"));
                let launch = mc.name() == "methodCall" && mc.find("memberName").is_some_and(|m| ["launch", "launchParallel", "launchBlocking"].contains(&m.tokens()[0].text.as_str()));
                if scope && launch {
                    return Some(format!("it takes a task launched on `{}`, which the scope bounds", t.text));
                }
            }
        }
        let mut moved: Vec<(String, String)> = Vec::new();
        for mk in core.find_all("markerExpr") {
            let word = mk.tokens()[0].text.clone();
            if let Some(pl) = mk.find("place") {
                if word == "move" || word == "copy" {
                    moved.push((word, pl.tokens()[0].text.clone()));
                }
            }
        }
        for cap in core.find_all("capture") {
            let ck = cap.kids();
            if ck.len() >= 2 && ck[0].node().is_some() {
                let word = ck[0].tokens()[0].text.clone();
                if word == "move" || word == "copy" {
                    moved.push((word, ck[1].tokens()[0].text.clone()));
                }
            }
        }
        for (word, root) in moved {
            if let Some(b) = env_lookup(env, &root) {
                if self.hides_loan(&b.ty, &mut BTreeSet::new()) {
                    let verb = if word == "move" { "moves" } else { "copies" };
                    return Some(format!("it {verb} `{root}` ({}), and what that holds is not seen here", strip(&b.ty).show()));
                }
            }
        }
        None
    }

    /// 12.5 (D-1123; X-956): `detach` takes a task out of the scope that bounds the loans its future holds, so the task
    /// outlives them: a detached task's future holds no loan, as a pool launch's does not. What a future borrows is not
    /// part of its type, so `detach` takes a task where it is launched, for its future to be seen: the launch written
    /// there, or an immutable `let` that one initialised on the same scope; anything else is E-ASY-003. A capability is
    /// the one loan allowed: only the entry `main` has a `Supervisor`, and its activation joins its detached tasks before
    /// it ends, so a capability outlives every task that borrows it (4.6, 11.6; X-955). A port of checker/typer.py
    /// `check_detach`.
    pub fn check_detach(&mut self, al: Option<N<'a>>, env: &Env, receiver: Option<&str>) {
        let args = al.map(|a| a.child_nodes("arg")).unwrap_or_default();
        let Some(e) = args.first().and_then(|a| a.find("expr")) else { return };
        let here = self.scope_here(receiver, env);
        let receiver = receiver.unwrap_or("");
        let mut task: Option<String> = None;
        let mut loans: Vec<Loan> = Vec::new();
        let problem = if let Some((scope, mtok, arg)) = self.launch_form(Some(e), env) {
            loans = self.launch_loans.get(&(mtok.line, mtok.col)).cloned().unwrap_or_default();
            if Some(&scope) != here.as_ref() {
                Some(format!("it is launched on another scope than `{receiver}`"))
            } else {
                self.launch_problem(&mtok.text, arg, env)
            }
        } else {
            let core = self.core_expr(e);
            let path = self.path_of_expr(Some(e));
            let moved = core.name() == "markerExpr" && core.tokens()[0].text == "move";
            let b = path.as_ref().filter(|p| moved && !p.contains('.')).and_then(|p| env_lookup(env, p));
            let launched = b.filter(|b| b.kind == "let").and_then(|b| b.launched);
            match launched {
                None => Some(format!("`{}` is neither a launch written there nor an immutable `let` that one initialised", source_text(e))),
                Some((scope, _)) if Some(&scope) != here.as_ref() => Some(format!("`{}` was launched on another scope than `{receiver}`", path.clone().unwrap_or_default())),
                Some((_, why)) => {
                    let p = path.clone().unwrap_or_default();
                    loans = self.own.loans.iter().filter(|l| l.borrow().holder.as_deref() == Some(p.as_str())).cloned().collect();
                    task = Some(p);
                    why
                }
            }
        };
        if let Some(problem) = problem {
            self.asy_err(format!("detach a task where it is launched, so what its future borrows is seen: {problem} (12.5)"), ftok(e), "detach");
            return;
        }
        let mut held: Vec<String> = loans
            .iter()
            .filter_map(|l| {
                let owner = root_of(&l.borrow().owner);
                let capability = env_lookup(env, &owner).is_some_and(|b| matches!(strip(&b.ty), Type::Named(n) if n.package.is_empty() && fortis_names::reading::CAPABILITY_TYPES.contains(&n.name.as_str())));
                (Some(&owner) != task.as_ref() && !capability).then_some(owner)
            })
            .collect();
        held.sort();
        held.dedup();
        if !held.is_empty() {
            let names = held.iter().map(|h| format!("`{h}`")).collect::<Vec<_>>().join(", ");
            let what = task.as_ref().map_or("the task".to_string(), |t| format!("`{t}`"));
            self.asy_err(
                format!("{what} is detached, so it leaves its scope and may outlive what its future borrows ({names}): a detached task's future holds no loan; pass it owned values, a `Shared` handle by `retain()` (12.5)"),
                ftok(e),
                "detach",
            );
        }
    }

    pub fn pool_value(&self, t: &Type) -> bool {
        self.pool_proof(t).is_some_and(|p| p.is_empty())
    }

    /// The proof that a value may cross a pool launch: None where it is not Shareable without loans, else the
    /// parameter values (`$callable:p`, `$future:p`) whose own proofs it still waits on, which a call settles with
    /// the arguments it binds to them (12.5; D-1612). An empty set is a whole proof.
    pub fn pool_proof(&self, t: &Type) -> Option<BTreeSet<String>> {
        fn every<'t>(typer: &Typer<'_>, parts: impl Iterator<Item = &'t Type>, seen: &BTreeSet<String>) -> Option<BTreeSet<String>> {
            let mut out = BTreeSet::new();
            for x in parts {
                out.extend(prove(typer, x, &mut seen.clone())?);
            }
            Some(out)
        }
        fn prove(typer: &Typer<'_>, t: &Type, seen: &mut BTreeSet<String>) -> Option<BTreeSet<String>> {
            if t == &named("Never") || crate::literals::is_strlit(t) { return Some(BTreeSet::new()); }
            if let Type::Optional(x) = t { return prove(typer, x, seen); }
            if let Type::Fn { .. } = t { return Typer::env_proof(t); }
            if !typer.dc.is_shareable(t) { return None; }
            match t {
                Type::Dynamic { .. } => Some(BTreeSet::new()),
                Type::Loan { .. } | Type::TypeParam(_) | Type::Unknown(_) => None,
                Type::Optional(x) => prove(typer, x, seen),
                Type::Tuple(xs) => every(typer, xs.iter(), seen),
                Type::Record(xs) => every(typer, xs.iter().map(|(_, x)| x), seen),
                Type::Named(n) => {
                    if crate::future_effects::is_future(t) { return None; }
                    let mut args = BTreeSet::new();
                    for x in &n.args {
                        args.extend(prove(typer, x, seen)?);
                    }
                    if let Some(d) = typer.decl_of(t).filter(|d| d.kind == "class" || d.kind == "enum") {
                        let key = format!("{}.{}", d.module, d.name);
                        if !seen.insert(key) { return Some(args); }
                        let m: BTreeMap<_, _> = d.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
                        let parts: Vec<Type> = d.fields.iter().map(|(_, (t, _, _))| t).chain(d.variants.iter().flat_map(|(_, v)| v.iter().map(|(_, t)| t))).map(|p| typer.subst(p, &m)).collect();
                        args.extend(every(typer, parts.iter(), seen)?);
                    }
                    Some(args)
                }
                _ => Some(BTreeSet::new()),
            }
        }
        prove(self, t, &mut BTreeSet::new())
    }

    /// The environment proof a closure or a future carries (12.5; D-1612): None where it is not proved Shareable
    /// without loans, else the parameter values it still waits on.
    pub fn env_proof(t: &Type) -> Option<BTreeSet<String>> {
        let s = strip(t);
        if matches!(s, Type::Fn { kind, .. } if kind == "fn mut") {
            return None;
        }
        if matches!(s, Type::Fn { .. }) || crate::future_effects::is_future(s) {
            return s.deferred().filter(|d| d.pool_safe).map(|d| d.pool_params.clone());
        }
        None
    }

    /// 12.5, 12.7 (D-1612): the pool judges the value that is the blocking work, not only a lambda found inside its
    /// argument. A lambda written at the launch has its captures judged where it is written (check_pool_launch);
    /// any other work, a wrapper's result, is proved by the environment proof its value carries through bindings
    /// and calls: a function that returns a parameter's value, or a closure over it, passes on its argument's.
    pub fn check_blocking_work(&mut self, arg_types: &[((String, Type, String), Type, Option<N<'a>>)]) {
        for (_, t, e) in arg_types {
            let Some(e) = *e else { continue };
            let core = self.core_expr(e);
            if core.name() == "lambda" || e.find("lambda").is_none() {
                continue; // the literal is judged by its captures; no lambda is refused there
            }
            if Self::env_proof(t).is_none_or(|p| !p.is_empty()) {
                self.asy_err(format!("`{}` is not the lambda written at the launch, and the environment of the work it gives is not proved Shareable without loans: write the lambda at the launch, with Shareable `move` or `copy` captures (12.5, 12.7)", super::source_text(e)), ftok(e), "launchBlocking");
            }
        }
    }

    pub fn check_pool_launch(&mut self, m: &str, al: Option<N<'a>>, env: &Env, tok: &Token) {
        let args = al.map(|a| a.child_nodes("arg")).unwrap_or_default();
        if args.is_empty() {
            return;
        }
        let e = match args[0].find("expr") {
            Some(e) => e,
            None => return,
        };
        let lam = e.find("lambda");
        if m == "launchBlocking" || lam.is_some() {
            let lam = match lam {
                Some(l) => l,
                None => {
                    self.asy_err("launchBlocking takes a synchronous `fn once` closure (12.5)".into(), ftok(e), m);
                    return;
                }
            };
            let captures = self.pool_captures(lam, env);
            self.pool_note_launch(m, tok, Some(e), captures);
            if lam.words().contains(&"mut") {
                self.asy_err("a `fn mut` closure is not Shareable and cannot cross a pool launch (12.7)".into(), ftok(lam), m);
            }
            if let Some(cl) = lam.child_node("captureList") {
                for cap in cl.child_nodes("capture") {
                    let ck = cap.kids();
                    if let C::T(_) = ck[0] {
                        continue;
                    }
                    let mtok = ck[0].tokens()[0].clone();
                    let marker = mtok.text.clone();
                    let root = ck[1].tokens()[0].text.clone();
                    let b = env_lookup(env, &root);
                    if marker == "alias" || marker == "editable" {
                        self.asy_err(format!("the closure captures a loan of `{root}` (`{marker}`): loans never cross a pool launch (12.5)"), &mtok, m);
                    } else if let Some(b) = b {
                        if known(strip(&b.ty)) && !self.pool_value(strip(&b.ty)) {
                            self.asy_err(format!("the closure captures `{root}` of type {}, which is not Shareable (12.7)", strip(&b.ty).show()), &mtok, m);
                        }
                    }
                }
            }
            return;
        }
        // launchParallel(future): the async call's arguments
        self.pool_note_launch(m, tok, Some(e), Vec::new());
        let inner_al = e.find("argList");
        for a in inner_al.map(|x| x.child_nodes("arg")).unwrap_or_default() {
            let ae = match a.find("expr") {
                Some(x) => x,
                None => continue,
            };
            let mk = ae.find("markerExpr");
            let pl = self.path_of_expr(Some(ae));
            if let Some(mk) = mk {
                let mt = mk.tokens()[0].text.clone();
                if mt == "alias" || mt == "editable" {
                    self.asy_err(format!("`{mt} {}` is a loan: loans never cross a pool launch (12.5)", pl.clone().unwrap_or("None".into())), ftok(ae), m);
                    continue;
                }
            }
            if let Some(pl) = pl {
                let b = env_lookup(env, &root_of(&pl));
                let t = if let Some(place) = ae.find("place") {
                    strip(&self.declared_type(place, env)).clone()
                } else if b.is_some() && !pl.contains('.') {
                    strip(&b.as_ref().unwrap().ty).clone()
                } else {
                    continue;
                };
                if b.as_ref().map_or(false, |b| b.kind == "param" || b.kind == "editable") && mk.is_none() && self.is_bearing(&t) {
                    self.asy_err(format!("`{pl}` is a loan parameter: loans never cross a pool launch (12.5)"), ftok(ae), m);
                } else if mk.is_none() && self.is_bearing(&t) {
                    self.asy_err(format!("`{pl}` is passed by loan: a pool task may not borrow; write `copy {pl}` or `move {pl}` of a Shareable value (12.5)"), ftok(ae), m);
                } else if known(&t) && !self.dc.is_shareable(&t) {
                    self.asy_err(format!("`{pl}` has type {}, which is not Shareable (12.7)", t.show()), ftok(ae), m);
                }
            }
        }
    }

    pub fn shape_err(&mut self, msg: &str, tok: &Token, shape: &str, alternative: &str) {
        self.rec("E-OWN-090", format!("{msg}; alternative: {alternative} (C.2)"), "LANG-07-09", tok, Json::obj([("lowering_row", Json::str(&format!("C.2: {shape}")))]));
    }

    pub fn check_shared_shape(&mut self, args_types: &[(Type, N<'a>)], what: &str) {
        for (t, e) in args_types {
            self.check_stored_type(t, ftok(*e), true);
            if matches!(strip(t), Type::Fn { kind, .. } if kind == "fn mut") {
                self.shape_err(&format!("a `fn mut` closure escapes into {what}"), ftok(*e), &format!("fn mut in {what}"), "a Mutex around the state and a `fn` closure");
            }
        }
    }

    pub fn defer_stmt(&mut self, inner: N<'a>, env: &Env) {
        let blk = inner.find("block").unwrap();
        let mut named = BTreeSet::new();
        lower_names(blk.tokens(), &mut named);
        let roots: BTreeSet<String> = named.into_iter().filter(|n| env_lookup(env, n).is_some()).collect(); // the bindings the defer names, in holes too
        let tok = inner.direct_tokens()[0].clone();
        for r in &roots {
            let Some(b) = env_lookup(env, r) else { continue };
            if b.depth != self.depth {
                continue;
            }
            // a binding of this block that holds a loan, whole (`let r = alias p`, a `from` result) or inside an optional,
            // a tuple or a record (`let t = xs.get(0)`): the loan has ended when the deferred block runs (12.1; D-364)
            let whole = self.own.holders.get(r).map_or(false, |h| h.borrow().holder.as_deref() == Some(r.as_str()));
            let held = self.own.loans.iter().any(|l| l.borrow().holder.as_deref() == Some(r.as_str()));
            if whole || self.holds_loan(&b.ty) || held {
                self.own_err(
                    "E-OWN-052",
                    format!("`{r}` holds a loan that ends when this block exits, before its deferred block runs; the defer may not use it (12.1)"),
                    &tok,
                    r,
                    "loan ended before the defer",
                    "LANG-07-04",
                    "",
                );
            }
        }
        crate::journal::cleanup("defer", "", tok.line, vec![]);
        self.deferred.push((self.depth, roots, tok));
        self.defer_bodies.push((self.depth, blk));
        // D-75: the body runs at every exit of the enclosing block, after any of the statements that follow. It is checked
        // from the registration state without the facts of every place those statements (later defers included) assign
        // or loan exclusively, and its own effects do not happen here: they happen at the block's exit.
        let rest = self.block_rest.clone();
        let saved_facts = self.facts.clone();
        for st in rest {
            for p in self.assigned_places(st) {
                self.inval_log.push(p.clone());
                self.facts.invalidate(&p);
            }
        }
        self.defer_depth += 1;
        let saved_try = self.in_try;
        let saved_own = self.own.copy();
        self.own.end_block(self.depth); // the block's own loans end before its defers (12.1, X-754)
        self.in_try = true;
        let prior_cancel = (self.eff.cancels, std::mem::take(&mut self.eff.cancel_params));
        self.eff.cancels = false;
        self.walk_block(blk, env);
        let site = ftok(blk);
        self.defer_cancellations.insert((site.line, site.col), (self.eff.cancels, self.eff.cancel_params.clone()));
        // its captures happen where it runs, at the exits of the block, not here (12.1, 13; D-1449)
        let added: Vec<(String, String, Option<Token>)> = self.own.captured.items.iter().filter(|(f, _)| !saved_own.captured.contains(f)).map(|(f, state)| (f.clone(), state.clone(), self.capture_tokens.get(f).cloned())).collect();
        self.defer_captures.insert((site.line, site.col), added);
        self.eff.cancels |= prior_cancel.0;
        self.eff.cancel_params.extend(prior_cancel.1);
        self.in_try = saved_try;
        self.defer_depth -= 1;
        self.facts = saved_facts;
        self.own = saved_own;
    }

    pub fn fresh_activation(&mut self) {
        self.facts = Facts::default();
        self.own = Owners::default();
        self.depth = 0;
        self.eff = Summary::default();
        self.reported = BTreeSet::new();
        self.schema = None;
        self.caps_calls = 0;
        self.discharges = vec![];
    }

    #[allow(dead_code)]
    fn _unused(&self) -> Option<Rc<DeclChecker<'a>>> {
        None
    }
}

/// The text of every lower identifier among the tokens, those inside the holes of a string token included: a hole is an
/// expression evaluated where its string is (3.6), so a place named only in `"${t.label}"` is named (D-391).
fn lower_names<'t>(toks: impl IntoIterator<Item = &'t Token>, out: &mut BTreeSet<String>) {
    for t in toks {
        if t.kind == Kind::Lower {
            out.insert(t.text.clone());
        } else if t.kind == Kind::Str && t.text.contains("${") {
            for (k, src) in expr::hole_sources(t).into_iter().enumerate() {
                if let Some(p) = expr::hole_tree_at(t, k, &src) {
                    lower_names(p.toks.iter(), out);
                }
            }
        }
    }
}
