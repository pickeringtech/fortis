//! Parameter coercions (Language Reference 8.5, X-1413), as interpreter/eval.py `coerce_arguments` runs them: a
//! function with coerced parameters is two functions. Its body, woven with its aspects or plain, becomes
//! `<label>#coerced` over the body types; the function itself, over the accepted types, binds each coerced parameter
//! to its coercion's result in parameter order (`or fail` for a `try` coercion) and then calls the body. Call sites,
//! function values and dynamic dispatch reach the function itself, so every call coerces, once, before the hooks.

use std::collections::BTreeSet;

use fortis_types::decls::{named_of_decl, Coerced, Sig};
use fortis_types::types::*;

use super::fb::Fb;
use super::{line_of, BResult, BuildError, Builder};
use crate::model::*;

fn mode_of(m: &str) -> Mode {
    match m.trim_start_matches("...") {
        "editable" => Mode::Editable,
        "owned" => Mode::Owned,
        _ => Mode::Read,
    }
}

fn place(l: LocalId, mode: Mode, ty: Type, line: u32) -> Expr {
    let usage = match mode {
        Mode::Owned => Use::Move,
        Mode::Editable => Use::Editable,
        _ => Use::Read,
    };
    Expr::new(ExprKind::Place(Place::local(l), usage), ty, line)
}

impl<'t, 'a> Builder<'t, 'a> {
    /// Whether a signature has a coerced parameter the checker resolved (8.5).
    pub fn has_coercions(sig: &Sig<'a>) -> bool {
        sig.coerced.iter().any(|c| c.target.is_some())
    }

    /// The call of a parameter's coercion on the argument `value`: the coercion's function, or its intrinsic, as a
    /// call of it in the source is lowered (8.5).
    /// A result `from` the coercion's parameter is a loan of the argument, the coercing function's parameter `arg`
    /// (7.6), and is typed so: a backend borrows it rather than copying it.
    fn coercion_call(&mut self, c: &Coerced<'a>, params: &[(String, Type, String)], value: Expr, arg: &str, line: u32) -> BResult<Expr> {
        let target = c.target.as_deref().ok_or_else(|| BuildError { line, message: format!("the coercion `{}` is not resolved", c.name()) })?;
        let (_, owner, _) = self.ty.dc.coercion_of(c, params);
        let owner = owner.ok_or_else(|| BuildError { line, message: format!("the coercion `{}` is not declared", c.name()) })?;
        let callee = if owner.kind == "func" {
            match self.free_function(&owner) {
                Some(f) => Callee::Func(f),
                None => Callee::Intrinsic(owner.name.clone()),
            }
        } else {
            match self.member_function(&owner, &target.name, target) {
                Some(f) => Callee::Func(f),
                None if super::is_kit_module(&owner.module) => Callee::Intrinsic(format!("kit:{}:{}", owner.module, owner.name)),
                None => Callee::Intrinsic(format!("{}.{}", owner.name, target.name)),
            }
        };
        let (pn, _, pm) = &target.params[0];
        let ret = match &target.ret {
            Type::Loan { inner, mode, .. } => Type::Loan { inner: inner.clone(), mode: mode.clone(), origin: arg.to_string() },
            t => t.clone(),
        };
        let ty = if target.has_mod("try") { named_args("Outcome", vec![ret]) } else { ret };
        Ok(Expr::new(ExprKind::Call { callee, args: vec![Arg { param: pn.clone(), mode: mode_of(pm), value }] }, ty, line))
    }

    /// A function with coerced parameters: its body as `<label>#coerced`, then the function that coerces and calls it.
    pub fn coerced_function(&mut self, sig: &Sig<'a>, label: &str, self_t: Option<Type>, aspects: Vec<N<'a>>) -> BResult<()> {
        let inner = format!("{label}#coerced");
        let body_sig = Sig { params: sig.body_params(), coerced: vec![], ..sig.clone() };
        self.function(&body_sig, &inner, self_t.clone(), aspects)?;
        let line = sig.node.map(line_of).unwrap_or(0);
        let is_try = sig.has_mod("try");
        let is_async = sig.has_mod("async");
        let mut fb = Fb::new(label, &self.ir_module, sig.ret.clone(), is_try);
        fb.bounds = self.where_in_force(sig, self_t.as_ref());
        if let (Some(st), Some(recv)) = (&self_t, &sig.receiver) {
            let mode = match recv.as_str() {
                "editable self" => Mode::Editable,
                "owned self" => Mode::Owned,
                _ => Mode::Read,
            };
            let sl = fb.add_local("self", st.clone(), mode != Mode::Read, LocalKind::SelfParam);
            fb.self_local = Some(sl);
            fb.params.push(Param { local: sl, name: "self".into(), mode, default: None });
        }
        for (pn, pt, pm) in &sig.params {
            let mode = mode_of(pm);
            let l = fb.add_local(pn, pt.clone(), mode == Mode::Editable, LocalKind::Param);
            fb.bind(pn, l);
            fb.params.push(Param { local: l, name: pn.clone(), mode, default: None });
        }
        self.fbs.push(fb);
        let built = self.coercing_body(sig, &inner, is_try, is_async, line);
        let fb = self.fbs.pop().unwrap();
        let body = built?;
        let effects = self.effects_of(label);
        let mut f = fb.finish(line, Some(body), sig.modifiers.clone(), effects, None, None);
        f.source = sig.node.map(|n| self.source_point(n)).into_iter().collect();
        f.bounds = self.bounds_of(sig, self_t.as_ref());
        self.prog.functions.push(f);
        Ok(())
    }

    /// The body of the coercing function: the defaults of its accepted parameters, a `let` per coerced parameter in
    /// parameter order, and the call of `<label>#coerced` with the coerced values (8.5).
    fn coercing_body(&mut self, sig: &Sig<'a>, inner: &str, is_try: bool, is_async: bool, line: u32) -> BResult<Block> {
        // a default has the accepted type, and is coerced like any argument (5.8, 8.5)
        if let Some(pl) = sig.node.and_then(|h| h.find("paramList")) {
            for p in pl.child_nodes("param") {
                if let (Some(pn), Some(ce)) = (p.direct_tokens().first(), p.child_node("constExpr")) {
                    let pt = sig.params.iter().find(|q| q.0 == pn.text).map(|q| q.1.clone()).unwrap_or_else(|| unknown(""));
                    let v = self.default_value(ce, &pt, false)?;
                    let v = self.coerce(v, &pt);
                    if let Some(param) = self.fb().params.iter_mut().find(|q| q.name == pn.text) {
                        param.default = Some(v);
                    }
                }
            }
        }
        self.fb().push_scope();
        let mut stmts = Vec::new();
        let mut args = Vec::new();
        let receiver = self.fb().self_local.map(|sl| (sl, self.fb().params[0].mode, self.fb().locals[sl as usize].ty.clone()));
        if let Some((sl, mode, ty)) = receiver {
            args.push(Arg { param: "self".into(), mode, value: place(sl, mode, ty, line) });
        }
        for (pn, pt, pm) in &sig.params {
            let mode = mode_of(pm);
            let l = self.fb().lookup(pn).ok_or_else(|| BuildError { line, message: format!("the parameter `{pn}` is not bound") })?;
            match sig.coercion(pn).filter(|c| c.target.is_some()) {
                Some(c) => {
                    let call = self.coercion_call(c, &sig.params, place(l, mode, pt.clone(), line), pn, line)?;
                    let try_coercion = c.target.as_deref().map_or(false, |t| t.has_mod("try"));
                    let value = if try_coercion {
                        let success = match strip(&call.ty) {
                            Type::Named(n) if n.name == "Outcome" && !n.args.is_empty() => n.args[0].clone(),
                            t => t.clone(),
                        };
                        Expr::new(ExprKind::OrFail(Box::new(call)), success, line)
                    } else {
                        call
                    };
                    // a loan of the argument keeps its loan type; any other result is the written type's value
                    let lent = matches!(value.ty, Type::Loan { .. });
                    let local_ty = if lent { value.ty.clone() } else { c.body.clone() };
                    let value = if lent { value } else { self.coerce(value, &c.body) };
                    let owned = c.body_mode == "owned";
                    let bl = self.fb().declare(&format!("{pn}#coerced"), local_ty.clone(), false, LocalKind::Temp);
                    stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Let { local: bl, init: value } });
                    let bmode = if owned { Mode::Owned } else { Mode::Read };
                    args.push(Arg { param: pn.clone(), mode: bmode, value: place(bl, bmode, local_ty, line) });
                }
                None => args.push(Arg { param: pn.clone(), mode, value: place(l, mode, pt.clone(), line) }),
            }
        }
        let body_result = if is_try { named_args("Outcome", vec![sig.ret.clone()]) } else { sig.ret.clone() };
        let call_ty = if is_async { named_args("Future", vec![body_result.clone()]) } else { body_result.clone() };
        let call = Expr::new(ExprKind::Call { callee: Callee::Func(self.qualified(&self.ir_module, inner)), args }, call_ty, line);
        let call = if is_async { Expr::new(ExprKind::Await(Box::new(call)), body_result, line) } else { call };
        let result = if is_try { Expr::new(ExprKind::OrFail(Box::new(call)), sig.ret.clone(), line) } else { call };
        stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Return(Some(result)) });
        let locals = self.fb().pop_scope();
        Ok(Block { stmts, locals, line, defers: vec![] })
    }
}

impl<'t, 'a> Builder<'t, 'a> {
    /// What an HTTP host needs of a coerced handler parameter (Platform 4.1; X-1413): the coercion's name, the
    /// function that coerces one decoded value (`coercion_entry`), the body type, and the codes of its failures, which
    /// the host answers 422 and OpenAPI lists.
    pub fn http_coercion(&mut self, sig: &Sig<'a>, label: &str, c: &Coerced<'a>, line: u32) -> BResult<HttpCoercion> {
        let target = c.target.as_deref().ok_or_else(|| BuildError { line, message: format!("the coercion `{}` is not resolved", c.name()) })?.clone();
        let (_, owner, _) = self.ty.dc.coercion_of(c, &sig.params);
        let owner = owner.ok_or_else(|| BuildError { line, message: format!("the coercion `{}` is not declared", c.name()) })?;
        let (name, summary_label) = if owner.kind == "func" {
            (format!("{}.{}", owner.module, owner.name), self.ty.function_label(&owner))
        } else {
            (format!("{}.{}.{}", owner.module, owner.name, target.name), self.ty.method_label(&owner, &target.name))
        };
        let function = self.coercion_entry(sig, label, c, line)?;
        let (codes, open) = if target.has_mod("try") {
            let summary = self.ty.callee_summary(Some(&owner), &target, &summary_label);
            self.failure_codes(&summary.failures)
        } else {
            (vec![], false)
        };
        Ok(HttpCoercion { name, function, body: c.body.clone(), codes, open })
    }

    /// The codes of a failure set's errors, sorted, and whether it is open: open too when an error's declaration is
    /// not found, whose code no answer can then name.
    fn failure_codes(&self, fs: &FailureSet) -> (Vec<String>, bool) {
        let mut codes = BTreeSet::new();
        let mut open = fs.open;
        for identity in &fs.identities {
            match self.error_code(identity) {
                Some(code) => {
                    codes.insert(code);
                }
                None => open = true,
            }
        }
        (codes.into_iter().collect(), open)
    }

    /// The code of the error whose nominal identity is `identity` (`TooMany`, `TooMany@shop@1.0.0/shop.orders`): one
    /// this module declares or imports, or any module of the package declares.
    fn error_code(&self, identity: &str) -> Option<String> {
        let is = |d: &fortis_types::decls::DeclRef<'a>| {
            d.kind == "error" && named_of_decl(d, vec![]).named_ref().is_some_and(|n| n.interface_key() == identity)
        };
        if let Some(d) = self.ty.dc.table.decls.values().find(|d| is(d)) {
            return Some(d.code.clone());
        }
        let loaded = self.ty.dc.sess.loaded.borrow();
        loaded.values().find_map(|t| t.decls.values().find(|d| is(d)).map(|d| d.code.clone()))
    }

    /// The function an HTTP host calls to coerce one decoded argument of a coerced handler parameter (Platform 4.1):
    /// `<label>#coerce <param>`, over the accepted type, giving the body type (`or fail` for a `try` coercion), or a
    /// loan of the argument when the coercion lends one. Built once per parameter.
    fn coercion_entry(&mut self, sig: &Sig<'a>, label: &str, c: &Coerced<'a>, line: u32) -> BResult<String> {
        let inner = format!("{label}#coerce {}", c.param);
        let name = self.qualified(&self.ir_module, &inner);
        if self.prog.function(&name).is_some() {
            return Ok(name);
        }
        let target = c.target.as_deref().ok_or_else(|| BuildError { line, message: format!("the coercion `{}` is not resolved", c.name()) })?;
        let is_try = target.has_mod("try");
        let (pn, pt, pm) = sig.params.iter().find(|p| p.0 == c.param).cloned().ok_or_else(|| BuildError { line, message: format!("no parameter `{}`", c.param) })?;
        let ret = match &target.ret {
            Type::Loan { inner, mode, .. } => Type::Loan { inner: inner.clone(), mode: mode.clone(), origin: pn.clone() },
            _ => c.body.clone(),
        };
        let mut fb = Fb::new(&inner, &self.ir_module, ret.clone(), is_try);
        let mode = mode_of(&pm);
        let l = fb.add_local(&pn, pt.clone(), mode == Mode::Editable, LocalKind::Param);
        fb.bind(&pn, l);
        fb.params.push(Param { local: l, name: pn.clone(), mode, default: None });
        self.fbs.push(fb);
        let built = self.coercion_entry_body(sig, c, l, mode, &pt, &pn, is_try, line);
        let fb = self.fbs.pop().unwrap();
        let body = built?;
        let modifiers = if is_try { vec!["try".to_string()] } else { vec![] };
        let effects = self.effects_of(label);
        let mut f = fb.finish(line, Some(body), modifiers, effects, None, None);
        f.source = sig.node.map(|n| self.source_point(n)).into_iter().collect();
        self.prog.functions.push(f);
        Ok(name)
    }

    #[allow(clippy::too_many_arguments)]
    fn coercion_entry_body(&mut self, sig: &Sig<'a>, c: &Coerced<'a>, l: LocalId, mode: Mode, pt: &Type, pn: &str, is_try: bool, line: u32) -> BResult<Block> {
        self.fb().push_scope();
        let call = self.coercion_call(c, &sig.params, place(l, mode, pt.clone(), line), pn, line)?;
        let value = if is_try {
            let success = match strip(&call.ty) {
                Type::Named(n) if n.name == "Outcome" && !n.args.is_empty() => n.args[0].clone(),
                t => t.clone(),
            };
            Expr::new(ExprKind::OrFail(Box::new(call)), success, line)
        } else {
            call
        };
        let value = if matches!(value.ty, Type::Loan { .. }) { value } else { self.coerce(value, &c.body) };
        let stmts = vec![Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Return(Some(value)) }];
        let locals = self.fb().pop_scope();
        Ok(Block { stmts, locals, line, defers: vec![] })
    }
}

use fortis_syntax::view::N;
