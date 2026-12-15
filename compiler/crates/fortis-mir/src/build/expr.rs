//! Expressions: names, places, operators, calls (with dispatch, modes, defaults), constructors, lambdas, `match`
//! and `if` expressions, outcome handling, literals and interpolation.

use std::collections::BTreeMap;

use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};
use fortis_types::decls::{named_of_decl, DeclRef, Sig};
use fortis_types::types::*;

use super::fb::{Fb, LambdaCtx};
use super::{err, line_of, tok_line, BResult, BuildError, Builder};
use crate::model::*;

/// The capacity a type writes (6.7): `N` of `Array[T, N]` or `FixedList[T, N]`, and the third argument of
/// `FixedMap[K, V, N]`. `Array[T].filled(v)` writes none and takes its size from the expected type.
fn written_capacity(t: &Type) -> Option<i128> {
    match strip(t) {
        Type::Named(tn) => tn.args.get(if tn.name == "FixedMap" { 2 } else { 1 }).map(|a| fortis_types::literals::parse_int(a.show().trim_start_matches('#'))),
        _ => None,
    }
}

/// Whether the method call `e`, built on the receiver place `local`, takes that receiver (`owned self`): the
/// receiver is then moved into the method, which destroys it (7.9). A read or editable receiver stays in place.
fn receiver_moved(e: &Expr, local: LocalId) -> bool {
    match &e.kind {
        ExprKind::Call { args, .. } => args.iter().any(|a| matches!(&a.value.kind, ExprKind::Place(p, Use::Move) if p.local == local)),
        ExprKind::Block(b) => b.stmts.iter().any(|s| match &s.kind {
            StmtKind::Give(x) | StmtKind::Expr(x) | StmtKind::Discard(x) => receiver_moved(x, local),
            StmtKind::Let { init, .. } => receiver_moved(init, local),
            _ => false,
        }),
        ExprKind::OrFail(x) | ExprKind::Present(x) | ExprKind::Temp { value: x, .. } => receiver_moved(x, local),
        _ => false,
    }
}

fn bx(e: Expr) -> Box<Expr> {
    Box::new(e)
}

/// The temporary under a chain of tuple fields, and the indexes from the outside in (`.0.1` is `[0, 1]`).
fn tuple_temp_proj(e: &Expr, suffix: Vec<u32>) -> Option<(LocalId, Vec<u32>)> {
    match &e.kind {
        ExprKind::Temp { local, .. } => Some((*local, suffix)),
        ExprKind::TupleField(inner, i) => {
            let mut path = vec![*i];
            path.extend(suffix);
            tuple_temp_proj(inner, path)
        }
        _ => None,
    }
}

/// Split that chain into the temporary expression itself and the same indexes. The temporary is what a
/// consuming use discards, so the slot is filled; an intermediate projection is not a temporary.
fn split_tuple_temp(e: Expr, suffix: Vec<u32>) -> Option<(Expr, Vec<u32>)> {
    match e.kind {
        ExprKind::Temp { .. } => Some((e, suffix)),
        ExprKind::TupleField(inner, i) => {
            let mut path = vec![i];
            path.extend(suffix);
            split_tuple_temp(*inner, path)
        }
        _ => None,
    }
}

/// `ir` is `bare@module` and `bare_ty` is that bare nominal: the call's result is the disambiguated enum (D-142).
fn nominal_shadow(bare_ty: &Type, ir: &Type) -> bool {
    match (strip(bare_ty), strip(ir)) {
        (Type::Named(b), Type::Named(i)) => i.name.split_once('@').is_some_and(|(n, _)| n == b.name),
        _ => false,
    }
}

/// Mark the root of a core signature's type as a standard-library type. A single-file program's class has an empty
/// identity, the same as a core type, so `rust_ty` would otherwise spell both `Duration`. Type arguments stay as
/// written: `List[Duration].default` carries the program's `Duration`, not `rt::Duration` (D-142).
fn mark_standard(t: &Type, module: &str) -> Type {
    if !fortis_types::decls::is_standard(module) {
        return t.clone();
    }
    match t {
        Type::Named(n) => {
            let mut n = n.clone();
            if n.package.is_empty() {
                n.package = module.to_string();
            }
            Type::Named(n)
        }
        Type::Refined { base, lo, hi, kind } => {
            let mut base = base.clone();
            if base.package.is_empty() {
                base.package = module.to_string();
            }
            Type::Refined { base, lo: *lo, hi: *hi, kind: kind.clone() }
        }
        Type::Optional(i) => Type::Optional(Box::new(mark_standard(i, module))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| mark_standard(x, module)).collect()),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(mark_standard(inner, module)), mode: mode.clone(), origin: origin.clone() },
        other => other.clone(),
    }
}

/// The type a value of `t` has when read: refinements and loans fall away.
pub fn value_ty(t: &Type) -> Type {
    match strip(t) {
        Type::Refined { base, .. } => Type::Named(base.clone()),
        other => other.clone(),
    }
}

/// Whether a value of `t` may own a cleanup that only its run-time value shows: a type parameter, a `dynamic`
/// interface or a closure (which owns its `copy`, `move` and bare captures), also inside an optional, a tuple, a
/// record or a generic type's arguments. A loan owns nothing, and neither does a future, a task or a failure, which
/// are consumed where they go (7.9, 12.3; D-950, D-959).
pub fn may_own_opaque(t: &Type) -> bool {
    match t {
        Type::TypeParam(_) | Type::Dynamic(_) | Type::Fn { .. } => true,
        Type::Optional(i) => may_own_opaque(i),
        Type::Tuple(items) => items.iter().any(may_own_opaque),
        Type::Record(fs) => fs.iter().any(|(_, x)| may_own_opaque(x)),
        Type::Named(n) => {
            !(n.package.is_empty() && ["Future", "Task", "Failure", "Scope", "Weak", "Supervisor", "ListCursor", "Secret"].contains(&n.name.as_str()))
                && n.args.iter().any(may_own_opaque)
        }
        _ => false,
    }
}

/// Number of optional layers, ignoring loans and refinements at each layer (X-800).
pub fn optional_depth(t: &Type) -> usize {
    match strip(t) { Type::Optional(i) => 1 + optional_depth(i), _ => 0 }
}

/// Whether `t` is `Never` under any number of optional layers. Such a value widens to a
/// deeper optional by its uninhabited payload, keeping every presence tag; it is never
/// injected into a further present layer (X-824; D-887).
pub fn never_bottom(t: &Type) -> bool {
    match strip(t) { Type::Optional(i) => never_bottom(i), t => *t == never() }
}

/// The present layers the success value of an `or recover` or a `catch` (an `outcome` of type `Outcome[S]`) takes
/// on its way into the expression's type `result`: where the expected type is a deeper optional than `S` (`opt(k) or
/// recover null` with `opt` giving an `Int?`, stored in an `(Int?)?`), the success value is injected as any value is,
/// and the recovered value is already of `result` (6.8; D-952). A `Never` payload is never injected (D-887).
pub fn success_layers(result: &Type, outcome: &Type) -> usize {
    let success = match strip(outcome) {
        Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && n.args.len() == 1 => &n.args[0],
        _ => return 0,
    };
    let have = strip(success);
    if !known(result) || !(known(have) || matches!(have, Type::TypeParam(_))) || never_bottom(have) {
        return 0;
    }
    optional_depth(result).saturating_sub(optional_depth(have))
}

/// Unsuffixed integer literals take the expected integer type, including through arithmetic
/// and value-producing branches (LR 6.2, 6.4; D-245, D-515). This selects a literal's type;
/// it never inserts a conversion on an existing value, call, or explicit conversion.
/// An integer literal, or one negated, as lowered (D-2640).
fn int_literal_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Const(Const::Int(_)) => true,
        ExprKind::Unary(UnOp::Neg, a) => matches!(a.kind, ExprKind::Const(Const::Int(_))),
        _ => false,
    }
}

fn context_literals(e: &mut Expr, want: &Type) {
    let target = match strip(want) {
        Type::Optional(inner) => &**inner,
        t => t,
    };
    if int_bounds(target).is_none() { return; }
    // The expected interval belongs to the whole expression, not to each operand:
    // `2 + 3` may have type Int<5..5>, but neither literal has value 5.
    let base = match target {
        Type::Refined { base, .. } => Type::Named(base.clone()),
        t => t.clone(),
    };
    let target = &base;
    let selected = e.ty.clone();
    match &mut e.kind {
        ExprKind::Const(Const::Int(_)) => e.ty = target.clone(),
        ExprKind::Unary(UnOp::Neg, a) => {
            context_literals(a, target);
            e.ty = target.clone();
        }
        ExprKind::Binary(op, a, b) if !op.is_comparison() => {
            context_literals(a, target);
            context_literals(b, target);
            e.ty = target.clone();
        }
        ExprKind::OrRecover(_, fallback) | ExprKind::Coalesce(_, fallback) => context_literals(fallback, &selected),
        ExprKind::Catch { handler, .. } => context_transfers(handler, &selected, true),
        ExprKind::Block(b) => context_transfers(b, target, false),
        ExprKind::If { then, els, .. } => {
            context_transfers(then, target, false);
            context_transfers(els, target, false);
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                match &mut arm.body {
                    ArmBody::Expr(e) => context_literals(e, target),
                    ArmBody::Block(b) => context_transfers(b, target, false),
                }
            }
        }
        _ => {}
    }
}

fn context_transfers(b: &mut Block, ty: &Type, recover: bool) {
    for s in &mut b.stmts {
        match &mut s.kind {
            StmtKind::Recover(e) if recover => context_literals(e, ty),
            StmtKind::Give(e) if !recover => context_literals(e, ty),
            StmtKind::Block(b) | StmtKind::Loop { body: b, .. } | StmtKind::For { body: b, .. } | StmtKind::Scope { body: b, .. } => context_transfers(b, ty, recover),
            StmtKind::If { then, els, .. } => {
                context_transfers(then, ty, recover);
                if let Some(b) = els { context_transfers(b, ty, recover); }
            }
            StmtKind::Match { arms, .. } => {
                for arm in arms { if let ArmBody::Block(b) = &mut arm.body { context_transfers(b, ty, recover); } }
            }
            _ => {}
        }
    }
}

impl<'t, 'a> Builder<'t, 'a> {
    /// Construct opaque markup in the kit's lexical scope, without granting that scope to any
    /// user expression. Names contain `#`, which source identifiers cannot spell. These are
    /// ordinary private functions, so C1.class needs no exception or forgeable expression flag.
    fn html_construct(&self, content: Expr, ty: Type, line: u32) -> Expr {
        let name = format!("fortis.web.ssr::#html:{}:{}", self.ir_module, ty.show());
        self.html_constructors.borrow_mut().insert(name.clone(), ty.clone());
        Expr::new(ExprKind::Call {
            callee: Callee::Func(name),
            args: vec![Arg { param: "content".into(), mode: Mode::Owned, value: content }],
        }, ty, line)
    }

    /// Construct a `sqlite` block's value in the data kit's lexical scope, as `html_construct` does for markup: a
    /// private function per block, whose name source cannot spell (LR 16.3; X-1406). A decoder reaches it as its own
    /// closure and is boxed inside, as a field of `dynamic fn` type is everywhere; each lambda has its own closure
    /// type (8.4), hence one function per block.
    fn data_construct(&self, class: String, fields: Vec<(String, Expr)>, ty: Type, line: u32) -> Expr {
        let serial = self.data_constructors.borrow().len();
        let name = format!("fortis.data::#sql:{}:{}:{serial}", self.ir_module, ty.show());
        let mut shape = vec![];
        let mut args = vec![];
        for (field, e) in fields {
            if let ExprKind::ToDynamic { iface, value, borrowed } = &e.kind {
                shape.push((field.clone(), value.ty.clone(), Some((e.ty.clone(), iface.clone(), *borrowed))));
                args.push(Arg { param: field, mode: Mode::Owned, value: (**value).clone() });
            } else {
                shape.push((field.clone(), e.ty.clone(), None));
                args.push(Arg { param: field, mode: Mode::Owned, value: e });
            }
        }
        self.data_constructors.borrow_mut().insert(name.clone(), (class, shape, ty.clone()));
        Expr::new(ExprKind::Call { callee: Callee::Func(name), args }, ty, line)
    }

    pub(super) fn finish_data_constructors(&mut self) {
        for (name, (class, shape, ty)) in self.data_constructors.take() {
            let label = name.strip_prefix("fortis.data::").unwrap();
            let mut fb = Fb::new(label, "fortis.data", ty.clone(), false);
            let mut fields = vec![];
            for (field, field_ty, boxed) in shape {
                let local = fb.add_local(&field, field_ty.clone(), false, LocalKind::Param);
                fb.params.push(Param { local, name: field.clone(), mode: Mode::Owned, default: None });
                let place = Expr::new(ExprKind::Place(Place::local(local), Use::Move), field_ty, 0);
                let value = match boxed {
                    Some((dynamic, iface, borrowed)) => Expr::new(ExprKind::ToDynamic { iface, value: Box::new(place), borrowed }, dynamic, 0),
                    None => place,
                };
                fields.push((field, value));
            }
            let value = Expr::new(ExprKind::Construct { ty: class, fields }, ty, 0);
            let body = Block { stmts: vec![Stmt::new(0, StmtKind::Return(Some(value)))], ..Block::default() };
            let effects = Effects { effects: vec![("alloc".into(), "proved".into())], ..Effects::default() };
            self.prog.functions.push(fb.finish(0, Some(body), vec!["pure".into()], effects, None, None));
        }
    }

    pub(super) fn finish_html_constructors(&mut self) {
        for (name, ty) in self.html_constructors.take() {
            let label = name.strip_prefix("fortis.web.ssr::").unwrap();
            let mut fb = Fb::new(label, "fortis.web.ssr", ty.clone(), false);
            let local = fb.add_local("content", string(), false, LocalKind::Param);
            fb.params.push(Param { local, name: "content".into(), mode: Mode::Owned, default: None });
            let content = Expr::new(ExprKind::Place(Place::local(local), Use::Move), string(), 0);
            let value = Expr::new(ExprKind::Construct { ty: "Html".into(), fields: vec![("content".into(), content)] }, ty, 0);
            let body = Block { stmts: vec![Stmt::new(0, StmtKind::Return(Some(value)))], ..Block::default() };
            let effects = Effects { effects: vec![("alloc".into(), "proved".into())], ..Effects::default() };
            self.prog.functions.push(fb.finish(0, Some(body), vec!["pure".into()], effects, None, None));
        }
    }

    /// A value where `want` is expected: `T` into `T?` is wrapped explicitly.
    pub fn coerce(&self, mut e: Expr, want: &Type) -> Expr {
        // Only a checked literal conversion may construct the kit's opaque LocalPath (Platform 4.1).
        let mut target = strip(want);
        while let Type::Optional(inner) = target { target = strip(inner); }
        if matches!(&e.kind, ExprKind::Const(Const::Str(_))) {
            if let Some(d) = self.ty.decl_of(target).filter(|d| d.module == "fortis.http.server" && d.name == "LocalPath") {
                let line = e.line;
                e.ty = string();
                e = Expr::new(ExprKind::Construct { ty: self.tname(&d.name, &d.type_identity()), fields: vec![("value".into(), e)] }, target.clone(), line);
            }
        }
        if fortis_types::html::widens(&e.ty, want) {
            let line = e.line;
            let field = Expr::new(ExprKind::Field(Box::new(e), "content".into()), string(), line);
            let content = Expr::new(ExprKind::Interpolate(vec![Part::Show(field)]), string(), line);
            return self.html_construct(content, want.clone(), line);
        }
        context_literals(&mut e, want);
        if matches!(strip(want), Type::Fn { dynamic: true, .. })
            && matches!(strip(&e.ty), Type::Fn { dynamic: false, .. }) {
            let line = e.line;
            return Expr::new(ExprKind::ToDynamic { iface: String::new(), value: Box::new(e), borrowed: false }, want.clone(), line);
        }
        // Aggregate literals inherit the destination's field types, including optional injection (D-715).
        match (&mut e.kind, strip(want)) {
            (ExprKind::Record(fields), Type::Record(types)) => {
                for (name, value) in fields {
                    if let Some((_, ty)) = types.iter().find(|(n, _)| n == name) {
                        *value = self.coerce(value.clone(), ty);
                    }
                }
                e.ty = want.clone();
            }
            (ExprKind::Tuple(values), Type::Tuple(types)) if values.len() == types.len() => {
                for (value, ty) in values.iter_mut().zip(types) {
                    *value = self.coerce(value.clone(), ty);
                }
                e.ty = want.clone();
            }
            _ => {}
        }
        // A value-producing branch converts the selected value at its own exit. In
        // particular a generic U branch joined with null must inject U even if U
        // becomes optional at the call site (X-800).
        match &mut e.kind {
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    match &mut arm.body {
                        ArmBody::Expr(value) => *value = self.coerce(value.clone(), want),
                        ArmBody::Block(block) => self.coerce_gives(block, want),
                    }
                }
                e.ty = want.clone();
            }
            ExprKind::If { then, els, .. } => {
                self.coerce_gives(then, want);
                self.coerce_gives(els, want);
                e.ty = want.clone();
            }
            ExprKind::Block(block) => {
                self.coerce_gives(block, want);
                e.ty = want.clone();
            }
            _ => {}
        }
        // Integer assignability is already checked by interval containment. When an existing
        // value uses another machine width (Byte passed to Int, for example), preserve its
        // value in the destination representation. A recovery fallback keeps the success
        // type first; this adjustment applies to the complete selected value (D-560).
        if let (Some((lo, hi)), Some((wlo, whi)), Some(source), Some(target)) = (int_bounds(&e.ty), int_bounds(want), base_name(&e.ty), base_name(want)) {
            if source != target && wlo <= lo && hi <= whi {
                let callee = Callee::Intrinsic(format!("as:int_widen:{source}:{target}"));
                let line = e.line;
                return Expr::new(ExprKind::Call { callee, args: vec![Arg { param: "value".into(), mode: Mode::Read, value: e }] }, want.clone(), line);
            }
        }
        // a class value where `dynamic I` (owned) or `alias dynamic I` is expected: an explicit conversion
        let dynamic = match want {
            Type::Dynamic(n) => Some((self.tname(&n.name, &n.package), false)),
            Type::Loan { inner, .. } => match &**inner {
                Type::Dynamic(n) => Some((self.tname(&n.name, &n.package), true)),
                _ => None,
            },
            _ => None,
        };
        if let Some((iface, borrowed)) = dynamic {
            let have = strip(&e.ty);
            // a class value, or a value of a type parameter bounded by the interface (D-88 (b))
            if matches!(have, Type::Named(_) | Type::TypeParam(_)) {
                let line = e.line;
                return Expr::new(ExprKind::ToDynamic { iface, value: Box::new(e), borrowed }, want.clone(), line);
            }
        }
        // `List.of(a, b)` (or `Set.of`) where a collection of `dynamic I` is expected: each element converts, so the
        // collection holds the interface's values (D-148)
        if let (Type::Named(wn), Type::Named(hn)) = (strip(want), strip(&e.ty)) {
            if wn.package.is_empty() && hn.package.is_empty() && wn.name == hn.name && wn.args.len() == 1 && wn.args != hn.args && matches!(strip(&wn.args[0]), Type::Dynamic(_)) {
                if let ExprKind::Call { callee: Callee::Intrinsic(name), args } = &e.kind {
                    if *name == format!("{}.of", wn.name) {
                        let elem = wn.args[0].clone();
                        let args = args.iter().map(|a| Arg { param: a.param.clone(), mode: a.mode, value: self.coerce(a.value.clone(), &elem) }).collect();
                        return Expr::new(ExprKind::Call { callee: Callee::Intrinsic(name.clone()), args }, want.clone(), e.line);
                    }
                }
            }
        }
        let w = strip(want);
        if let Type::Optional(inner) = w {
            let have = strip(&e.ty);
            let is_null = matches!(e.kind, ExprKind::Const(Const::Null));
            // a value of a type parameter is injected like any other: `out = copy value` into a `T?` (6.8; D-55.5)
            if !is_null && optional_depth(have) < optional_depth(w) && (known(have) || matches!(have, Type::TypeParam(_))) && !never_bottom(have) {
                let line = e.line;
                return Expr::new(ExprKind::Present(bx(self.coerce(e, inner))), w.clone(), line);
            }
        }
        e
    }

    fn coerce_gives(&self, block: &mut Block, want: &Type) {
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Give(value) => *value = self.coerce(value.clone(), want),
                StmtKind::Block(b) | StmtKind::Loop { body: b, .. } | StmtKind::For { body: b, .. } => self.coerce_gives(b, want),
                StmtKind::If { then, els, .. } => {
                    self.coerce_gives(then, want);
                    if let Some(b) = els { self.coerce_gives(b, want); }
                }
                StmtKind::Match { arms, .. } => {
                    for arm in arms { if let ArmBody::Block(b) = &mut arm.body { self.coerce_gives(b, want); } }
                }
                _ => {}
            }
        }
    }

    /// A read argument lends an interface conversion, including one inside present
    /// injection. Its representation is a trait-object loan, so it does not box (D-605).
    fn coerce_arg(&self, e: Expr, want: &Type, mode: Mode) -> Expr {
        fn lend(e: &mut Expr) {
            match &mut e.kind {
                ExprKind::Present(value) => lend(value),
                ExprKind::ToDynamic { iface, borrowed, .. } if !iface.is_empty() => *borrowed = true,
                _ => {}
            }
        }
        let mut e = self.coerce(e, want);
        if mode == Mode::Read { lend(&mut e); }
        e
    }

    pub fn expr_c(&mut self, c: C<'a>) -> BResult<Expr> {
        match c {
            C::N(n) => self.expr(n),
            C::T(t) => self.literal_tok(t, None),
        }
    }

    /// A value in a consuming position (a binding, an owned argument, a returned value) is not itself a
    /// statement temporary: its consumer owns it (7.9).
    pub fn expr_moved(&mut self, n: N<'a>) -> BResult<Expr> {
        self.with_consume(n, true)
    }

    pub fn expr(&mut self, n: N<'a>) -> BResult<Expr> {
        self.with_consume(n, false)
    }

    fn with_consume(&mut self, n: N<'a>, consuming: bool) -> BResult<Expr> {
        let saved = self.consuming;
        self.consuming = consuming;
        let built = self.expr_produce(n);
        self.consuming = saved;
        let mut e = built?;
        // Only written branch constructs carry a source identity. Grammar wrappers retain it.
        let kids = n.kids();
        if matches!(n.name(), "coalesceExpr" | "outcomeExpr") && kids.len() > 1 {
            let tok = kids[1].tok().unwrap();
            let kind = if n.name() == "coalesceExpr" { 2 } else if tok.text == "catch" { 5 } else if kids[2].text_is("fail") { 3 } else { 4 };
            e.coverage_site = Some((tok.line as u32, tok.col as u32, kind));
        }

        let ty = e.ty.clone();
        context_literals(&mut e, &ty);
        // a consuming position takes ownership, including a field moved out of a temporary and a value
        // forwarded by `??` or `or fail` (7.9). The temporary stays, and does not destroy what moved out.
        let point = self.source_point(n);
        let mut e = if consuming { self.take_owned(e) } else { self.hold(e) };
        if !e.source.contains(&point) { e.source.push(point); }
        Ok(e)
    }

    /// A single-child wrapper is the same value as its child, so a consuming position stays consuming.
    fn propagate(&mut self, c: C<'a>) -> BResult<Expr> {
        let consuming = self.consuming;
        match c {
            C::N(n) => self.with_consume(n, consuming),
            C::T(t) => {
                let e = self.literal_tok(t, None)?;
                Ok(if consuming { e } else { self.hold(e) })
            }
        }
    }

    /// A newly created owned value that nothing takes ownership of is a statement temporary, destroyed at the
    /// end of the full statement in reverse creation order (5.7, 7.9). A projection, a place or a constant is
    /// not one: it does not create a value, and dropping it as well as its source would run one cleanup twice.
    pub(super) fn hold(&mut self, e: Expr) -> Expr {
        if self.fbs.is_empty() || self.fb().stmt_temps.is_empty() {
            return e;
        }
        // a moved or copied place in a position that does not take ownership (`show(move d)`, the fallback of a `??`
        // lent for a call) is a value nobody owns: the statement's own, destroyed at its end (7.9; D-375). An `or
        // recover` or a `catch` gives one of two values its sides make as owned (`outcome`), so the expression as a
        // whole is held (D-413)
        let create = matches!(
            e.kind,
            ExprKind::Call { .. }
                | ExprKind::Construct { .. }
                | ExprKind::Variant { .. }
                | ExprKind::Tuple(_)
                | ExprKind::Record(_)
                | ExprKind::Block(_)
                | ExprKind::If { .. }
                | ExprKind::Match { .. }
                | ExprKind::Await(_)
                | ExprKind::Place(_, Use::Move | Use::Copy)
                | ExprKind::OrRecover(..)
                | ExprKind::Catch { .. }
        );
        // A discarded recovery retains the try side's loan type, but its fallback may make or move a value
        // of the statement's own (7.9; D-454). It needs the same slot as an owned result: the backend decides
        // from the selected side whether the slot owns a value or merely holds a successful loan (D-451).
        let recovery_drop = matches!(&e.kind, ExprKind::OrRecover(..) | ExprKind::Catch { .. })
            && matches!(&e.ty, Type::Loan { inner, .. } if self.ty.dc.has_drop(inner));
        // A value made here whose type does not say whether it owns a cleanup (a type parameter, a `dynamic`
        // interface, a closure that may own its captures) is held too: the backend destroys it by what it is at
        // run time, and a value that owns nothing destroys nothing (7.9; D-950, D-959)
        let opaque = !matches!(e.kind, ExprKind::Place(..)) && may_own_opaque(&e.ty);
        // a lambda whose capture list moves or copies in a value that may own a cleanup owns that value: unbound
        // (called at once, or lent for a call), it is the statement's own too. An `async` lambda hands its captures
        // to the future its call makes (7.9; D-950)
        let owning_closure = matches!(&e.kind, ExprKind::Closure { captures, .. } if captures.iter().any(|c| {
            matches!(c.kind, ExprKind::Place(_, Use::Move | Use::Copy)) && (self.ty.dc.has_drop(&c.ty) || may_own_opaque(&c.ty))
        })) && !matches!(&e.ty, Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async"));
        // a running server stops when it is destroyed (Platform 2.3), which its type does not say: one no binding
        // holds is the statement's own, so the backend stops it at the statement's end (R13; D-1028)
        // (`start` is a `try` call, so the value is usually an `or fail`'s)
        let running = matches!(e.kind, ExprKind::Call { .. } | ExprKind::OrFail(..))
            && matches!(strip(&e.ty), Type::Named(n) if n.package.is_empty() && n.name == "RunningServer");
        if !(create || owning_closure || running) || !(self.ty.dc.has_drop(&e.ty) || recovery_drop || opaque || running) {
            return e;
        }
        if matches!(e.kind, ExprKind::Place(..)) && matches!(strip(&e.ty), Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Future" | "Task")) {
            return e; // a future or a task moved is consumed where it goes (12.3), never a temporary
        }
        let ty = e.ty.clone();
        let line = e.line;
        let local = self.fb().stmt_temp(ty.clone());
        Expr::new(ExprKind::Temp { local, value: bx(e) }, ty, line)
    }

    pub(super) fn untrack_temp(&mut self, local: LocalId) {
        if let Some(v) = self.fb().stmt_temps.last_mut() {
            v.retain(|id| *id != local);
        }
    }

    /// An owned use consumes the temporary: the consumer owns the value (7.9). A field of a temporary is
    /// moved out of it; the temporary stays, and must not destroy that field again. `??`, `or fail`,
    /// `or recover`, `present` and `success` forward one value, so the same transfer applies to the operand
    /// that is selected. The operand that does not run is never created.
    fn take_owned(&mut self, recv: Expr) -> Expr {
        let line = recv.line;
        let ty = recv.ty.clone();
        let site = recv.coverage_site;
        let source = recv.source.clone();
        let mut result = match recv.kind {
            ExprKind::Temp { local, value } => {
                self.untrack_temp(local);
                *value
            }
            ExprKind::Field(inner, name) => {
                if let ExprKind::Temp { local, .. } = &inner.kind {
                    let local = *local;
                    let ft = ty;
                    // The temporary stays tracked: it is destroyed at the end of the statement (7.9). A trivial
                    // field is read and a copyable field is copied, so cleanup still sees them. Only a
                    // non-copyable field is moved out, and the temporary must not destroy that field again.
                    // Copyable as v1.0 judged it, so the choice of every accepted program stays (X-1381).
                    let use_of = if self.ty.dc.is_trivial(&ft) {
                        Use::Read
                    } else if self.ty.dc.is_copyable_as_declared(&ft) {
                        Use::Copy
                    } else {
                        Use::Move
                    };
                    let moved = Expr::new(ExprKind::Place(Place::local(local).field(&name), use_of), ft.clone(), line);
                    let discard = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Discard(*inner) };
                    let give = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(moved) };
                    let body = Block { stmts: vec![discard, give], locals: vec![], line, defers: vec![] };
                    Expr::new(ExprKind::Block(body), ft, line)
                } else {
                    Expr { kind: ExprKind::Field(inner, name), ..recv }
                }
            }
            ExprKind::TupleField(inner, index) => {
                // `.0` of a temporary is the same transfer as a field. The temporary stays tracked and is
                // destroyed at the end of the statement, after the consumer (7.9). A trivial element is read
                // and a copyable one is copied, so the other elements stay in the tuple. Only a non-copyable
                // element is moved out. A chain `.0.1` is one place with both projections. The discarded
                // expression is the temporary itself: discarding an intermediate projection would leave the
                // slot unfilled, and the place move would then read an empty temporary.
                if tuple_temp_proj(&inner, vec![index]).is_some() {
                    let (temp, proj) = split_tuple_temp(*inner, vec![index]).expect("tuple temp");
                    let local = match &temp.kind {
                        ExprKind::Temp { local, .. } => *local,
                        _ => unreachable!("split_tuple_temp returns the temporary"),
                    };
                    let ft = ty;
                    let mut place = Place::local(local);
                    for i in proj {
                        place = place.tuple(i);
                    }
                    let use_of = if self.ty.dc.is_trivial(&ft) {
                        Use::Read
                    } else if self.ty.dc.is_copyable_as_declared(&ft) {
                        Use::Copy
                    } else {
                        Use::Move
                    };
                    let moved = Expr::new(ExprKind::Place(place, use_of), ft.clone(), line);
                    let discard = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Discard(temp) };
                    let give = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(moved) };
                    let body = Block { stmts: vec![discard, give], locals: vec![], line, defers: vec![] };
                    Expr::new(ExprKind::Block(body), ft, line)
                } else {
                    Expr { kind: ExprKind::TupleField(inner, index), ty, line, owner_args: recv.owner_args, test_fail_site: recv.test_fail_site, coverage_site: recv.coverage_site, source: recv.source }
                }            }
            ExprKind::Coalesce(a, b) => {
                let a = self.take_owned(*a);
                let b = self.take_owned(*b);
                Expr::new(ExprKind::Coalesce(bx(a), bx(b)), ty, line)
            }
            ExprKind::OrFail(a) => Expr { test_fail_site: recv.test_fail_site, ..Expr::new(ExprKind::OrFail(bx(self.take_owned(*a))), ty, line) },
            ExprKind::OrRecover(a, b) => {
                let a = self.take_owned(*a);
                let b = self.take_owned(*b);
                Expr::new(ExprKind::OrRecover(bx(a), bx(b)), ty, line)
            }
            ExprKind::Present(a) => Expr::new(ExprKind::Present(bx(self.take_owned(*a))), ty, line),
            ExprKind::Success(a) => Expr::new(ExprKind::Success(bx(self.take_owned(*a))), ty, line),
            kind => Expr { kind, ty, line, owner_args: recv.owner_args, test_fail_site: recv.test_fail_site, coverage_site: recv.coverage_site, source: recv.source },
        };
        if site.is_some() { result.coverage_site = site; }
        for p in source { if !result.source.contains(&p) { result.source.push(p); } }
        result
    }

    /// A condition has no full-statement end of its own (decision for the integrator): its temporaries die when
    /// the condition finishes, before the branch or the next iteration. Native code drops them there too.
    pub fn seal_cond(&mut self, cond: N<'a>) -> BResult<Expr> {
        let line = line_of(cond);
        self.fb().stmt_temps.push(vec![]);
        let init = self.expr(cond);
        let temps = self.fb().stmt_temps.pop().unwrap();
        let init = init?;
        let n = self.fb().locals.len();
        let local = self.fb().add_local(&format!("__cond{n}"), boolean(), false, LocalKind::Temp);
        let give_v = Expr::new(ExprKind::Place(Place::local(local), Use::Read), boolean(), line);
        let body = Block {
            stmts: vec![Stmt { source: vec![], line, temps, kind: StmtKind::Let { local, init } }, Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(give_v) }],
            locals: vec![],
            line,
            defers: vec![],
        };
        Ok(Expr::new(ExprKind::Block(body), boolean(), line))
    }

    fn expr_produce(&mut self, n: N<'a>) -> BResult<Expr> {
        if let Some(p) = n.node.html_expansion.get() {
            return self.expr_produce(N::new(&p.root, &p.toks));
        }
        let line = line_of(n);
        let kids = n.kids();
        let ty = self.node_ty(n);
        // a test body's integer arithmetic with an unproved operator is a checked region with an implied `or fail`
        // (14, 6.4; X-345): the checker names it by its first operator
        let arith_root = (matches!(n.name(), "additiveExpr" | "multiplicativeExpr" | "shiftExpr") && kids.len() > 1)
            || (n.name() == "unaryExpr" && kids.len() == 2 && kids[0].tok().map_or(false, |t| t.text == "-"));
        if arith_root && !self.ty.implied_regions.is_empty() {
            let ops = fortis_types::typer::expr::region_operators(C::N(n));
            if ops.iter().next().map_or(false, |first| self.ty.implied_regions.contains(first)) {
                let r = self.region_sited(C::N(n), line, true)?;
                return Ok(Expr::new(ExprKind::OrFail(bx(r)), ty, line));
            }
        }
        match n.name() {
            "expr" | "exprStmt" | "literal" if kids.len() == 1 => self.propagate(kids[0]),
            "outcomeExpr" => self.outcome(n),
            "coalesceExpr" => {
                if kids.len() == 1 {
                    return self.propagate(kids[0]);
                }
                // the selected operand is the result. A consuming position owns it, so that operand is not
                // also a statement temporary (7.9). The operand that is not selected is still built here and
                // is not evaluated (the VM and native short-circuit).
                let consuming = self.consuming;
                let side = |b: &mut Self, c: C<'a>| -> BResult<Expr> {
                    match c {
                        C::N(n) => b.with_consume(n, consuming),
                        C::T(t) => {
                            let e = b.literal_tok(t, None)?;
                            Ok(if consuming { e } else { b.hold(e) })
                        }
                    }
                };
                let a = side(self, kids[0])?;
                let b = side(self, kids[2])?;
                // a consuming position owns the result, so a fallback that becomes `dynamic I` is boxed like the
                // present value, not lent as a trait-object loan (DQ2, X-894)
                let owned_dynamic = consuming && matches!(strip(&ty), Type::Dynamic(_)) && matches!(strip(&a.ty), Type::Optional(i) if matches!(&**i, Type::Dynamic(_)));
                let b = if owned_dynamic { self.coerce(b, &ty) } else { self.coerce_arg(b, &ty, Mode::Read) };
                Ok(Expr::new(ExprKind::Coalesce(bx(a), bx(b)), ty, line))
            }
            "orExpr" | "andExpr" => {
                if kids.len() == 1 {
                    return self.propagate(kids[0]);
                }
                let mut v = self.expr_c(kids[0])?;
                let mut i = 1;
                while i < kids.len() {
                    let r = self.expr_c(kids[i + 1])?;
                    v = Expr::new(if n.name() == "orExpr" { ExprKind::Or(bx(v), bx(r)) } else { ExprKind::And(bx(v), bx(r)) }, boolean(), line);
                    i += 2;
                }
                Ok(v)
            }
            "asExpr" => {
                if kids.len() == 1 {
                    return self.propagate(kids[0]);
                }
                let mut v = self.expr_c(kids[0])?;
                // Keep the checker's proof facts: the lowered value of a literal or a narrowed place may carry
                // only its storage type, while a proved representation conversion is total (X-552).
                // A table-test row has no recorded expression type: use its lowered field type then (D-507).
                let mut source = kids[0].node().map(|n| self.node_ty(n)).filter(known).unwrap_or_else(|| v.ty.clone());
                let mut i = 1;
                while i < kids.len() {
                    let dst = match kids[i + 1].node() {
                        Some(tr) => self.ty.dc.type_of_ref(tr),
                        None => return err(line, "a conversion without a target type"),
                    };
                    // an `as` the checker proved but keeps the checked conversion (P0, 6.13; X-1402): the validation,
                    // which cannot fail, so the handler that handles it has an outcome
                    let checked = kids[i].tok().map_or(false, |t| self.ty.checked_ops.contains(&(t.line, t.col)));
                    v = self.conversion_as(v, &dst, &source, line, checked)?;
                    v = self.implied_fail(v, kids[i].tok());
                    source = v.ty.clone();
                    i += 2;
                }
                Ok(v)
            }
            "bitOrExpr" | "bitXorExpr" | "bitAndExpr" | "shiftExpr" | "additiveExpr" | "multiplicativeExpr" | "equalityExpr" | "relationalExpr" | "constExpr" => {
                if kids.len() == 1 {
                    return self.propagate(kids[0]);
                }
                let mut v = self.expr_c(kids[0])?;
                let mut i = 1;
                while i < kids.len() {
                    let op = kids[i].tok().map(|t| t.text.clone()).unwrap_or_default();
                    let mut r = self.expr_c(kids[i + 1])?;
                    let bop = BinOp::from_symbol(&op).ok_or_else(|| BuildError { line, message: format!("operator {op}") })?;
                    // an arithmetic newtype's operator is its representation's (6.9, X-1404)
                    if let Some(e) = self.newtype_binary(bop, v.clone(), r.clone(), line)? {
                        v = e;
                        i += 2;
                        continue;
                    }
                    if matches!(bop, BinOp::Eq | BinOp::Ne)
                        && !matches!(v.kind, ExprKind::Const(Const::Null))
                        && !matches!(r.kind, ExprKind::Const(Const::Null)) {
                        let left_depth = optional_depth(&v.ty);
                        let right_depth = optional_depth(&r.ty);
                        if left_depth < right_depth {
                            v = self.coerce_arg(v, &r.ty, Mode::Read);
                        } else if right_depth < left_depth {
                            r = self.coerce_arg(r, &v.ty, Mode::Read);
                        }
                    }
                    // the checker types a constant expression by its first term only: arithmetic falls back to its operands
                    let rt = if bop.is_comparison() {
                        boolean()
                    } else if i + 2 >= kids.len() && known(&value_ty(&ty)) {
                        value_ty(&ty)
                    } else if known(&value_ty(&v.ty)) {
                        value_ty(&v.ty)
                    } else {
                        value_ty(&r.ty)
                    };
                    v = Expr::new(ExprKind::Binary(bop, bx(v), bx(r)), rt, line);
                    i += 2;
                }
                Ok(v)
            }
            "unaryExpr" => {
                if let C::T(op) = kids[0] {
                    let v = self.expr_c(kids[1])?;
                    return Ok(match op.text.as_str() {
                        // a negation the checker did not type (a test row) has the type of its operand
                        "-" => {
                            if let Some((d, _, base)) = self.ty.arith_newtype(&v.ty) {
                                // an arithmetic newtype's negation is its representation's (6.9, X-1404)
                                let nty = strip(&v.ty).clone();
                                let x = Self::newtype_to_base(v, &Type::Named(base.clone()), line);
                                let neg = Expr::new(ExprKind::Unary(UnOp::Neg, bx(x)), Type::Named(base), line);
                                return Ok(Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(neg) }, nty, line));
                            }
                            let nt = if known(&value_ty(&ty)) { value_ty(&ty) } else { value_ty(&v.ty) };
                            Expr::new(ExprKind::Unary(UnOp::Neg, bx(v)), nt, line)
                        }
                        "!" => Expr::new(ExprKind::Unary(UnOp::Not, bx(v)), boolean(), line),
                        "await" => Expr::new(ExprKind::Await(bx(v)), ty, line),
                        o => return err(line, format!("unary {o}")),
                    });
                }
                self.propagate(kids[0])
            }
            "markerExpr" => {
                let e = self.marker(n)?;
                Ok(self.implied_fail(e, fortis_names::reading::call_name_token(n)))
            }
            "postfixExpr" => self.postfix_expr(n),
            "primaryExpr" => self.primary(n),
            "constTerm" => self.const_term(n),
            "literal" => self.literal_tok(n.tokens()[0], Some(ty)),
            "place" => self.place_expr(n, Use::Read),
            "lambda" => self.lambda(n),
            "matchExpr" => {
                let (scrutinee, arms) = self.match_parts(n, true)?;
                let value = Expr::new(ExprKind::Match { scrutinee: bx(scrutinee), arms }, ty.clone(), line);
                Ok(self.coerce(value, &ty))
            }
            "ifExpr" => self.if_expr(n),
            "block" => {
                let b = self.block(n)?;
                Ok(Expr::new(ExprKind::Block(b), ty, line))
            }
            "tupleLit" => {
                let mut es = Vec::new();
                for e in n.child_nodes("expr") {
                    es.push(self.expr_moved(e)?);
                }
                Ok(Expr::new(ExprKind::Tuple(es), ty, line))
            }
            "recordLit" => {
                let keys: Vec<String> = kids.iter().filter(|k| k.is("ident")).map(|k| k.node().unwrap().tokens()[0].text.clone()).collect();
                let keys = if keys.is_empty() { kids.iter().filter_map(|k| k.tok()).filter(|t| matches!(t.kind, Kind::Lower | Kind::Upper | Kind::Kw)).map(|t| t.text.clone()).collect() } else { keys };
                let mut fields = Vec::new();
                for (k, e) in keys.iter().zip(n.child_nodes("expr")) {
                    fields.push((k.clone(), self.expr_moved(e)?));
                }
                // a record the checker did not type (a test row) has the type of its fields
                let ty = if known(&ty) { ty } else { Type::Record(fields.iter().map(|(k, v)| (k.clone(), value_ty(&v.ty))).collect()) };
                Ok(Expr::new(ExprKind::Record(fields), ty, line))
            }
            "rangeExpr" => err(line, "a range outside `for`"),
            other => {
                if kids.len() == 1 {
                    return self.propagate(kids[0]);
                }
                err(line, format!("expression {other}"))
            }
        }
    }

    // ---- outcomes --------------------------------------------------------------------------------------------

    fn outcome(&mut self, n: N<'a>) -> BResult<Expr> {
        let kids = n.kids();
        if kids.len() == 1 {
            return self.propagate(kids[0]);
        }
        let line = line_of(n);
        let ty = self.node_ty(n);
        let words: Vec<String> = kids.iter().filter_map(|k| k.tok()).map(|t| t.text.clone()).collect();
        // a consuming position owns the selected success, so that operand is not also a statement temporary (7.9). An
        // `or recover` or a `catch` gives exactly one of two values: each side is built as owned, and the expression as
        // a whole is a statement temporary where nothing takes it (`hold`; D-413)
        let consuming = self.consuming;
        let one_of_two = words.len() >= 2 && words[0] == "or" && words[1] == "recover" || words.first().map_or(false, |w| w == "catch");
        let owned = |b: &mut Self, c: C<'a>| -> BResult<Expr> {
            match c {
                C::N(node) => b.with_consume(node, consuming || one_of_two),
                C::T(t) => {
                    let e = b.literal_tok(t, None)?;
                    Ok(if consuming || one_of_two { e } else { b.hold(e) })
                }
            }
        };
        // integer arithmetic with checked operators: the left operand is the region's outcome (6.4, X-345)
        let ops = fortis_types::typer::expr::region_operators(kids[0]);
        let v = if !ops.is_empty() && ops.iter().any(|o| self.ty.checked_ops.contains(o) || self.ty.refine_ops.contains_key(o)) { self.region(kids[0], line)? } else { owned(self, kids[0])? };
        if words.len() >= 2 && words[0] == "or" && words[1] == "fail" {
            if kids.len() == 4 {
                let failure = self.expr_moved(kids[3].node().unwrap())?;
                let absent = Expr::new(ExprKind::Fail(bx(failure)), never(), line);
                return Ok(Expr::new(ExprKind::Coalesce(bx(v), bx(absent)), ty, line));
            }
            // Table-test bodies have no recorded node type. Retain the lowered outcome's success type so a
            // following conversion can resolve its pair, including a newtype unwrap (D-507).
            let ty = if known(&ty) { ty } else {
                match strip(&v.ty) {
                    Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && n.args.len() == 1 => n.args[0].clone(),
                    _ => ty,
                }
            };
            return Ok(Expr::new(ExprKind::OrFail(bx(v)), ty, line));
        }
        if words.len() >= 2 && words[0] == "or" && words[1] == "recover" {
            let r = owned(self, *kids.last().unwrap())?;
            return Ok(Expr::new(ExprKind::OrRecover(bx(v), bx(r)), ty, line));
        }
        if words.first().map_or(false, |w| w == "catch") {
            let ident = kids.iter().filter_map(|k| k.tok()).find(|t| t.kind == Kind::Lower).unwrap().text.clone();
            self.fb().push_scope();
            let bind = self.fb().declare(&ident, named("Failure"), false, LocalKind::Binding);
            let handler = self.block(n.child_node("block").unwrap());   // not a lambda's block in the left operand (D-941)
            self.fb().pop_scope();
            let handler = handler?;
            return Ok(Expr::new(ExprKind::Catch { value: bx(v), bind, handler }, ty, line));
        }
        err(line, "outcome expression")
    }

    /// A checked region (6.4, X-345) as an outcome of its result type. Its operands and operators are taken in evaluation
    /// order, each value into a temporary; a checked operator calls the checked intrinsic (`Int.add`, …, `-x` as
    /// `Int.sub(0, x)`) and matches the outcome: a failure is the region's value, a success continues with the rest.
    pub(super) fn region(&mut self, c: C<'a>, line: u32) -> BResult<Expr> {
        self.region_sited(c, line, false)
    }

    /// The type a region's operator computes in: `Decimal` on Decimal operands; the integer type the checker recorded
    /// for it (`Int32` for `a + b` on two `Int32`s; 6.4, X-1377); otherwise `Int`.
    fn region_type(&self, op: &Token, operand: &Type) -> Type {
        if core_name(strip(operand)) == Some("Decimal") {
            return named("Decimal");
        }
        match self.ty.region_types.get(&(op.line, op.col)) {
            Some(n) => named(n),
            // an integer type with no checked family keeps its own type (`Byte`; 6.4, 6.9)
            None => match core_name(strip(operand)) {
                Some(n) if is_int_type(n) => named(n),
                _ => int(),
            },
        }
    }

    /// A checked region; `implied` when it is a test body's region with an implied `or fail` (14): an operator that
    /// fails then fails the test at once, recording its own line and column in the evidence, as the implied `or fail`
    /// of a call records the call's (LANG-14-03; D-1673).
    pub(super) fn region_sited(&mut self, c: C<'a>, line: u32, implied: bool) -> BResult<Expr> {
        let mut steps: Vec<RegionStep> = Vec::new();
        let mut last = self.region_steps(c, &mut steps)?;
        // a region whose value is an arithmetic newtype gives the newtype (6.9, X-1404)
        if let Some(node) = c.node() {
            let nty = strip(&self.node_ty(node)).clone();
            if let Some((d, _, _)) = self.ty.arith_newtype(&nty) {
                let l = last.line;
                last = Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(last) }, nty, l);
            }
        }
        Ok(self.region_of_steps(steps, last, line, implied))
    }

    /// The checked region of a test body's compound assignment `x op= e` (14, 6.4; D-1665): `x` is read, then `e` is
    /// evaluated, then the checked operation runs, as in the expanded `x = x op e`; the result is the region with its
    /// implied `or fail`, the value to store into `x`.
    pub(super) fn compound_region(&mut self, place: Place, pty: &Type, value: Expr, op: &Token, line: u32) -> Expr {
        let ty = self.region_type(op, pty);
        let temp = |b: &mut Self, ty: &Type| b.fb().add_local("arith", ty.clone(), false, LocalKind::Let);
        let old = Expr::new(ExprKind::Place(place, Use::Read), pty.clone(), line);
        // an arithmetic newtype's place and value are its representation's values (6.9, X-1404)
        let newtype = self.ty.arith_newtype(pty);
        let old = if newtype.is_some() { Self::newtype_to_base(old, &ty, line) } else { old };
        let value = if self.ty.arith_newtype(&value.ty).is_some() { Self::newtype_to_base(value, &ty, line) } else { value };
        let old = self.coerce(old, &ty);
        let value = self.coerce(value, &ty);
        let (lo, lv, lr) = (temp(self, &ty), temp(self, &ty), temp(self, &ty));
        let read = |l: LocalId| Expr::new(ExprKind::Place(Place::local(l), Use::Read), ty.clone(), line);
        let site = (op.line as u32, op.col as u32);
        let mut steps = vec![RegionStep::Value(lo, old), RegionStep::Value(lv, value)];
        if self.ty.checked_ops.contains(&(op.line, op.col)) {
            let f = self.fb().add_local("failure", named("Failure"), false, LocalKind::Binding);
            let name = checked_intrinsic(&ty, &op.text[..1]);
            steps.push(RegionStep::Checked(lr, f, name, read(lo), read(lv), tok_line(op), site));
        } else {
            let bop = BinOp::from_symbol(&op.text[..1]).unwrap_or(BinOp::Add);
            steps.push(RegionStep::Value(lr, Expr::new(ExprKind::Binary(bop, bx(read(lo)), bx(read(lv))), ty.clone(), tok_line(op))));
        }
        let mut last = read(lr);
        if let Some(step) = self.refine_step(op, last.clone(), &ty) {
            let (l, s) = step;
            steps.push(s);
            last = read(l);
        }
        let (last, out_ty) = match &newtype {
            Some((d, _, _)) => (Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(last) }, strip(pty).clone(), line), strip(pty).clone()),
            None => (last, ty.clone()),
        };
        let region = self.region_of_steps(steps, last, line, true);
        Expr::new(ExprKind::OrFail(bx(region)), out_ty, line)
    }

    /// The construction an arithmetic newtype's operator is followed by where the checker could not prove it and a
    /// region checks it (6.9, X-1404): `value as N`, a fallible step that fails with `refinement.out_of_range` at this
    /// operator, as `as` fails (6.13). None where the checker recorded no such step.
    fn refine_step(&mut self, op: &Token, value: Expr, ty: &Type) -> Option<(LocalId, RegionStep)> {
        let (lo, hi, _) = self.ty.refine_ops.get(&(op.line, op.col)).cloned()?;
        let l = self.fb().add_local("arith", ty.clone(), false, LocalKind::Let);
        let f = self.fb().add_local("failure", named("Failure"), false, LocalKind::Binding);
        let ln = tok_line(op);
        let check = Expr::new(ExprKind::Validate { value: bx(value), lo, hi, length: false }, named_args("Outcome", vec![ty.clone()]), ln);
        Some((l, RegionStep::Fallible(l, f, check, ln, (op.line as u32, op.col as u32))))
    }

    /// An operand of an arithmetic newtype's operator as its representation's base type (6.9, X-1404): the newtype's
    /// value unwrapped, which every backend reads as the value itself (a newtype has no run-time identity, 9.5).
    pub(super) fn newtype_to_base(e: Expr, base: &Type, line: u32) -> Expr {
        let arg = Arg { param: "value".into(), mode: Mode::Owned, value: e };
        Expr::new(ExprKind::Call { callee: Callee::Intrinsic("as:newtype_unwrap::".into()), args: vec![arg] }, base.clone(), line)
    }

    /// `a op b` where an operand is an arithmetic newtype (6.9, X-1404): the operation on the representation's base
    /// type, a newtype operand unwrapped and a literal typed as the base, its result wrapped as the newtype where the
    /// table gives the newtype (all but `N / N` and the comparisons). None where neither operand is one.
    fn newtype_binary(&mut self, bop: BinOp, a: Expr, b: Expr, line: u32) -> BResult<Option<Expr>> {
        let (la, ra) = (self.ty.arith_newtype(&a.ty), self.ty.arith_newtype(&b.ty));
        let Some((d, _, base)) = la.clone().or_else(|| ra.clone()) else { return Ok(None) };
        let nty = strip(if la.is_some() { &a.ty } else { &b.ty }).clone();
        let base = Type::Named(base);
        let x = if la.is_some() { Self::newtype_to_base(a, &base, line) } else { self.coerce(a, &base) };
        let y = if ra.is_some() { Self::newtype_to_base(b, &base, line) } else { self.coerce(b, &base) };
        if bop.is_comparison() {
            return Ok(Some(Expr::new(ExprKind::Binary(bop, bx(x), bx(y)), boolean(), line)));
        }
        let bin = Expr::new(ExprKind::Binary(bop, bx(x), bx(y)), base, line);
        if bop == BinOp::Div && la.is_some() && ra.is_some() {
            return Ok(Some(bin)); // `N / N` is a plain number (6.9)
        }
        Ok(Some(Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(bin) }, nty, line)))
    }

    /// A region's steps folded into one outcome expression: each value into its temporary, each checked operation
    /// matched, its failure the region's value; `implied` as for `region_sited`.
    fn region_of_steps(&mut self, steps: Vec<RegionStep>, last: Expr, line: u32, implied: bool) -> Expr {
        let value_ty = last.ty.clone();
        let out_ty = named_args("Outcome", vec![last.ty.clone()]);
        let mut cur = Expr::new(ExprKind::Success(bx(last)), out_ty.clone(), line);
        for step in steps.into_iter().rev() {
            match step {
                RegionStep::Value(l, e) => {
                    let ln = e.line;
                    let stmts = vec![Stmt { source: vec![], line: ln, temps: vec![], kind: StmtKind::Let { local: l, init: e } }, Stmt { source: vec![], line: ln, temps: vec![], kind: StmtKind::Give(cur) }];
                    cur = Expr::new(ExprKind::Block(Block { stmts, locals: vec![l], line: ln, defers: vec![] }), out_ty.clone(), ln);
                }
                RegionStep::Checked(..) | RegionStep::Fallible(..) => {
                    let (l, f, call, ln, site) = match step {
                        RegionStep::Checked(l, f, name, a, b, ln, site) => {
                            let (pa, pb) = if name.ends_with(".shiftLeft") || name.ends_with(".shiftRight") { ("a", "bits") } else { ("a", "b") };
                            // the operation's own type: `Int32.add` gives an `Outcome[Int32]` (X-1377)
                            let call_ty = named_args("Outcome", vec![named(name.split('.').next().unwrap_or("Int"))]);
                            let args = vec![Arg { param: pa.into(), mode: Mode::Read, value: a }, Arg { param: pb.into(), mode: Mode::Read, value: b }];
                            (l, f, Expr::new(ExprKind::Call { callee: Callee::Intrinsic(name), args }, call_ty, ln), ln, site)
                        }
                        RegionStep::Fallible(l, f, e, ln, site) => (l, f, e, ln, site),
                        RegionStep::Value(..) => unreachable!(),
                    };
                    let mut failed = Expr::new(
                        ExprKind::Call { callee: Callee::Intrinsic("Outcome.failure".into()), args: vec![Arg { param: "f".into(), mode: Mode::Owned, value: Expr::new(ExprKind::Place(Place::local(f), Use::Move), named("Failure"), ln) }] },
                        out_ty.clone(),
                        ln,
                    );
                    if implied {
                        // the failure leaves here, at this operator's site; the success wrapper only types the arm
                        let leave = Expr { test_fail_site: Some(site), ..Expr::new(ExprKind::OrFail(bx(failed)), value_ty.clone(), ln) };
                        failed = Expr::new(ExprKind::Success(bx(leave)), out_ty.clone(), ln);
                    }
                    let arms = vec![
                        Arm { coverage_site: None, pattern: Pattern::Success(Box::new(Pattern::Bind(l))), guard: None, locals: vec![l], body: ArmBody::Expr(cur) },
                        Arm { coverage_site: None, pattern: Pattern::Failure(Box::new(Pattern::Bind(f))), guard: None, locals: vec![f], body: ArmBody::Expr(failed) },
                    ];
                    cur = Expr::new(ExprKind::Match { scrutinee: bx(call), arms }, out_ty.clone(), ln);
                }
            }
        }
        cur
    }

    /// The steps of a checked region, in evaluation order; returns the expression reading the region's value.
    fn region_steps(&mut self, c: C<'a>, steps: &mut Vec<RegionStep>) -> BResult<Expr> {
        let n = match c {
            C::N(n) => n,
            C::T(t) => return self.literal_tok(t, None),
        };
        let kids = n.kids();
        let line = line_of(n);
        let temp = |b: &mut Self, ty: &Type| b.fb().add_local("arith", ty.clone(), false, LocalKind::Let);
        match n.name() {
            "additiveExpr" | "multiplicativeExpr" | "shiftExpr" if kids.len() > 1 => {
                let mut v = self.region_steps(kids[0], steps)?;
                let mut i = 1;
                while i < kids.len() {
                    let op = kids[i].tok().unwrap().clone();
                    let r = self.region_steps(kids[i + 1], steps)?;
                    let ty = self.region_type(&op, &v.ty);
                    let (a, r) = (self.coerce(v, &ty), self.coerce(r, &ty));
                    let l = temp(self, &ty);
                    if self.ty.checked_ops.contains(&(op.line, op.col)) {
                        let f = self.fb().add_local("failure", named("Failure"), false, LocalKind::Binding);
                        steps.push(RegionStep::Checked(l, f, checked_intrinsic(&ty, &op.text), a, r, tok_line(&op), (op.line as u32, op.col as u32)));
                    } else {
                        let bop = BinOp::from_symbol(&op.text).ok_or_else(|| BuildError { line, message: format!("operator {}", op.text) })?;
                        steps.push(RegionStep::Value(l, Expr::new(ExprKind::Binary(bop, bx(a), bx(r)), ty.clone(), tok_line(&op))));
                    }
                    v = Expr::new(ExprKind::Place(Place::local(l), Use::Read), ty.clone(), tok_line(&op));
                    // an arithmetic newtype's construction, checked here when the checker could not prove it (6.9, X-1404)
                    if let Some((lr, step)) = self.refine_step(&op, v.clone(), &ty) {
                        steps.push(step);
                        v = Expr::new(ExprKind::Place(Place::local(lr), Use::Read), ty.clone(), tok_line(&op));
                    }
                    i += 2;
                }
                Ok(v)
            }
            "unaryExpr" if kids.len() == 2 && kids[0].tok().map_or(false, |t| t.text == "-") => {
                let op = kids[0].tok().unwrap().clone();
                let x = self.region_steps(kids[1], steps)?;
                let ty = self.region_type(&op, &x.ty);
                let x = self.coerce(x, &ty);
                let l = temp(self, &ty);
                if self.ty.checked_ops.contains(&(op.line, op.col)) {
                    let f = self.fb().add_local("failure", named("Failure"), false, LocalKind::Binding);
                    let zero = Expr::new(ExprKind::Const(Const::Int(0)), ty.clone(), tok_line(&op));
                    steps.push(RegionStep::Checked(l, f, checked_intrinsic(&ty, "-"), zero, x, tok_line(&op), (op.line as u32, op.col as u32)));
                } else {
                    steps.push(RegionStep::Value(l, Expr::new(ExprKind::Unary(UnOp::Neg, bx(x)), ty.clone(), tok_line(&op))));
                }
                let v = Expr::new(ExprKind::Place(Place::local(l), Use::Read), ty.clone(), tok_line(&op));
                if let Some((lr, step)) = self.refine_step(&op, v.clone(), &ty) {
                    steps.push(step);
                    return Ok(Expr::new(ExprKind::Place(Place::local(lr), Use::Read), ty.clone(), tok_line(&op)));
                }
                Ok(v)
            }
            "primaryExpr" if kids.len() == 3 && kids[0].tok().map_or(false, |t| t.text == "(") => self.region_steps(kids[1], steps),
            _ if kids.len() == 1 && kids[0].node().map_or(false, |k| matches!(n.name(), "expr" | "outcomeExpr" | "coalesceExpr" | "orExpr" | "andExpr" | "bitOrExpr" | "bitXorExpr" | "bitAndExpr" | "equalityExpr" | "relationalExpr" | "shiftExpr" | "additiveExpr" | "multiplicativeExpr" | "asExpr" | "unaryExpr" | "postfixExpr") && k.name() != "") => {
                self.region_steps(kids[0], steps)
            }
            _ => {
                // an operand: evaluated once, in order, into a temporary (a literal needs none)
                let e = self.expr(n)?;
                if matches!(e.kind, ExprKind::Const(_)) {
                    return Ok(e);
                }
                // an arithmetic newtype's operand is its representation's value (6.9, X-1404)
                let e = match self.ty.arith_newtype(&e.ty) {
                    Some((_, _, base)) => Self::newtype_to_base(e, &Type::Named(base), line),
                    None => e,
                };
                // the operand's own integer type, which the region's operators share (6.4, X-1377)
                let ty = match core_name(strip(&e.ty)) {
                    Some("Decimal") => named("Decimal"),
                    Some(n) if fortis_types::types::has_families(n) => named(n),
                    _ => int(),
                };
                let e = self.coerce(e, &ty);
                let l = temp(self, &ty);
                steps.push(RegionStep::Value(l, e));
                Ok(Expr::new(ExprKind::Place(Place::local(l), Use::Read), ty, line))
            }
        }
    }

    // ---- names and places -----------------------------------------------------------------------------------

    /// Resolve a name to a local of the current function, capturing it from enclosing functions when the current
    /// function is a lambda without a capture list (by reference: the local moves to a shared cell).
    pub fn resolve(&mut self, name: &str, line: u32) -> Option<LocalId> {
        // A constant aspect argument has no local scope (X-763). Its
        // declaration name is resolved by the ordinary global lookup.
        if self.no_locals { return None; }
        let d = self.fbs.len().checked_sub(1)?;
        self.resolve_at(d, name, line)
    }

    fn resolve_at(&mut self, d: usize, name: &str, line: u32) -> Option<LocalId> {
        if let Some(l) = self.fbs[d].lookup(name) {
            return Some(l);
        }
        let explicit = match &self.fbs[d].lambda {
            Some(l) => l.explicit,
            None => return None,
        };
        if explicit || d == 0 {
            return None;
        }
        let outer = self.resolve_at(d - 1, name, line)?;
        let (ty, mutable) = {
            let od = &mut self.fbs[d - 1].locals[outer as usize];
            od.boxed = true;
            (od.ty.clone(), od.mutable)
        };
        let fb = &mut self.fbs[d];
        let cl = fb.add_local(name, ty.clone(), mutable, LocalKind::Capture);
        fb.locals[cl as usize].boxed = true;
        fb.captures.push(CaptureDef { local: cl, name: name.to_string(), mode: CaptureMode::Implicit });
        fb.capture_values.push(Expr::new(ExprKind::Place(Place::local(outer), Use::Alias), ty, line));
        fb.scopes[0].push((name.to_string(), cl));
        Some(cl)
    }

    pub fn local_ty(&self, l: LocalId) -> Type {
        self.fbs.last().unwrap().locals[l as usize].ty.clone()
    }

    /// The type of a member of a value of type `t`: a field, a variant payload field, a tuple item.
    pub fn member_ty(&mut self, t: &Type, member: &str) -> Type {
        let s = value_ty(t);
        if let Type::Tuple(ts) = &s {
            if let Ok(i) = member.parse::<usize>() {
                return ts.get(i).cloned().unwrap_or_else(|| unknown("tuple"));
            }
        }
        if let Type::Record(fs) = &s {
            return fs.iter().find(|(n, _)| n == member).map(|(_, t)| t.clone()).unwrap_or_else(|| unknown("record"));
        }
        if let Some(d) = self.ty.decl_of(&s) {
            if let Some((ft, _, _)) = d.fields.get(member) {
                let mut m = BTreeMap::new();
                if let Type::Named(nt) = &s {
                    for (p, a) in d.type_params.iter().zip(nt.args.iter()) {
                        m.insert(p.clone(), a.clone());
                    }
                }
                return self.ty.subst(ft, &m);
            }
            if let Some(p) = d.payload.get(member) {
                return p.clone();
            }
            // a newtype of a class has its representation's fields (D-1141)
            if d.kind == "type" {
                if let Some(repr) = d.alias.clone() {
                    let mut m = BTreeMap::new();
                    if let Type::Named(nt) = &s {
                        for (p, a) in d.type_params.iter().zip(nt.args.iter()) {
                            m.insert(p.clone(), a.clone());
                        }
                    }
                    let repr = self.ty.subst(&repr, &m);
                    return self.member_ty(&repr, member);
                }
            }
        }
        unknown("member")
    }

    /// A `place` node: its root local and projections, and the place's type.
    pub fn place_of(&mut self, pl: N<'a>) -> BResult<(Place, Type)> {
        let ts = pl.tokens();
        let line = tok_line(ts[0]);
        let root = &ts[0].text;
        let local = self.resolve(root, line).ok_or_else(|| BuildError { line, message: format!("`{root}` is not a local") })?;
        let mut ty = self.local_ty(local);
        let mut proj = Vec::new();
        let mut i = 1;
        while i < ts.len() {
            let t = ts[i];
            if t.text == "." {
                let m = ts[i + 1];
                if m.kind == Kind::Int {
                    let k: u32 = m.text.parse().unwrap_or(0);
                    ty = self.member_ty(&ty, &m.text);
                    proj.push(Proj::Tuple(k));
                } else {
                    ty = self.member_ty(&ty, &m.text);
                    proj.push(Proj::Field(m.text.clone()));
                }
                i += 2;
            } else if t.text == "[" && ts.get(i + 1).is_some_and(|x| x.kind == Kind::Lower) {
                // an element at a variable index, which the checkers proved: the index is the binding's value where the
                // place is read (7.2; D-2545, X-1380)
                let ix = self.resolve(&ts[i + 1].text, tok_line(ts[i + 1])).ok_or_else(|| BuildError { line, message: format!("`{}` is not a local", ts[i + 1].text) })?;
                ty = match value_ty(&ty) {
                    Type::Named(n) if !n.args.is_empty() => n.args[0].clone(),
                    _ => unknown("index"),
                };
                proj.push(Proj::IndexLocal(ix));
                i += 3;
            } else if t.text == "[" {
                let k: u32 = ts[i + 1].text.replace('_', "").parse().unwrap_or(0);
                // K4 (D-1593): a tuple's element marked as a place (`copy t[0]`) is its `.0`, not an index
                let tuple = matches!(value_ty(&ty), Type::Tuple(_));
                ty = match value_ty(&ty) {
                    Type::Named(n) if !n.args.is_empty() => n.args[0].clone(),
                    Type::Tuple(ts2) => ts2.get(k as usize).cloned().unwrap_or_else(|| unknown("")),
                    _ => unknown("index"),
                };
                proj.push(if tuple { Proj::Tuple(k) } else { Proj::Index(k) });
                i += 3;
            } else {
                i += 1;
            }
        }
        Ok((Place { local, proj }, ty))
    }

    pub fn place_expr(&mut self, pl: N<'a>, u: Use) -> BResult<Expr> {
        let line = line_of(pl);
        let ts = pl.tokens();
        // a field path a closure captured by copy or move, read whole (`move h.n` in its body; D-3169)
        if ts.len() > 1 && self.resolve(&ts[0].text, line).is_none() {
            let path: Vec<String> = ts.iter().map(|t| t.text.clone()).filter(|t| !matches!(t.as_str(), "." | "[" | "]")).collect();
            if let Some(l) = self.fb().lookup(&path.join(".")) {
                let lty = self.fb().locals[l as usize].ty.clone();
                return Ok(Expr::new(ExprKind::Place(Place::local(l), u), lty, line));
            }
        }
        if ts.len() == 1 && self.resolve(&ts[0].text, line).is_none() {
            let hint = self.node_ty(pl);
            return self.name_value(ts[0], line, Some(&hint));
        }
        if self.resolve(&ts[0].text, line).is_none() && ts[0].text != "self" {
            return self.const_place(pl, line);
        }
        let (p, ty) = self.place_of(pl)?;
        Ok(Expr::new(ExprKind::Place(p, u), ty, line))
    }

    /// A place rooted in a module constant (`copy h.items`, `copy boxes.h`): each read of a constant is its own value
    /// (`Global`), and the place's fields and elements are read from it (7.2, 9.3; X-1333).
    fn const_place(&mut self, pl: N<'a>, line: u32) -> BResult<Expr> {
        let ts = pl.tokens();
        let (d, mut i) = if self.ty.aliases.contains_key(&ts[0].text) && ts.len() > 2 {
            (self.ty.dc.table.get(&format!("{}.{}", ts[0].text, ts[2].text)).cloned(), 3)
        } else {
            (self.ty.dc.table.get(&ts[0].text).cloned(), 1)
        };
        let d = match d {
            Some(d) if d.kind == "const" => d,
            _ => return err(line, format!("`{}` is not a local", ts[0].text)),
        };
        let ty = self.const_use_ty(&d, None);
        let mut cur = Expr::new(ExprKind::Global(self.qualified(&self.ir_mod(&d), d.name.rsplit('.').next().unwrap_or(&d.name))), ty, line);
        while i < ts.len() {
            let t = ts[i];
            if t.text == "." && i + 1 < ts.len() {
                let m = ts[i + 1];
                let mty = self.member_ty(&cur.ty, &m.text);
                cur = if m.kind == Kind::Int {
                    Expr::new(ExprKind::TupleField(bx(cur), m.text.parse().unwrap_or(0)), mty, line)
                } else {
                    Expr::new(ExprKind::Field(bx(cur), m.text.clone()), mty, line)
                };
                i += 2;
            } else if t.text == "[" && i + 1 < ts.len() {
                let k: u32 = ts[i + 1].text.replace('_', "").parse().unwrap_or(0);
                cur = match value_ty(&cur.ty) {
                    Type::Tuple(items) => {
                        let ety = items.get(k as usize).cloned().unwrap_or_else(|| unknown(""));
                        Expr::new(ExprKind::TupleField(bx(cur), k), ety, line)
                    }
                    other => {
                        let ety = match &other { Type::Named(n) if !n.args.is_empty() => n.args[0].clone(), _ => unknown("index") };
                        Expr::new(ExprKind::Index(bx(cur), bx(Expr::new(ExprKind::Const(Const::Int(k as i128)), int(), line))), ety, line)
                    }
                };
                i += 3;
            } else {
                i += 1;
            }
        }
        Ok(cur)
    }

    /// The type of a constant at a use: the initialiser's type when the constant is unannotated (D-54.4), else the
    /// declared type, else the type the checker recorded at this use.
    fn const_use_ty(&self, d: &DeclRef<'a>, hint: Option<&Type>) -> Type {
        self.ty
            .inferred_const(&d.module, &d.name)
            .filter(known)
            .or_else(|| d.alias.clone().filter(known))
            .or_else(|| hint.cloned().filter(known))
            .or_else(|| d.alias.clone())
            .unwrap_or_else(|| unknown("const"))
    }

    /// A name that is not a local: a module constant or a function used as a value.
    fn name_value(&mut self, t: &Token, line: u32, hint: Option<&Type>) -> BResult<Expr> {
        let name = &t.text;
        if let Some(d) = self.ty.dc.table.get(name).cloned() {
            match d.kind.as_str() {
                "const" => {
                    let ty = self.const_use_ty(&d, hint);
                    return Ok(Expr::new(ExprKind::Global(self.qualified(&self.ir_mod(&d), &d.name)), ty, line));
                }
                "func" => {
                    let sig = d.sig.clone().unwrap();
                    let fty = Type::Fn { deferred: Default::default(), failures: None, capture_origins: Vec::new(), params: sig.params.iter().map(|p| p.1.clone()).collect(), ret: Box::new(sig.ret.clone()), kind: "fn".into(), modifiers: sig.modifiers.clone(), origin: String::new(), dynamic: false, identity: String::new(), param_modes: sig.params.iter().map(|p| p.2.trim_start_matches('.').to_string()).collect() };
                    let fty = hint.map(value_ty).filter(|t| matches!(t, Type::Fn { .. })).unwrap_or(fty);
                    return match self.free_function(&d) {
                        Some(_) if !sig.type_params.is_empty() => self.declaration_as_function(&d, &d.name, &sig, &fty, t, line, &[]),
                        Some(f) => Ok(Expr::new(ExprKind::FuncRef(f), fty, line)),
                        None => self.declaration_as_function(&d, &d.name, &sig, &fty, t, line, &[]),
                    };
                }
                _ => {}
            }
        }
        err(line, format!("`{name}` is not a local, a constant or a function"))
    }

    // ---- primaries -------------------------------------------------------------------------------------------

    fn primary(&mut self, n: N<'a>) -> BResult<Expr> {
        let kids = n.kids();
        let line = line_of(n);
        let ty = self.node_ty(n);
        match kids[0] {
            C::T(first) => {
                if first.text == "self" {
                    let l = self.resolve("self", line).ok_or_else(|| BuildError { line, message: "`self` outside a method".into() })?;
                    let t = self.local_ty(l);
                    return Ok(Expr::new(ExprKind::Place(Place::local(l), Use::Read), t, line));
                }
                if first.kind == Kind::Lower {
                    if let Some(l) = self.resolve(&first.text, line) {
                        // the checker's type here carries its flow facts (a null check narrows `T?` to `T`)
                        let t = if known(&ty) { ty.clone() } else { self.local_ty(l) };
                        return Ok(Expr::new(ExprKind::Place(Place::local(l), Use::Read), t, line));
                    }
                    return self.name_value(first, line, Some(&ty));
                }
                match first.text.as_str() {
                    "null" => Ok(Expr::new(ExprKind::Const(Const::Null), ty, line)),
                    "present" => {
                        // `present(v)` forwards `v`. A consuming position owns that value (7.9).
                        let v = self.with_consume(n.child_node("expr").unwrap(), self.consuming)?;
                        let v = if let Type::Optional(inner) = strip(&ty) { self.coerce(v, inner) } else { v };
                        Ok(Expr::new(ExprKind::Present(bx(v)), ty, line))
                    }
                    "fail" => {
                        let v = self.expr_moved(n.child_node("expr").unwrap())?;
                        Ok(Expr::new(ExprKind::Fail(bx(v)), never(), line))
                    }
                    "(" => self.propagate(C::N(n.child_node("expr").unwrap())),
                    _ => self.literal_tok(first, Some(ty)),
                }
            }
            C::N(f) => match f.name() {
                "literal" => self.literal_tok(f.tokens()[0], Some(ty)),
                "typeRef" => {
                    let member = kids[1..].iter().find_map(|k| match k {
                        C::N(m) if m.name() == "memberName" => Some(m.tokens()[0].clone()),
                        C::T(t) if t.kind == Kind::Upper => Some((*t).clone()),
                        _ => None,
                    });
                    let called = kids.iter().any(|k| k.text_is("("));
                    self.type_ref(f, member, n.child_node("argList"), called, ty, line)
                }
                // a record, a tuple, a match or an if in a consuming position is owned by that position (7.9).
                // Forcing `expr` here held it as a statement temporary as well as binding it.
                _ => self.with_consume(f, self.consuming),
            },
        }
    }

    fn const_term(&mut self, n: N<'a>) -> BResult<Expr> {
        let kids = n.kids();
        let line = line_of(n);
        let ty = self.node_ty(n);
        match kids[0] {
            C::T(t) if t.text == "-" => {
                let v = self.expr_c(kids[1])?;
                let vt = v.ty.clone();
                Ok(Expr::new(ExprKind::Unary(UnOp::Neg, bx(v)), value_ty(&vt), line))
            }
            C::T(t) if t.text == "(" && n.child_nodes("constExpr").len() > 1 => {
                // a tuple of constants (5.1; X-1415), built as a tuple literal is
                let mut es = Vec::new();
                for e in n.child_nodes("constExpr") {
                    es.push(self.expr_moved(e)?);
                }
                Ok(Expr::new(ExprKind::Tuple(es), ty, line))
            }
            C::T(t) if t.text == "(" => self.propagate(kids[1]),
            C::T(t) if t.text == "null" => Ok(Expr::new(ExprKind::Const(Const::Null), ty, line)),
            C::T(t) if t.text == "{" => {
                let keys: Vec<String> = kids.iter().filter(|k| k.is("ident")).map(|k| k.node().unwrap().tokens()[0].text.clone()).collect();
                let mut fields = Vec::new();
                for (k, e) in keys.iter().zip(n.child_nodes("constExpr")) {
                    fields.push((k.clone(), self.expr_moved(e)?));
                }
                Ok(Expr::new(ExprKind::Record(fields), ty, line))
            }
            C::T(t) if t.kind == Kind::Lower => {
                let path: Vec<String> = n.tokens().iter().filter(|x| x.text != ".").map(|x| x.text.clone()).collect();
                if path.len() == 1 {
                    if let Some(l) = self.resolve(&path[0], line) {
                        let lt = self.local_ty(l);
                        return Ok(Expr::new(ExprKind::Place(Place::local(l), Use::Read), lt, line));
                    }
                    return self.name_value(t, line, Some(&ty));
                }
                let q = path.join(".");
                if let Some(d) = self.ty.dc.table.get(&q).cloned() {
                    if d.kind == "const" {
                        let cty = self.const_use_ty(&d, Some(&ty));
                        return Ok(Expr::new(ExprKind::Global(self.qualified(&self.ir_mod(&d), d.name.rsplit('.').next().unwrap())), cty, line));
                    }
                }
                err(line, format!("constant `{q}`"))
            }
            C::T(t) => self.literal_tok(t, Some(ty)),
            C::N(f) => match f.name() {
                "literal" => self.literal_tok(f.tokens()[0], Some(ty)),
                "typeRef" => {
                    let member = kids[1..].iter().find_map(|k| match k {
                        C::N(m) if m.name() == "memberName" => Some(m.tokens()[0].clone()),
                        C::T(t) if t.kind == Kind::Upper => Some((*t).clone()),
                        _ => None,
                    });
                    let called = kids.iter().any(|k| k.text_is("("));
                    self.type_ref(f, member, n.child_node("constArgList").or_else(|| n.child_node("argList")), called, ty, line)
                }
                _ => self.with_consume(f, self.consuming),
            },
        }
    }

    /// `Type`, `Type.member`, `Type(args)`, `Type.member(args)`, `alias.Type...`, `Int<0..9>.validate(x)`.
    fn type_ref(&mut self, tr: N<'a>, member: Option<Token>, al: Option<N<'a>>, called: bool, ty: Type, line: u32) -> BResult<Expr> {
        let t = self.ty.dc.receiver_type(tr);
        let mut d = self.ty.decl_of(&t);
        let rts = tr.direct_tokens();
        if rts.first().map(|tk| tk.kind) == Some(Kind::Lower) && rts.len() > 2 {
            // `alias.Type` is the declaration the alias reaches, not a program type of the same bare name (D-142).
            // A core type and a single-file type share the empty identity, so bare lookup cannot tell them apart.
            if let Some(dq) = self.ty.dc.table.get(&format!("{}.{}", rts[0].text, rts[2].text)).cloned() {
                if dq.kind != "unknown" {
                    d = Some(dq);
                }
            }
        }
        let tname = tr.tokens().into_iter().find(|x| x.kind == Kind::Upper).map(|x| x.text.clone()).unwrap_or_default();
        // The checked result identifies a bare variant, even if its spelling also names a type (D-251).
        if member.is_none() {
            let result = match &ty { Type::Fn { ret, .. } if !called => ret.as_ref(), _ => &ty };
            if let Some(ed) = self.ty.decl_of(result) {
                if ed.kind == "enum" && ed.variants.contains(&tname) {
                    if matches!(&ty, Type::Fn { .. }) && !called {
                        return self.variant_as_function(&ed, &tname, &ty, tr.tokens()[0], line);
                    }
                    let fields = self.variant_fields(&ed, &tname, al)?;
                    let ir = self.enum_ir_name(&ed);
                    return Ok(Expr::new(ExprKind::Variant { ty: ir.clone(), variant: tname, fields }, self.rename_shadow(&ty, &ir), line));
                }
            }
        }
        let d = match d {
            Some(d) => d,
            None => return err(line, format!("type `{tname}` has no declaration")),
        };
        if let Some(m) = &member {
            let json_decoder = m.text == "fromJson" && self.ty.applies_json(&d, "JsonDeserialised");
            if (m.text == "fromText" || m.text == "fromBytes" || json_decoder) && called {
                // `T.fromText(s)`: decoded by the referenced type, with its arguments and refinement (6.10)
                let arg = al.and_then(|a| arg_nodes(a).into_iter().next()).and_then(|a| a.child_node("expr").or_else(|| a.child_node("constExpr")));
                let v = match arg {
                    Some(e) => self.expr(e)?,
                    None => return err(line, format!("`{}.{}` without an argument", d.name, m.text)),
                };
                let op = CodecOp::of(&m.text).unwrap();
                return Ok(Expr::new(ExprKind::Codec { op, target: t.clone(), arg: bx(v) }, ty, line));
            }
            if m.text == "validate" && called {
                let arg = al.and_then(|a| arg_nodes(a).into_iter().next()).and_then(|a| a.child_node("expr").or_else(|| a.child_node("constExpr")));
                let v = match arg {
                    Some(e) => self.expr(e)?,
                    None => return err(line, "`validate` without an argument"),
                };
                let refined = match (&t, d.kind.as_str()) {
                    (Type::Refined { .. }, _) => Some(t.clone()),
                    (_, "type") => d.alias.clone(),
                    _ => None,
                };
                let v = if d.kind == "type" {
                    if self.ty.legacy_conversions.get(&(m.line, m.col)).map_or(false, |c| c.kind == "validate-copy") {
                        let arg = Arg { param: "value".into(), mode: Mode::Read, value: v.clone() };
                        let copy_ty = match &d.alias {
                            Some(Type::Refined { base, .. }) => base.as_type(),
                            Some(t) => t.clone(),
                            None => value_ty(&v.ty),
                        };
                        Expr::new(ExprKind::Call { callee: Callee::Intrinsic("as:newtype_copy::".into()), args: vec![arg] }, copy_ty, line)
                    } else {
                        self.take_owned(v)
                    }
                } else { v };
                if let Some(Type::Refined { base, lo, hi, .. }) = &refined {
                    let length = base.name != "Int" && !is_int_type(&base.name);
                    return Ok(Expr::new(ExprKind::Validate { value: bx(v), lo: *lo, hi: *hi, length }, ty, line));
                }
                if d.kind == "type" {
                    return Ok(Expr::new(ExprKind::Success(bx(v)), ty, line));
                }
            }
        }
        let member = match member {
            None => {
                // `Void` is the unit type's only value (`recover Void`)
                if !called && d.type_identity().is_empty() && d.name == "Void" {
                    return Ok(Expr::void(line));
                }
                if !called {
                    return err(line, format!("type `{}` used as a value", d.name));
                }
                return match d.kind.as_str() {
                    "class" => {
                        let value = self.construct(&d, al, ty, line)?;
                        if d.name == "Html" && d.module == "fortis.web.ssr" && d.type_identity().is_empty()
                            && tr.tokens().iter().all(|t| fortis_syntax::blocks::privileged(t, "fortis.web.ssr", "Html", "")) {
                            if let ExprKind::Construct { fields, .. } = value.kind {
                                if fields.len() == 1 && fields[0].0 == "content" {
                                    return Ok(self.html_construct(fields.into_iter().next().unwrap().1, value.ty, line));
                                }
                                return err(line, "generated Html constructor has unexpected fields");
                            }
                            return err(line, "generated Html constructor is not a direct construction");
                        }
                        if d.module == "fortis.data" && super::BLOCK_CLASSES.contains(&d.name.as_str()) && d.type_identity().is_empty()
                            && tr.tokens().iter().all(|t| fortis_syntax::blocks::privileged(t, "fortis.data", &d.name, "")) {
                            if let ExprKind::Construct { ty: class, fields } = value.kind {
                                return Ok(self.data_construct(class, fields, value.ty, line));
                            }
                            return err(line, "a generated block value is not a direct construction");
                        }
                        Ok(value)
                    },
                    "type" => {
                        let a = al.and_then(|a| arg_nodes(a).into_iter().next()).and_then(|a| a.child_node("expr").or_else(|| a.child_node("constExpr")));
                        let v = match a {
                            Some(e) => self.expr(e)?,
                            None => return err(line, "a newtype without its value"),
                        };
                        // a literal takes the representation's type: `Small(15)` over `Int32` is an `Int32` 15 (D-2640)
                        let v = match &d.alias {
                            Some(rep) if int_literal_expr(&v) && int_bounds(strip(rep)).is_some() => self.coerce(v, rep),
                            _ => v,
                        };
                        Ok(Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(v) }, ty, line))
                    }
                    "error" => {
                        // Kit signature modules have no linked Fortis body module. Their declared errors still
                        // need a type definition when ordinary generated code constructs one (data.BadRow).
                        let error_name = self.tname(&d.name, &d.type_identity());
                        if super::is_kit_module(&d.module) && !self.prog.types.iter().any(|t|t.name==error_name) {
                            self.type_def(&d)?;
                        }
                        let mut fields = Vec::new();
                        let payload: Vec<String> = d.payload.keys().cloned().collect();
                        let args = al.map(arg_nodes).unwrap_or_default();
                        let labels = arg_labels(&args, false);
                        for (i, a) in args.into_iter().enumerate() {
                            let name = labels[i].clone().unwrap_or_else(|| payload.get(i).cloned().unwrap_or_default());
                            let want = d.payload.get(&name).cloned().unwrap_or_else(|| unknown(""));
                            let v = self.expr(a.child_node("expr").or_else(|| a.child_node("constExpr")).unwrap())?;
                            fields.push((name, self.coerce(v, &want)));
                        }
                        Ok(Expr::new(ExprKind::MakeFailure { ty: self.tname(&d.name, &d.type_identity()), fields }, ty, line))
                    }
                    k => err(line, format!("call of {k} `{}`", d.name)),
                };
            }
            Some(m) => m,
        };
        let m = member.text.clone();
        if d.kind == "enum" && d.variants.contains(&m) {
            // an uncalled variant whose type is a function is the constructor (LR 9.7; D-54.5): a zero-capture
            // function the VM and native can call. A call, or a use as the enum value, stays a variant.
            if !called {
                if let Type::Fn { .. } = &ty {
                    return self.variant_as_function(&d, &m, &ty, &member, line);
                }
            }
            let fields = self.variant_fields(&d, &m, al)?;
            // a variant of a generic enum takes its type arguments from the type reference (`Level[Int].Low`)
            let vty = if known(&ty) { ty } else { t.clone() };
            // a standard enum the program also declares is `Name@module`, not the program's enum (D-142)
            let ir = self.enum_ir_name(&d);
            let vty = self.rename_shadow(&vty, &ir);
            return Ok(Expr::new(ExprKind::Variant { ty: ir, variant: m, fields }, vty, line));
        }
        if m == "from" && called && !d.methods.contains(&m) {
            let legacy: Vec<_> = self.ty.dc.all_conversions(&d).into_iter().filter(|c| c.legacy).collect();
            if !legacy.is_empty() {
                let args = al.map(arg_nodes).unwrap_or_default();
                if let Some(arg) = args.first() {
                    let value = self.expr(arg.child_node("expr").or_else(|| arg.child_node("constExpr")).unwrap())?;
                    let source = value.ty.clone();
                    return self.conversion(value, &t, &source, line);
                }
            }
        }
        if let Some(sig) = d.methods.get(&m).cloned() {
            if !called {
                return match self.member_function(&d, &m, &sig) {
                    Some(_) if !d.type_params.is_empty() => self.declaration_as_function(&d, &m, &sig, &ty, &member, line, &match &t { Type::Named(n) => n.args.clone(), _ => vec![] }),
                    Some(f) => Ok(Expr::new(ExprKind::FuncRef(f), ty, line)),
                    // an associated intrinsic kept as a value (D-142): a closure the native lowering can call
                    None if sig.receiver.is_none() => self.declaration_as_function(&d, &m, &sig, &ty, &member, line, &match &t { Type::Named(n) => n.args.clone(), _ => vec![] }),
                    None => Ok(Expr::new(ExprKind::FuncRef(format!("intrinsic:{}.{m}", d.name)), ty, line)),
                };
            }
            let mut subst: BTreeMap<String, Type> = BTreeMap::new();
            subst.insert("Self".into(), named_of_decl(&d, vec![]));
            if let Type::Named(tn) = &t {
                for (p, a) in d.type_params.iter().zip(tn.args.iter()) {
                    subst.insert(p.clone(), a.clone());
                }
            }
            // `List.of(a, b)` where a `List[dynamic I]` is expected: the type arguments the call was given (so each
            // argument converts to the element type, D-148)
            if let Type::Named(cn) = strip(&ty) {
                if cn.name == d.name && cn.package == d.type_identity() && cn.args.len() == d.type_params.len() {
                    for (p, a) in d.type_params.iter().zip(cn.args.iter()) {
                        if known(a) {
                            subst.entry(p.clone()).or_insert_with(|| a.clone());
                        }
                    }
                }
            }
            // the associated function's own type arguments, as the expected result fixed them (6.10; D-921, D-947)
            for (p, a) in self.call_subst(&sig, &ty) {
                subst.entry(p).or_insert(a);
            }
            let mut args = self.call_args(&sig, al, &subst, line)?;
            let callee = match self.member_function(&d, &m, &sig) {
                Some(f) => Callee::Func(f),
                None if d.module == "fortis.data" || d.module == "fortis.data.sqlite" || d.module == "fortis.data.postgres" || matches!(d.module.as_str(), "fortis.web.ssr" | "fortis.web.forms" | "fortis.security.sessions" | "fortis.security.issuers" | "fortis.security.testing" | "fortis.security.openid") || d.module == "fortis.http.server" && d.name == "LocalPath" || d.module == "fortis.http.client" && d.name == "FormPart" || d.module == "fortis.http.server" && d.name == "Download" || d.module == "fortis.mail" => Callee::Intrinsic(format!("{}.{m}", d.name)),
                None if super::is_kit_module(&d.module) => Callee::Intrinsic(format!("kit:{}:{}", d.module, d.name)),
                None => Callee::Intrinsic(format!("{}.{m}", d.name)),
            };
            if d.type_identity().is_empty() && (d.name == "Array" && m == "filled" || matches!(d.name.as_str(), "FixedList" | "FixedMap") && m == "default") {
                // the size of `Array[T, N].filled(v)` comes from the type (6.7)
                let n = written_capacity(&t).or_else(|| written_capacity(&ty));
                let n = n.ok_or_else(|| BuildError { line, message: "Array.filled without a size in its type".into() })?;
                args.push(Arg { param: "#size".into(), mode: Mode::Read, value: Expr::new(ExprKind::Const(Const::Int(n)), int(), line) });
            }
            let owner_args = if let Type::Named(n) = &t { n.args.clone() } else { vec![] };
            return self.ordered_call(callee, args, &sig.params, owner_args, ty, line);
        }
        if d.constants.get(&m).is_some() {
            return Ok(Expr::new(ExprKind::Global(self.qualified(&self.ir_mod(&d), &format!("{}.{m}", d.name))), ty, line));
        }
        // `T.default()` of a class deriving Default: every field at its default (9.2). Uncalled, it is that
        // function's value (X-516; D-170.2): a zero-capture function that builds the value when it is called.
        if m == "default" && d.kind == "class" && d.derives.iter().any(|(n, _)| n == "Default") {
            return if called {
                self.construct(&d, None, ty, line)
            } else {
                self.default_as_function(&d, &ty, &member, line)
            };
        }
        err(line, format!("`{}.{m}`", d.name))
    }

    /// `Enum.Variant` used as a function value (LR 9.7): a pure function of the payload fields that returns the variant.
    fn variant_as_function(&mut self, d: &DeclRef<'a>, vname: &str, ty: &Type, at: &Token, line: u32) -> BResult<Expr> {
        let payload = d.variants.get(vname).cloned().unwrap_or_default();
        let (params, ret) = match ty {
            Type::Fn { params, ret, .. } => (params.clone(), (**ret).clone()),
            _ => return err(line, format!("`{}.{vname}` is not a function", d.name)),
        };
        // the constructor's result is the standard enum, even when the program declares the same bare name (D-142)
        let ir = self.enum_ir_name(d);
        let ret = self.rename_shadow(&ret, &ir);
        let label = self.synthetic_label(format!("variant {}.{vname}@{}:{}", d.name, at.line, at.col));
        let mut fb = Fb::new(&label, &self.ir_module, ret.clone(), false);
        // an explicit, empty capture list: the constructor closes over nothing
        fb.lambda = Some(LambdaCtx { kind: "fn".into(), explicit: true });
        let mut fields = Vec::new();
        let mut copies = false;
        for (i, (fname, raw)) in payload.iter().enumerate() {
            let ft = params.get(i).cloned().unwrap_or_else(|| raw.clone());
            let l = fb.add_local(fname, ft.clone(), false, LocalKind::Param);
            fb.params.push(Param { local: l, name: fname.clone(), mode: Mode::Read, default: None });
            fb.bind(fname, l);
            // a non-trivial payload is copied in: the parameter of `fn(String)` is a read loan (`&str`), and the
            // variant field wants the value (LR 9.7). A trivial payload is read, so an `Int` constructor copies nothing.
            // The copy allocates, so the constructor's summary says `alloc` (C1.copy).
            let use_of = if self.ty.dc.is_trivial(&ft) { Use::Read } else { copies = true; Use::Copy };
            fields.push((fname.clone(), Expr::new(ExprKind::Place(Place::local(l), use_of), ft, line)));
        }
        let vexpr = Expr::new(ExprKind::Variant { ty: ir.clone(), variant: vname.to_string(), fields }, ret, line);
        let body = Block { stmts: vec![Stmt::new(line, StmtKind::Return(Some(vexpr)))], locals: vec![], line, defers: vec![] };
        let name = fb.name.clone();
        let effects = if copies { Effects { effects: vec![("alloc".into(), "proved".into())], ..Effects::default() } } else { Effects::default() };
        self.prog.functions.push(fb.finish(line, Some(body), vec!["pure".into()], effects, None, Some(ClosureDef { kind: "fn".into(), captures: vec![] })));
        Ok(Expr::new(ExprKind::Closure { func: name, captures: vec![] }, self.rename_fn_ret(ty, &ir), line))
    }

    /// An intrinsic or specialised associated function used as a value: a zero-capture wrapper preserves
    /// its checked signature, adapting a generic call's parameter convention inside the body.
    fn declaration_as_function(&mut self, d: &DeclRef<'a>, m: &str, sig: &Sig<'a>, ty: &Type, at: &Token, line: u32, owner_args: &[Type]) -> BResult<Expr> {
        let intrinsic = if d.kind == "func" { d.name.clone() } else { format!("{}.{m}", d.name) };
        let fallback = Expr::new(ExprKind::FuncRef(format!("intrinsic:{intrinsic}")), ty.clone(), line);
        let (mut params, ret) = match ty {
            Type::Fn { params, ret, .. } => (params.clone(), (**ret).clone()),
            _ => return Ok(fallback),
        };
        if params.len() != sig.params.len() {
            return Ok(fallback);
        }
        if d.type_identity().is_empty() && (d.name == "Array" && m == "filled" || matches!(d.name.as_str(), "FixedList" | "FixedMap") && m == "default") {
            if let Type::Named(tn) = strip(&ret) {
                let subst = d.type_params.iter().cloned().zip(tn.args.iter().cloned()).collect();
                params = params.iter().map(|t| self.ty.subst(t, &subst)).collect();
            }
        }
        // the closure's Rust types are the core method's, even when the program declares the same names
        let ret = mark_standard(&ret, &d.module);
        // The adapter forwards the callee's outcome unchanged. An async adapter awaits the callee
        // within its own future, so neither modifier adds a second public result wrapper (LR 8.1).
        let ret = if sig.has_mod("try") { named_args("Outcome", vec![ret]) } else { ret };
        let mut modifiers = vec!["pure".into()];
        if sig.has_mod("async") { modifiers.push("async".into()); }
        let label = self.synthetic_label(format!("intrinsic {}.{m}@{}:{}", d.name, at.line, at.col));
        let mut fb = Fb::new(&label, &self.ir_module, ret.clone(), false);
        fb.lambda = Some(LambdaCtx { kind: "fn".into(), explicit: true });
        let mut args = Vec::new();
        for (i, (pname, pty, pmode)) in sig.params.iter().enumerate() {
            let ft = mark_standard(&params.get(i).cloned().unwrap_or_else(|| pty.clone()), &d.module);
            let l = fb.add_local(pname, ft.clone(), false, LocalKind::Param);
            let mode = Self::param_mode(pmode);
            let usage = match mode { Mode::Owned => Use::Move, Mode::Editable => Use::Editable, _ => Use::Read };
            fb.params.push(Param { local: l, name: pname.clone(), mode, default: None });
            fb.bind(pname, l);
            args.push(Arg { param: pname.clone(), mode, value: Expr::new(ExprKind::Place(Place::local(l), usage), ft, line) });
        }
        let function = if d.kind == "func" { self.free_function(d) } else { self.member_function(d, m, sig) };
        let callee = if let Some(f) = function {
            Callee::Func(f)
        } else if d.module == "fortis.data" || d.module == "fortis.data.sqlite" || d.module == "fortis.data.postgres" || matches!(d.module.as_str(), "fortis.web.ssr" | "fortis.web.forms" | "fortis.security.sessions" | "fortis.security.issuers" | "fortis.security.testing" | "fortis.security.openid") || d.module == "fortis.http.server" && d.name == "LocalPath" || d.module == "fortis.http.client" && d.name == "FormPart" || d.module == "fortis.http.server" && d.name == "Download" || d.module == "fortis.mail" {
            Callee::Intrinsic(if d.kind == "func" { format!("fortis.data.{}", d.name) } else { intrinsic })
        } else if d.module == "fortis.numeric.math" {
            Callee::Intrinsic(intrinsic)
        } else if super::is_kit_module(&d.module) {
            Callee::Intrinsic(format!("kit:{}:{}", d.module, d.name))
        } else {
            Callee::Intrinsic(intrinsic)
        };
        if d.type_identity().is_empty() && (d.name == "Array" && m == "filled" || matches!(d.name.as_str(), "FixedList" | "FixedMap") && m == "default") {
            let n = written_capacity(&ret).ok_or_else(|| BuildError { line, message: "Array.filled function without a resolved size".into() })?;
            args.push(Arg { param: "#size".into(), mode: Mode::Read, value: Expr::new(ExprKind::Const(Const::Int(n)), int(), line) });
        }
        let call_ty = if sig.has_mod("async") { named_args("Future", vec![ret.clone()]) } else { ret.clone() };
        let mut call = Expr::new(ExprKind::Call { callee, args }, call_ty, line);
        call.owner_args = owner_args.to_vec();
        let call = if sig.has_mod("async") { Expr::new(ExprKind::Await(bx(call)), ret, line) } else { call };
        let body = Block { stmts: vec![Stmt::new(line, StmtKind::Return(Some(call)))], locals: vec![], line, defers: vec![] };
        let name = fb.name.clone();
        // the wrapper's summary is its callee's: a free function's under its own label, and the wrapper is `pure`
        // only when that summary is (a generic async function bound to a value suspends and may do I/O; D-1555)
        let effects = self.effects_of(&if d.kind == "func" { format!("function {}", d.name) } else { format!("method {}.{}", d.name, m) });
        if ["io", "mutate", "nondet", "block", "suspend"].iter().any(|e| effects.has(e)) {
            modifiers.retain(|x| x != "pure");
        }
        self.prog.functions.push(fb.finish(line, Some(body), modifiers, effects, None, Some(ClosureDef { kind: "fn".into(), captures: vec![] })));
        Ok(Expr::new(ExprKind::Closure { func: name, captures: vec![] }, ty.clone(), line))
    }

    /// `Name.default` of a class deriving Default, kept as a value (X-516; D-170.2): a zero-capture function whose
    /// body builds the default value, so the VM and native call it rather than leaving `Name.default` unbuilt.
    fn default_as_function(&mut self, d: &DeclRef<'a>, ty: &Type, at: &Token, line: u32) -> BResult<Expr> {
        let ret = match ty {
            Type::Fn { ret, .. } if known(ret) => (**ret).clone(),
            _ => named_of_decl(d, vec![]),
        };
        let label = self.synthetic_label(format!("default {}@{}:{}", d.name, at.line, at.col));
        let mut fb = Fb::new(&label, &self.ir_module, ret.clone(), false);
        // an explicit, empty capture list: the constructor closes over nothing
        fb.lambda = Some(LambdaCtx { kind: "fn".into(), explicit: true });
        self.fbs.push(fb);
        let value = self.construct(d, None, ret.clone(), line);
        let fb = self.fbs.pop().unwrap();
        let value = value?;
        let body = Block { stmts: vec![Stmt::new(line, StmtKind::Return(Some(value)))], locals: vec![], line, defers: vec![] };
        // building a non-trivial class value allocates; the closure's summary says so (C1.copy)
        let effects = if self.ty.dc.is_trivial(&fortis_types::types::named(&d.name)) {
            Effects::default()
        } else {
            Effects { effects: vec![("alloc".into(), "proved".into())], ..Effects::default() }
        };
        let name = fb.name.clone();
        self.prog.functions.push(fb.finish(line, Some(body), vec!["pure".into()], effects, None, Some(ClosureDef { kind: "fn".into(), captures: vec![] })));
        Ok(Expr::new(ExprKind::Closure { func: name, captures: vec![] }, ty.clone(), line))
    }

    fn variant_fields(&mut self, d: &DeclRef<'a>, vname: &str, al: Option<N<'a>>) -> BResult<Vec<(String, Expr)>> {
        let payload = d.variants.get(vname).cloned().unwrap_or_default();
        let mut out = Vec::new();
        let args = al.map(arg_nodes).unwrap_or_default();
        let labels = arg_labels(&args, false);
        for (i, a) in args.into_iter().enumerate() {
            let name = labels[i].clone().unwrap_or_else(|| payload.get(i).map(|p| p.0.clone()).unwrap_or_default());
            let want = payload.iter().find(|p| p.0 == name).map(|p| p.1.clone()).unwrap_or_else(|| unknown(""));
            let e = a.child_node("expr").or_else(|| a.child_node("constExpr")).unwrap();
            let v = self.expr_moved(e)?;
            out.push((name, self.coerce(v, &want)));
        }
        Ok(out)
    }

    /// A class value: the arguments in source order, then a spread's remaining fields, then defaults (9.2).
    fn construct(&mut self, d: &DeclRef<'a>, al: Option<N<'a>>, ty: Type, line: u32) -> BResult<Expr> {
        let ty = if known(&ty) { ty } else { named_of_decl(d, vec![]) };
        let subst = self.ty.recv_subst(&ty, d);
        let names: Vec<String> = d.fields.keys().cloned().collect();
        let mut given: Vec<(String, Expr)> = Vec::new();
        let mut spread: Option<Expr> = None;
        let mut spread_move = false;
        let mut pos = 0usize;
        let cargs = al.map(arg_nodes).unwrap_or_default();
        let labels = arg_labels(&cargs, true);
        for (ai, a) in cargs.into_iter().enumerate() {
            let at = a.direct_tokens();
            if at.first().map_or(false, |t| t.text == "...") {
                let marker = at.get(1).map(|t| t.text.clone()).unwrap_or_default();
                let pl = a.child_node("place").unwrap();
                spread_move = marker == "move";
                spread = Some(self.place_expr(pl, if spread_move { Use::Move } else { Use::Copy })?);
                continue;
            }
            let name = if let Some(l) = &labels[ai] {
                l.clone()
            } else {
                let n = names.get(pos).cloned().unwrap_or_default();
                pos += 1;
                n
            };
            let want = d.fields.get(&name).map(|f| self.ty.subst(&f.0, &subst)).unwrap_or_else(|| unknown(""));
            let e = a.child_node("expr").or_else(|| a.child_node("constExpr")).unwrap();
            let v = self.expr_moved(e)?;
            given.push((name, self.coerce(v, &want)));
        }
        if let Some(sp) = spread {
            // the spread value is bound once and each field it supplies is moved out of it; like the interpreter, the
            // emptied shell is not destroyed, so the temporary belongs to no block
            let tmp = self.fb().add_local("spread", sp.ty.clone(), false, LocalKind::Temp);
            let st = sp.ty.clone();
            let mut fields = given;
            for f in &names {
                if fields.iter().any(|(n, _)| n == f) {
                    continue;
                }
                let ft = self.member_ty(&st, f);
                if known(&ft) {
                    fields.push((f.clone(), Expr::new(ExprKind::Place(Place::local(tmp).field(f), Use::Move), ft, line)));
                } else if let Some(ce) = self.class_default(d, f) {
                    // a field the spread source lacks takes its default (9.2)
                    let want = self.ty.subst(&d.fields.get(f).unwrap().0, &subst);
                    let v = self.default_value(ce, &want, false)?;
                    fields.push((f.clone(), self.coerce(v, &want)));
                }
            }
            // a `Header` from a spread is the value its constructor makes, as one built by its fields is
            // (D-2376, D-3011)
            let c = if d.module == "fortis.http.client" && d.name == "Header" {
                self.kit_header(fields, ty.clone(), line)
            } else {
                Expr::new(ExprKind::Construct { ty: self.tname(&d.name, &d.type_identity()), fields }, ty.clone(), line)
            };
            // `...move p` consumes the whole source: the fields the target lacks are dropped at the spread, in the
            // source's declaration order, before the new value exists (9.2, 7.9). `...copy` leaves the source.
            let mut stmts = vec![Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Let { local: tmp, init: sp } }];
            if spread_move {
                // a class source, in declaration order, or a record source, in written order (9.2). A record
                // has no declaration, so `decl_of` does not see it.
                let absent: Vec<String> = if let Some(sd) = self.ty.decl_of(&st) {
                    sd.fields.keys().filter(|f| !names.iter().any(|n| n == *f)).cloned().collect()
                } else if let Type::Record(fs) = strip(&st) {
                    fs.iter().map(|(f, _)| f.clone()).filter(|f| !names.iter().any(|n| n == f)).collect()
                } else {
                    Vec::new()
                };
                for f in absent {
                    stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Drop(Place::local(tmp).field(&f)) });
                }
            }
            stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(c) });
            let body = Block { stmts, locals: vec![], line, defers: vec![] };
            return Ok(Expr::new(ExprKind::Block(body), ty, line));
        }
        let mut fields = given;
        // `Name.default()` of a class deriving Default (no argument list): a field without an initialiser takes its
        // type's default (6.10, X-345)
        let derived = al.is_none() && d.derives.iter().any(|(n, _)| n == "Default");
        if derived {
            self.enter_default(d, line)?;
        }
        let mut done: BResult<()> = Ok(());
        for f in &names {
            if !fields.iter().any(|(n, _)| n == f) {
                let ce = self.class_default(d, f);
                let ft = self.ty.subst(&d.fields.get(f).unwrap().0, &subst);
                let v = match ce {
                    Some(ce) => self.default_value(ce, &ft, false).map(|v| self.coerce(v, &ft)),
                    None if derived => self.type_default(&ft, line),
                    None => err(line, format!("{}: field `{f}` not given", d.name)),
                };
                match v {
                    Ok(v) => fields.push((f.clone(), v)),
                    Err(e) => {
                        done = Err(e);
                        break;
                    }
                }
            }
        }
        if derived {
            self.defaulting.pop();
        }
        done?;
        if d.module == "fortis.http.client" && d.name == "Header" {
            return Ok(self.kit_header(fields, ty, line));
        }
        Ok(Expr::new(ExprKind::Construct { ty: self.tname(&d.name, &d.type_identity()), fields }, ty, line))
    }

    /// The HTTP client kit's `Header` is the runtime's own value on the VM and natively, which its one constructor makes
    /// (`Header.of`, the intrinsic `kit:fortis.http.client:Header`). Built by its fields, it is that call: the fields are
    /// evaluated in the order they are written, then moved into it as `name` and `value`, so natively the value takes
    /// the two strings and allocates nothing more, as a class built from moved values does (D-2376, D-3088).
    fn kit_header(&mut self, fields: Vec<(String, Expr)>, ty: Type, line: u32) -> Expr {
        let mut stmts = Vec::new();
        let mut held = Vec::new();
        for (name, value) in fields {
            let field_ty = value.ty.clone();
            let local = self.fb().add_local(&format!("header {name}"), field_ty.clone(), false, LocalKind::Temp);
            stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Let { local, init: value } });
            held.push((name, local, field_ty));
        }
        let args = ["name", "value"]
            .iter()
            .filter_map(|p| held.iter().find(|(n, _, _)| n == p))
            .map(|(n, local, t)| Arg { param: n.clone(), mode: Mode::Owned, value: Expr::new(ExprKind::Place(Place::local(*local), Use::Move), t.clone(), line) })
            .collect();
        let call = Expr::new(ExprKind::Call { callee: Callee::Intrinsic("kit:fortis.http.client:Header".into()), args }, ty.clone(), line);
        stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(call) });
        // the fields' values are the block's own, destroyed when it ends, as a constructor's arguments would be
        let locals = held.iter().map(|(_, local, _)| *local).collect();
        Expr::new(ExprKind::Block(Block { stmts, locals, line, defers: vec![] }), ty, line)
    }

    /// Starts building the derived default of a class or newtype `d`. One already being built is a cycle, which the
    /// checkers reject (E-TYP-090; D-335, D-336): the build stops with an error naming it, never a stack overflow.
    fn enter_default(&mut self, d: &DeclRef<'a>, line: u32) -> BResult<()> {
        let key = (d.module.clone(), d.name.clone());
        if let Some(i) = self.defaulting.iter().position(|(k, _)| *k == key) {
            let mut cycle: Vec<String> = self.defaulting[i..].iter().map(|(_, n)| n.clone()).collect();
            cycle.push(d.name.clone());
            return err(line, format!("the default of {} contains itself ({}), which the checker rejects (E-TYP-090)", d.name, cycle.join(" -> ")));
        }
        self.defaulting.push((key, d.name.clone()));
        Ok(())
    }

    /// The value of a type's `Default` (6.10): `false`, `0`, `0.0`, `0s`, empty text, bytes and collections, `null` for an
    /// optional, `default()` of a class that derives it or of a class or enum that implements it, and a newtype's
    /// representation's default, at any depth; the checker has proved the type has one (E-TYP-090; D-242).
    fn type_default(&mut self, ft: &Type, line: u32) -> BResult<Expr> {
        const INTS: &[&str] = &["Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64", "Byte"];
        // a declaration other than the prelude's is itself, whatever its name (a user's `class Array`)
        if let Some(d) = self.ty.decl_of(ft).filter(|d| !(d.module == "fortis.prelude" && d.type_identity().is_empty())) {
            // a newtype's value is its representation (6.9), so its default is the representation's, wrapped as `Name(v)`
            if d.kind == "type" {
                if let Some(repr) = d.alias.clone() {
                    self.enter_default(&d, line)?;
                    let v = self.type_default(&repr, line);
                    self.defaulting.pop();
                    return Ok(Expr::new(ExprKind::Wrap { ty: self.tname(&d.name, &d.type_identity()), value: bx(v?) }, ft.clone(), line));
                }
            }
            if d.kind == "class" && d.derives.iter().any(|(n, _)| n == "Default") {
                return self.construct(&d, None, ft.clone(), line);
            }
            // a class or an enum that implements Default itself: its `default()`
            if matches!(d.kind.as_str(), "class" | "enum") && d.implements.iter().any(|i| i.interface_key() == "Default") {
                if let Some(sig) = d.methods.get("default").cloned().filter(|s| s.receiver.is_none()) {
                    let mut subst: BTreeMap<String, Type> = BTreeMap::new();
                    subst.insert("Self".into(), named_of_decl(&d, vec![]));
                    if let Type::Named(tn) = strip(ft) {
                        for (p, a) in d.type_params.iter().zip(tn.args.iter()) {
                            subst.insert(p.clone(), a.clone());
                        }
                    }
                    let args = self.call_args(&sig, None, &subst, line)?;
                    let callee = match self.member_function(&d, "default", &sig) {
                        Some(f) => Callee::Func(f),
                        None => Callee::Intrinsic(format!("{}.default", d.name)),
                    };
                    return Ok(Expr::new(ExprKind::Call { callee, args }, ft.clone(), line));
                }
            }
        }
        let konst = |k: Const| Ok(Expr::new(ExprKind::Const(k), ft.clone(), line));
        let name = match ft {
            Type::Optional(_) => return konst(Const::Null),
            Type::Refined { base, .. } => base.name.clone(),
            Type::Named(n) => n.name.clone(),
            _ => return err(line, format!("a field of type {} has no default", ft.show())),
        };
        match name.as_str() {
            "Bool" => konst(Const::Bool(false)),
            n if INTS.contains(&n) => konst(Const::Int(0)),
            "Float" => konst(Const::Float(0f64.to_bits())),
            "Float32" => konst(Const::Float32(0f32.to_bits())),
            "Duration" => konst(Const::Duration(0)),
            "String" => {
                let v = Expr::new(ExprKind::Const(Const::Str(String::new())), string(), line);
                Ok(self.coerce(v, ft))
            }
            "Bytes" => konst(Const::Bytes(Vec::new())),
            "List" | "Map" | "Set" | "OrderedMap" => Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(format!("{name}.default")), args: vec![] }, ft.clone(), line)),
            // empty, at the capacity the field's type names, as `FixedList.default()` takes it (6.7, X-1178; D-1653)
            "FixedList" | "FixedMap" => {
                let Some(n) = written_capacity(ft) else { return err(line, format!("a field of type {} has no capacity", ft.show())) };
                let size = Arg { param: "#size".into(), mode: Mode::Read, value: Expr::new(ExprKind::Const(Const::Int(n)), int(), line) };
                Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(format!("{name}.default")), args: vec![size] }, ft.clone(), line))
            }
            _ => match self.ty.decl_of(ft) {
                Some(cd) if cd.kind == "class" && cd.derives.iter().any(|(n, _)| n == "Default") => self.construct(&cd, None, ft.clone(), line),
                _ => err(line, format!("a field of type {} has no default", ft.show())),
            },
        }
    }

    fn class_default(&self, d: &DeclRef<'a>, fname: &str) -> Option<N<'a>> {
        let node = d.node?;
        for m in node.kids().into_iter().filter_map(|c| c.node()) {
            if let Some(fd) = m.find("fieldDecl") {
                if fd.direct_tokens().first().map_or(false, |t| t.text == fname) {
                    return fd.child_node("constExpr");
                }
            }
        }
        None
    }

    // ---- calls -----------------------------------------------------------------------------------------------

    fn param_mode(m: &str) -> Mode {
        match m.trim_start_matches("...") {
            "editable" => Mode::Editable,
            "owned" => Mode::Owned,
            _ => Mode::Read,
        }
    }

    /// The type arguments the checker fixed for a call of a generic function, read back from the call's type
    /// against the declared result (a `try` function's call is its `Outcome`). The expected result may fix them
    /// before the arguments are typed (6.10), so `deep[T](x: T?) (T?)?` stored in a `((Int?)?)?` takes `T = Int?`
    /// and its `Int?` argument is injected into `(Int?)?`, as the checker typed it (6.8; D-921). A type parameter
    /// the result does not fix stays free, and its argument is taken as it is.
    pub fn call_subst(&self, sig: &Sig<'a>, ty: &Type) -> BTreeMap<String, Type> {
        let mut m = BTreeMap::new();
        if sig.type_params.is_empty() || !known(ty) {
            return m;
        }
        let result = match strip(ty) {
            Type::Named(n) if sig.has_mod("try") && n.package.is_empty() && n.name == "Outcome" && n.args.len() == 1 => n.args[0].clone(),
            _ if sig.has_mod("try") => return m,
            t => t.clone(),
        };
        self.ty.unify(&sig.ret, &result, &mut m);
        m.retain(|k, v| sig.type_params.contains(k) && known(v) && !matches!(strip(v), Type::TypeParam(p) if p == k));
        m
    }

    /// The arguments of a call in source order, each naming its parameter, then the defaults of omitted ones.
    pub fn call_args(&mut self, sig: &Sig<'a>, al: Option<N<'a>>, subst: &BTreeMap<String, Type>, line: u32) -> BResult<Vec<Arg>> {
        let params = sig.params.clone();
        let mut out: Vec<Arg> = Vec::new();
        let args = al.map(arg_nodes).unwrap_or_default();
        let labels = arg_labels(&args, false);
        for (i, a) in args.iter().enumerate() {
            let at = a.direct_tokens();
            if at.first().map_or(false, |t| t.text == "...") {
                return err(line, "a spread argument outside a constructor");
            }
            let e = a.child_node("expr").or_else(|| a.child_node("constExpr")).unwrap();
            let p = if let Some(l) = &labels[i] {
                params.iter().find(|p| &p.0 == l).cloned()
            } else if !params.is_empty() && params.last().unwrap().2.starts_with("...") && i + 1 >= params.len() {
                params.last().cloned()
            } else {
                params.get(i).cloned()
            };
            let (pname, pty, pmode) = match p {
                Some(p) => p,
                None => return err(line, "an argument without a parameter"),
            };
            let want = self.ty.subst(&pty, subst);
            let mode = Self::param_mode(&pmode);
            let v = if mode == Mode::Owned { self.expr_moved(e)? } else { self.expr(e)? };
            out.push(Arg { param: pname, mode, value: self.coerce_arg(v, &want, mode) });
        }
        // omitted parameters take their defaults, evaluated after the given arguments
        let defaults = self.sig_defaults(sig);
        for (pname, pty, pmode) in &params {
            if pmode.starts_with("...") || out.iter().any(|a| &a.param == pname) {
                continue;
            }
            if let Some(ce) = defaults.iter().find(|(n, _)| n == pname).map(|(_, c)| *c) {
                let want = self.ty.subst(pty, subst);
                let mode = Self::param_mode(pmode);
                // the default names the declaring module's declarations, wherever the call is (D-859)
                let v = self.default_value(ce, &want, mode == Mode::Owned)?;
                out.push(Arg { param: pname.clone(), mode, value: self.coerce_arg(v, &want, mode) });
            }
        }
        Ok(out)
    }

    /// A call of `callee` with `args` as `call_args` gives them: in source order, each naming its parameter (a
    /// receiver first, as `self` or as `params[0]`). A function binds them by name on the interpreter and the VM; an
    /// intrinsic, and natively a function too, takes them in `params`' declaration order. So a call that names its
    /// arguments in another order passes an intrinsic its arguments reordered; and where that order would change
    /// the order in which arguments with an effect are evaluated, those are first bound, in source order, to locals
    /// of a block whose value is the call (5.8; D-1122). A function's arguments keep their order, bound the same way
    /// when they must be. An argument whose binding could be seen (an exclusive loan, a statement temporary, a read
    /// argument of a call that makes a future, or one that is not trivial and whose destruction is observable or that
    /// the result may borrow) is never moved into a local: such a call of a function is left as it was (a launched
    /// call keeps source order itself, D-31), and of an intrinsic is refused.
    pub(super) fn ordered_call(&mut self, callee: Callee, args: Vec<Arg>, params: &[(String, Type, String)], owner_args: Vec<Type>, ty: Type, line: u32) -> BResult<Expr> {
        let intrinsic = matches!(callee, Callee::Intrinsic(_));
        let index = |a: &Arg| -> usize {
            if a.param == "self" {
                0
            } else {
                params.iter().position(|p| p.0 == a.param).map_or(usize::MAX, |i| i + 1)
            }
        };
        let call = |callee: Callee, args: Vec<Arg>| {
            let mut c = Expr::new(ExprKind::Call { callee, args }, ty.clone(), line);
            c.owner_args = owner_args.clone();
            c
        };
        let order: Vec<usize> = args.iter().map(index).collect();
        if order.windows(2).all(|w| w[0] <= w[1]) {
            return Ok(call(callee, args));
        }
        let inert = |e: &Expr| matches!(e.kind, ExprKind::Const(_) | ExprKind::Place(_, Use::Read | Use::Alias | Use::Editable));
        let effects: Vec<usize> = args.iter().filter(|a| !inert(&a.value)).map(index).collect();
        let by_declaration = |args: Vec<Arg>| -> Vec<Arg> {
            let mut keyed: Vec<(usize, Arg)> = args.into_iter().map(|a| (index(&a), a)).collect();
            keyed.sort_by_key(|(k, _)| *k);
            keyed.into_iter().map(|(_, a)| a).collect()
        };
        if effects.windows(2).all(|w| w[0] <= w[1]) {
            return Ok(call(callee.clone(), if intrinsic { by_declaration(args) } else { args }));
        }
        // a future borrows its read arguments until it runs, after the block (a launch takes them itself, D-31)
        let future = matches!(strip(&ty), Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Future" | "Task"));
        let lends = self.ty.holds_loan(&ty);
        let unbindable = args.iter().any(|a| {
            !inert(&a.value)
                && (a.mode == Mode::Editable
                    || matches!(a.value.kind, ExprKind::Temp { .. })
                    || (a.mode == Mode::Read && future)
                    || (a.mode == Mode::Read && !self.ty.dc.is_trivial(&a.value.ty) && (lends || self.ty.dc.has_drop(&a.value.ty))))
        });
        if unbindable {
            if intrinsic {
                return err(line, "named arguments out of their parameters' order, whose evaluation cannot keep source order here: bind them to locals first (D-1122)");
            }
            return Ok(call(callee, args));
        }
        let mut stmts = Vec::new();
        let mut locals = Vec::new();
        let mut bound = Vec::new();
        for a in args {
            if inert(&a.value) {
                bound.push(a);
                continue;
            }
            let (vt, vline) = (a.value.ty.clone(), a.value.line);
            let n = self.fb().locals.len();
            let local = self.fb().add_local(&format!("__arg{n}"), vt.clone(), false, LocalKind::Temp);
            stmts.push(Stmt { source: vec![], line: vline, temps: vec![], kind: StmtKind::Let { local, init: a.value } });
            locals.push(local);
            let usage = if a.mode == Mode::Owned { Use::Move } else { Use::Read };
            bound.push(Arg { param: a.param, mode: a.mode, value: Expr::new(ExprKind::Place(Place::local(local), usage), vt, vline) });
        }
        let bound = if intrinsic { by_declaration(bound) } else { bound };
        stmts.push(Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(call(callee, bound)) });
        Ok(Expr::new(ExprKind::Block(Block { stmts, locals, line, defers: vec![] }), ty.clone(), line))
    }

    fn sig_defaults(&self, sig: &Sig<'a>) -> Vec<(String, N<'a>)> {
        let mut out = Vec::new();
        if let Some(head) = sig.node {
            if let Some(pl) = head.find("paramList") {
                for p in pl.child_nodes("param") {
                    if let (Some(pn), Some(ce)) = (p.direct_tokens().first(), p.child_node("constExpr")) {
                        out.push((pn.text.clone(), ce));
                    }
                }
            }
        }
        out
    }

    /// The signature of `m` on a receiver of type `s`, the declaration that provides it, and the function that
    /// implements it when that is not the declaration's own member (a mixin's). An `implement` block's methods are
    /// reached through its interface only, as both checkers require.
    fn find_method(&self, s: &Type, m: &str) -> Option<(DeclRef<'a>, Sig<'a>, Option<String>)> {
        let d = self.ty.decl_of(s).or_else(|| self.shadowed_decl(s))?;
        if let Some(sig) = d.methods.get(m) {
            return Some((d.clone(), sig.clone(), None));
        }
        for mx in &d.mixins {
            if let Some(md) = self.decl_of_named(mx) {
                if let Some(sig) = md.methods.get(m) {
                    let f = self.qualified(&self.ir_mod(&d), &format!("method {}.{m}", d.name));
                    return Some((d.clone(), sig.clone(), Some(f)));
                }
            }
        }
        for i in &d.implements {
            if let Some(id) = self.decl_of_named(i) {
                if let Some(sig) = id.methods.get(m) {
                    return Some((d.clone(), sig.clone(), None));
                }
            }
        }
        // a derived interface's method, or a core type's, that the declaration does not provide a body for: the
        // backends run `equals` of a derived or core Equatable type and `compare` of a derived or core Comparable
        // type from the declaration order (X-516; D-54.1, D-84, D-85), and `display` of a derived or core
        // Displayable type writes the text interpolation shows into the builder (6.10; D-930). The callee is the
        // intrinsic they answer.
        let derived = match m {
            "equals" => Some("Equatable"),
            "compare" => Some("Comparable"),
            "display" => Some("Displayable"),
            _ => None,
        };
        if let Some(iface) = derived {
            // a core container of Displayable items and a newtype whose representation is Displayable display as
            // interpolation shows them, as the checker's rule says (6.10, X-511; D-930)
            let provides = d.derives.iter().any(|(n, _)| n == iface)
                || (fortis_types::decls::is_standard(&d.module) && fortis_types::decls::builtin_implements(&d.name, iface))
                || (iface == "Displayable" && (d.kind == "type" || fortis_types::decls::is_standard(&d.module)) && self.ty.dc.implements(s, iface));
            if provides {
                if let Some(id) = self.ty.dc.interface_decl(iface) {
                    if let Some(sig) = id.methods.get(m) {
                        return Some((d.clone(), sig.clone(), None));
                    }
                }
            }
        }
        // an owner type offers its view's methods (String: StringView, List: ListView, Bytes: BytesView)
        if !d.type_identity().is_empty() { return None; }
        let view = match d.name.as_str() {
            "String" => "StringView",
            "List" => "ListView",
            "Bytes" => "BytesView",
            _ => return None,
        };
        let vd = self.ty.dc.decl_by_module(view, "fortis.prelude", None)?;
        vd.methods.get(m).map(|sig| (vd.clone(), sig.clone(), None))
    }

    /// `for x in c` where `c` is a class that implements `Iterable[T, I]` (5.3, 7.7): the call `c.iterate()` whose
    /// cursor the loop walks, and the item type `T` the implementation declares. The receiver comes back unchanged
    /// when the type is not such a class, so the caller keeps its own reading of the source (D-545).
    pub(super) fn iterate_call(&mut self, recv: Expr, st: &Type, line: u32) -> Result<(Expr, Type), Expr> {
        let Some((d, sig, provided)) = self.find_method(st, "iterate") else { return Err(recv) };
        if d.kind != "class" || sig.receiver.is_none() || !sig.params.is_empty() {
            return Err(recv);
        }
        let Some(a0) = d.implements.iter().find(|i| i.interface_key() == "Iterable").and_then(|i| i.args.first().cloned()) else { return Err(recv) };
        let mut subst = self.ty.recv_subst(st, &d);
        subst.insert("Self".into(), st.clone());
        let elem = self.ty.subst(&a0, &subst);
        let ty = self.ty.subst(&sig.ret, &subst);
        let callee = match provided.or_else(|| self.member_function(&d, "iterate", &sig)) {
            Some(f) => Callee::Func(f),
            None => Callee::Intrinsic(format!("{}.iterate", d.name)),
        };
        let arg = Arg { param: "self".into(), mode: Mode::Read, value: recv };
        Ok((Expr::new(ExprKind::Call { callee, args: vec![arg] }, ty, line), elem))
    }

    /// Resolve the two consuming-iteration calls before lowering the loop (5.3; D-598).
    pub(super) fn consume_call(&mut self, recv: Expr, st: &Type, line: u32) -> Result<(Expr, Type, Callee), Expr> {
        let Some((d, sig, provided)) = self.find_method(st, "consume") else { return Err(recv) };
        let Some(a0) = d.implements.iter().find(|i| i.interface_key() == "Consumable").and_then(|i| i.args.first().cloned()) else { return Err(recv) };
        let mut subst = self.ty.recv_subst(st, &d);
        subst.insert("Self".into(), st.clone());
        let elem = self.ty.subst(&a0, &subst);
        let cursor = self.ty.subst(&sig.ret, &subst);
        let Some((nd, nsig, nprovided)) = self.find_method(&cursor, "next") else { return Err(recv) };
        let next = nprovided.or_else(|| self.member_function(&nd, "next", &nsig)).map(Callee::Func)
            .unwrap_or_else(|| Callee::Intrinsic(format!("{}.next", nd.name)));
        let callee = provided.or_else(|| self.member_function(&d, "consume", &sig)).map(Callee::Func)
            .unwrap_or_else(|| Callee::Intrinsic(format!("{}.consume", d.name)));
        let arg = Arg { param: "self".into(), mode: Mode::Owned, value: recv };
        Ok((Expr::new(ExprKind::Call { callee, args: vec![arg] }, cursor, line), elem, next))
    }

    /// A method call on a receiver value. `recv_use` is the receiver's marker, when it has one.
    pub fn method_call(&mut self, recv: Expr, mtok: &Token, al: Option<N<'a>>, ty: Type, line: u32) -> BResult<Expr> {
        let m = mtok.text.clone();
        if let Some((module, block, name)) = self.ty.extension_calls.get(&(mtok.line, mtok.col)).cloned() {
            return self.extension_call(recv, &module, block, &name, al, ty, line);
        }
        let field_ty = self.member_ty(&recv.ty, &m);
        if matches!(strip(&field_ty), Type::Fn { .. }) {
            let field = match recv.kind {
                ExprKind::Place(mut p, usage) => {
                    p.proj.push(Proj::Field(m));
                    Expr::new(ExprKind::Place(p, usage), field_ty, line)
                }
                _ => Expr::new(ExprKind::Field(bx(recv), m), field_ty, line),
            };
            return self.call_value(field, al, ty, line);
        }
        if m == "to" && self.ty.legacy_conversions.get(&(mtok.line, mtok.col)).is_some() {
            let source = self.ty.legacy_conversion_sources.get(&(mtok.line, mtok.col)).cloned().unwrap_or_else(|| recv.ty.clone());
            return self.conversion(recv, &ty, &source, line);
        }
        let mut s = value_ty(&recv.ty);
        if let Some((_, rep)) = self.ty.collection_representation(&s) { s = value_ty(&rep); }
        if let Type::Named(nt) = &s {
            if nt.package.is_empty() && nt.name == "Shared" && !nt.args.is_empty() && m != "retain" && m != "downgrade" {
                s = value_ty(&nt.args[0]);
            }
        }
        // `maybe.map(f)` on a `T?` receiver is the call `Optional.map(maybe, f)` of the prelude (6.8, X-479); the typer
        // accepts a method call on an unnarrowed optional only for these
        if let Type::Optional(inner) = &s {
            if let Some(d) = self.ty.dc.decl_by_module("Optional", "fortis.prelude", None) {
                if let Some(sig) = d.methods.get(&m).cloned() {
                    if sig.receiver.is_none() && !sig.params.is_empty() {
                        let mut subst = BTreeMap::new();
                        subst.insert("T".to_string(), strip(inner).clone());
                        let first = sig.params[0].0.clone();
                        let mut rest = sig.clone();
                        rest.params.remove(0);
                        let args = self.call_args(&rest, al, &subst, line)?;
                        let callee = match self.member_function(&d, &m, &sig) {
                            Some(f) => Callee::Func(f),
                            None => Callee::Intrinsic(format!("Optional.{m}")),
                        };
                        let mut all = vec![Arg { param: first, mode: Mode::Read, value: recv }];
                        all.extend(args);
                        return self.ordered_call(callee, all, &sig.params, vec![], ty, line);
                    }
                }
            }
        }
        let recv_arg = |mode: Mode, recv: Expr, b: &mut Self| -> Arg {
            let value = match recv.kind {
                ExprKind::Place(p, Use::Read) => {
                    let u = match mode {
                        Mode::Editable => Use::Editable,
                        Mode::Owned => Use::Move,
                        Mode::Read => Use::Read,
                    };
                    Expr { kind: ExprKind::Place(p, u), ..recv }
                }
                _ if mode == Mode::Owned => b.take_owned(recv),
                _ => recv,
            };
            Arg { param: "self".into(), mode, value }
        };
        // a type parameter or an interface: dispatched on the receiver's type at run time
        let dynamic = matches!(&s, Type::TypeParam(_) | Type::Dynamic(_));
        if dynamic {
            let (iface, mut subst) = match &s {
                Type::Dynamic(n) => match self.interface_declaring(n, &m, &mut Vec::new()) {
                    Some((d, sb)) => (Some(d), sb),
                    None => (self.ty.dc.table.get(&n.name).cloned(), BTreeMap::new()),
                },
                // the interface a `where` bound gives the type parameter and that declares the method
                Type::TypeParam(p) => match self.bound_interface(p, &m) {
                    Some((d, sb)) => (Some(d), sb),
                    None => (None, BTreeMap::new()),
                },
                _ => (None, BTreeMap::new()),
            };
            subst.insert("Self".into(), s.clone());
            let sig = iface.as_ref().and_then(|d| d.methods.get(&m).cloned()).or_else(|| self.any_interface_method(&m));
            // the checker leaves a call through a type parameter untyped; its result is the interface's, with the
            // bound's type arguments (`Part[Int].item()` is an `Int`, D-82)
            let ty = match (&sig, known(&ty)) {
                (Some(sig), false) if known(&sig.ret) => self.ty.subst(&sig.ret, &subst),
                _ => ty,
            };
            if matches!(s, Type::Dynamic(_)) {
                subst.remove("Self");
            }
            let (mode, args) = match &sig {
                Some(sig) => (Self::recv_mode(sig), self.call_args(sig, al, &subst, line)?),
                None => (Mode::Read, self.untyped_args(al, None)?),
            };
            let mut all = vec![recv_arg(mode, recv, self)];
            all.extend(args);
            return Ok(Expr::new(ExprKind::Call { callee: Callee::Virtual { method: m }, args: all }, ty, line));
        }
        let (d, sig, provided) = match self.find_method(&s, &m) {
            Some(x) => x,
            None => {
                // `v.toText()`/`v.toBytes()`: the canonical codec on any Encodable value (6.10)
                if let Some(op @ (CodecOp::ToText | CodecOp::ToBytes)) = CodecOp::of(&m) {
                    return Ok(Expr::new(ExprKind::Codec { op, target: s.clone(), arg: bx(recv) }, ty, line));
                }
                // `v.toJson()`: the JSON format's method on a class that applies `JsonSerialised` (6.10; X-903)
                if m == "toJson" && self.ty.decl_of(&s).map_or(false, |d| self.ty.applies_json(&d, "JsonSerialised")) {
                    return Ok(Expr::new(ExprKind::Codec { op: CodecOp::ToJson, target: s.clone(), arg: bx(recv) }, ty, line));
                }
                // a written `equals` on a type whose equality is built in rather than declared (a core container, a
                // newtype): the checker judged it as `==`, so it is that comparison (6.9, 6.10; D-3064)
                if m == "equals" {
                    let mut args = self.untyped_args(al, None)?;
                    if args.len() == 1 {
                        let mut r = args.remove(0).value;
                        let mut v = recv;
                        if let Some(e) = self.newtype_binary(BinOp::Eq, v.clone(), r.clone(), line)? {
                            return Ok(e);
                        }
                        let (left, right) = (optional_depth(&v.ty), optional_depth(&r.ty));
                        if left < right {
                            v = self.coerce_arg(v, &r.ty, Mode::Read);
                        } else if right < left {
                            r = self.coerce_arg(r, &v.ty, Mode::Read);
                        }
                        return Ok(Expr::new(ExprKind::Binary(BinOp::Eq, bx(v), bx(r)), boolean(), line));
                    }
                }
                // a written `compare` on a newtype: its representation's, as `<` on the newtype is (6.9; D-3064)
                if m == "compare" {
                    let repr = self.ty.decl_of(&s).filter(|d| d.kind == "type").and_then(|d| d.alias.clone());
                    if let Some(name) = repr.as_ref().and_then(|t| base_name(t)).map(str::to_string) {
                        let mut args = self.untyped_args(al, None)?;
                        if args.len() == 1 {
                            let other = args.remove(0).value;
                            let result = if known(&ty) { ty } else { named("Ordering") };
                            let all = vec![Arg { param: "self".into(), mode: Mode::Read, value: recv }, Arg { param: "other".into(), mode: Mode::Read, value: other }];
                            return Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(format!("{name}.compare")), args: all }, result, line));
                        }
                    }
                }
                return err(line, format!("no method `{m}` on {}", s.show()));
            }
        };
        let mut subst = self.ty.recv_subst(&s, &d);
        subst.insert("Self".into(), s.clone());
        // the method's own type arguments, as the expected result fixed them (6.10; D-921, D-947)
        for (p, a) in self.call_subst(&sig, &ty) {
            subst.entry(p).or_insert(a);
        }
        let mode = Self::recv_mode(&sig);
        // a request's `Logger` (R11, MM-RID): `request.log.info(message, field: value, ...)` writes one record, the
        // message then each named field under its own name, in source order, as a log statement does (Q8, X-889)
        if d.name == "Logger" && d.module == super::http::KIT && matches!(m.as_str(), "info" | "warn" | "error") {
            let mut all = vec![recv_arg(mode, recv, self)];
            for (i, a) in al.map(arg_nodes).unwrap_or_default().into_iter().enumerate() {
                if let Some(x) = a.child_node("expr") {
                    let param = if i == 0 { "message".to_string() } else { a.direct_tokens()[0].text.clone() };
                    all.push(Arg { param, mode: Mode::Read, value: self.expr(x)? });
                }
            }
            return Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(format!("Logger.{m}")), args: all }, void(), line));
        }
        let args = self.call_args(&sig, al, &subst, line)?;
        let callee = if let Some(f) = provided {
            Callee::Func(f)
        } else {
            match self.member_function(&d, &m, &sig) {
                Some(f) => Callee::Func(f),
                None => Callee::Intrinsic(format!("{}.{m}", d.name)),
            }
        };
        // a derived or core `equals`/`compare` that the declaration does not provide: the checker left the call
        // untyped, so its result is the interface's (a `Bool`, an `Ordering`), with the receiver's substitution
        let ty = match (&callee, known(&ty)) {
            (Callee::Intrinsic(n), false) if n.ends_with(".equals") || n.ends_with(".compare") => self.ty.subst(&sig.ret, &subst),
            _ => ty,
        };
        let mut all = Vec::new();
        if sig.receiver.is_some() {
            all.push(recv_arg(mode, recv, self));
        }
        all.extend(args);
        self.ordered_call(callee, all, &sig.params, vec![], ty, line)
    }

    /// A call the checker resolved to an extension method (9.9; X-1403): a direct call of its module's function, the
    /// receiver its first argument in the method's receiver mode. Nothing is looked up at run time.
    fn extension_call(&mut self, recv: Expr, module: &str, block: usize, name: &str, al: Option<N<'a>>, ty: Type, line: u32) -> BResult<Expr> {
        let Some(e) = self.ty.dc.table.extensions.iter().find(|e| e.module == module && e.block == block && e.sig.name == name).cloned() else {
            return err(line, format!("extension method `{name}` of {module} is not in scope"));
        };
        let sig = e.sig.clone();
        let mode = Self::recv_mode(&sig);
        let value = match recv.kind {
            ExprKind::Place(p, Use::Read) => {
                let u = match mode {
                    Mode::Editable => Use::Editable,
                    Mode::Owned => Use::Move,
                    Mode::Read => Use::Read,
                };
                Expr { kind: ExprKind::Place(p, u), ..recv }
            }
            _ if mode == Mode::Owned => self.take_owned(recv),
            _ => recv,
        };
        // the member's own type arguments, as the expected result fixed them (6.10; D-921, D-947); its target is concrete
        let subst: BTreeMap<String, Type> = self.call_subst(&sig, &ty).into_iter().collect();
        let args = self.call_args(&sig, al, &subst, line)?;
        let ir_module = if e.module == self.module { self.ir_module.clone() } else { self.lib.qualify.module(&e.module, &e.package) };
        let callee = Callee::Func(self.qualified(&ir_module, &Self::extension_label(e.block, &e.sig.name)));
        let mut all = vec![Arg { param: "self".into(), mode, value }];
        all.extend(args);
        self.ordered_call(callee, all, &sig.params, vec![], ty, line)
    }

    /// The interface a `where` bound of an enclosing function gives the type parameter `p`, among those declaring
    /// the method `m`.
    fn bound_interface(&self, p: &str, m: &str) -> Option<(DeclRef<'a>, BTreeMap<String, Type>)> {
        for fb in self.fbs.iter().rev() {
            for (tp, iface) in &fb.bounds {
                if tp == p {
                    if let Some(found) = self.interface_declaring(iface, m, &mut Vec::new()) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    /// The interface among `iface` and those it requires that declares `m`, with the substitution of its type
    /// parameters by the arguments the bound gives them.
    fn interface_declaring(&self, iface: &NamedT, m: &str, seen: &mut Vec<String>) -> Option<(DeclRef<'a>, BTreeMap<String, Type>)> {
        let d = self.decl_of_named(iface)?;
        let key = iface.interface_key();
        if d.kind != "interface" || seen.contains(&key) {
            return None;
        }
        seen.push(key);
        let subst: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(iface.args.iter().cloned()).collect();
        if d.methods.get(m).is_some() {
            return Some((d, subst));
        }
        for r in d.requires.iter().chain(d.implements.iter()) {
            let r = NamedT { deferred: r.deferred.clone(), failures: r.failures.clone(), name: r.name.clone(), args: r.args.iter().map(|a| self.ty.subst(a, &subst)).collect(), package: r.package.clone(), origin: r.origin.clone() };
            if let Some(found) = self.interface_declaring(&r, m, seen) {
                return Some(found);
            }
        }
        None
    }

    /// `x as T` (6.13, X-475): the built-in row the pair resolves to, as a call of the intrinsic named by the row
    /// (`as:<kind>:<source>:<target>`, one read argument), a base type into a refinement of it as the old
    /// `validate`, or the declared `convert` member the pair resolves to (X-551), as a call of the member's
    /// function. The typer has accepted the pair; the row or member is resolved again here so the IR names it.
    pub(super) fn conversion(&mut self, v: Expr, dst: &Type, source: &Type, line: u32) -> BResult<Expr> {
        self.conversion_as(v, dst, source, line, false)
    }

    /// `conversion`, where `checked` says the checker kept the checked conversion for a pair it proved (P0, 6.13;
    /// X-1402): a proved newtype wrap, or a refinement the value is within, is then the validation, which cannot fail.
    pub(super) fn conversion_as(&mut self, v: Expr, dst: &Type, source: &Type, line: u32, checked: bool) -> BResult<Expr> {
        use fortis_types::typer::expr::{MemberConv, Resolved};
        if let Some((decl, rep, wrapping, proved)) = self.ty.newtype_conversion(source, dst) {
            let v = if self.ty.is_bearing(&rep) { self.take_owned(v) } else { v };
            let result = if wrapping { dst.clone() } else { rep.clone() };
            let result = if self.ty.dc.view_newtype(if wrapping { dst } else { source }) {
                let origin = if let Type::Loan { origin, .. } = source { origin.clone() } else { "value".into() };
                Type::Loan { inner: Box::new(result), mode: "alias".into(), origin }
            } else { result };
            if !wrapping {
                let arg = Arg { param: "value".into(), mode: Mode::Owned, value: v };
                return Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic("as:newtype_unwrap::".into()), args: vec![arg] }, result, line));
            }
            if proved && !checked {
                return Ok(Expr::new(ExprKind::Wrap { ty: self.tname(&decl.name, &decl.type_identity()), value: bx(v) }, result, line));
            }
            let (lo, hi, length) = match &rep {
                Type::Refined { lo, hi, kind, .. } => (*lo, *hi, kind == "length" || kind == "scalars"),
                _ => (None, None, false),
            };
            return Ok(Expr::new(ExprKind::Validate { value: bx(v), lo, hi, length }, named_args("Outcome", vec![result]), line));
        }
        let mut s = strip(source).clone();
        if let Type::Loan { inner, .. } = &s {
            s = strip(inner).clone();
        }
        if fortis_types::literals::is_strlit(&s) {
            s = string_view();
        }
        let d = strip(dst).clone();
        let core_pair = match (fortis_types::conversions::base_of(&s), fortis_types::conversions::base_of(&d)) {
            (Some(_), Some(_)) => self.ty.dc.is_core_type(&s) && self.ty.dc.is_core_type(&d),
            _ => false,
        };
        let resolved = match fortis_types::typer::Typer::resolve_conversion(&s, &d, core_pair) {
            Resolved::Identity(_) if checked && matches!(d, Type::Refined { .. }) => Resolved::Refine,
            r => r,
        };
        match resolved {
            Resolved::Builtin(c) => {
                let ty = if c.fallible { named_args("Outcome", vec![d]) } else { d };
                let arg = Arg { param: "value".into(), mode: Mode::Read, value: v };
                Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(c.intrinsic()), args: vec![arg] }, ty, line))
            }
            Resolved::Refine => {
                let Type::Refined { base, lo, hi, .. } = &d else { return err(line, "a refinement conversion without a refinement") };
                let length = base.name != "Int" && !is_int_type(&base.name);
                let result = if self.ty.loan_carrying(&d) {
                    let origin = if let Type::Loan { origin, .. } = source { origin.clone() } else { "value".into() };
                    Type::Loan { inner: Box::new(d.clone()), mode: "alias".into(), origin }
                } else { d.clone() };
                Ok(Expr::new(ExprKind::Validate { value: bx(v), lo: *lo, hi: *hi, length }, named_args("Outcome", vec![result]), line))
            }
            _ => match self.ty.member_conversion(&s, &d) {
                MemberConv::One(decl, cvm) => {
                    let ty = if cvm.fallible { named_args("Outcome", vec![d.clone()]) } else { d.clone() };
                    if cvm.derived && decl.kind == "enum" {
                        let target = self.tname(&decl.name, &decl.type_identity());
                        return Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(format!("enum_parse:{target}")), args: vec![Arg { param: "source".into(), mode: Mode::Read, value: v }] }, ty, line));
                    }
                    let Some(f) = self.member_function(&decl, &cvm.sig.name, &cvm.sig) else {
                        return err(line, format!("no body for the conversion from {} to {}", s.show(), d.show()));
                    };
                    // D-421: an owned String parameter copies a view, just like the built-in text conversion.
                    // Keep the operand read until the copy is built; only that new String enters as owned.
                    let v = if cvm.direction == "from" && cvm.owned && cvm.sig.params[0].1 == string() && self.ty.dc.is_core_type(&s) && fortis_types::conversions::base_of(&s) == Some("StringView") {
                        Expr::new(ExprKind::Call { callee: Callee::Intrinsic("as:view_to_string:StringView:String".into()), args: vec![Arg { param: "value".into(), mode: Mode::Read, value: v }] }, string(), line)
                    } else { v };
                    let mode = if cvm.direction == "to" { Self::recv_mode(&cvm.sig) } else if cvm.owned { Mode::Owned } else { Mode::Read };
                    let param = if cvm.direction == "to" { "self".to_string() } else { cvm.sig.params[0].0.clone() };
                    // the operand enters as a receiver or parameter of the mode the member declares: a place read
                    // becomes the use the mode needs, a temporary is taken when the member consumes
                    let value = match v.kind {
                        ExprKind::Place(p, Use::Read) => {
                            let u = match mode {
                                Mode::Editable => Use::Editable,
                                Mode::Owned => Use::Move,
                                Mode::Read => Use::Read,
                            };
                            Expr { kind: ExprKind::Place(p, u), ..v }
                        }
                        _ if mode == Mode::Owned => self.take_owned(v),
                        _ => v,
                    };
                    Ok(Expr::new(ExprKind::Call { callee: Callee::Func(f), args: vec![Arg { param, mode, value }] }, ty, line))
                }
                _ => err(line, format!("no conversion from {} to {}", s.show(), d.show())),
            },
        }
    }

    fn any_interface_method(&self, m: &str) -> Option<Sig<'a>> {
        self.ty.dc.table.decls.values().filter(|d| d.kind == "interface").find_map(|d| d.methods.get(m).cloned())
    }

    fn recv_mode(sig: &Sig<'a>) -> Mode {
        match sig.receiver.as_deref() {
            Some("editable self") => Mode::Editable,
            Some("owned self") => Mode::Owned,
            _ => Mode::Read,
        }
    }

    /// Arguments of a call whose parameters are positional only (a closure value): p0, p1, ...
    fn untyped_args(&mut self, al: Option<N<'a>>, signature: Option<&Type>) -> BResult<Vec<Arg>> {
        let mut out = Vec::new();
        for (i, a) in al.map(arg_nodes).unwrap_or_default().into_iter().enumerate() {
            let e = a.child_node("expr").or_else(|| a.child_node("constExpr")).unwrap();
            let declared = match signature.map(strip) {
                Some(Type::Fn { param_modes, .. }) => param_modes.get(i).map(|m| Self::param_mode(m)),
                _ => None,
            };
            let v = self.with_consume(e, declared == Some(Mode::Owned))?;
            // Without a signature, retain the old marker-based mode. With one, a move lent to a read
            // parameter remains a statement temporary; only an owned parameter takes it (7.9).
            let v = match v.kind {
                ExprKind::Temp { local, value } if declared.is_none() && matches!(value.kind, ExprKind::Place(_, Use::Move)) => {
                    self.untrack_temp(local);
                    *value
                }
                _ => v,
            };
            let mode = declared.unwrap_or_else(|| match &v.kind {
                ExprKind::Place(_, Use::Editable) => Mode::Editable,
                ExprKind::Place(_, Use::Move) => Mode::Owned,
                _ => Mode::Read,
            });
            let expected = match signature.map(strip) {
                Some(Type::Fn { params, .. }) => params.get(i),
                _ => None,
            };
            let v = if let Some(t) = expected { self.coerce_arg(v, t, mode) } else { v };
            out.push(Arg { param: format!("p{i}"), mode, value: v });
        }
        Ok(out)
    }

    /// A call of a local whose type is `fn(...) Name@module` yields that enum, not the program's type of the bare name.
    fn shadow_call_ty(&self, f: &Expr, ty: Type) -> Type {
        let ret = match &f.kind {
            ExprKind::Place(p, _) => self.fbs.last().and_then(|fb| fb.locals.get(p.local as usize)).and_then(|l| match &l.ty {
                Type::Fn { ret, .. } => Some((**ret).clone()),
                _ => None,
            }),
            ExprKind::Closure { .. } => match &f.ty {
                Type::Fn { ret, .. } => Some((**ret).clone()),
                _ => None,
            },
            _ => None,
        };
        match ret {
            Some(ret) if nominal_shadow(&ty, &ret) => ret,
            _ => ty,
        }
    }

    /// A call of a value: a closure, a function value.
    fn call_value(&mut self, f: Expr, al: Option<N<'a>>, ty: Type, line: u32) -> BResult<Expr> {
        let args = self.untyped_args(al, Some(&f.ty))?;
        // a `fn mut` called without `editable` takes the exclusive loan the marker would have (8.2, X-345)
        let f = match f.kind {
            ExprKind::Place(p, Use::Read) if matches!(strip(&f.ty), Type::Fn { kind, .. } if kind == "fn mut") => Expr { kind: ExprKind::Place(p, Use::Editable), ..f },
            _ => f,
        };
        if let ExprKind::FuncRef(name) = &f.kind {
            if let Some(intr) = name.strip_prefix("intrinsic:") {
                return Ok(Expr::new(ExprKind::Call { callee: Callee::Intrinsic(intr.to_string()), args }, ty, line));
            }
        }
        let ty = self.shadow_call_ty(&f, ty);
        Ok(Expr::new(ExprKind::Call { callee: Callee::Value(bx(f)), args }, ty, line))
    }

    // ---- postfix chains and markers -------------------------------------------------------------------------

    fn postfix_expr(&mut self, n: N<'a>) -> BResult<Expr> {
        let kids = n.kids();
        let line = line_of(n);
        let prim = kids[0].node().unwrap();
        let pfs: Vec<N<'a>> = kids[1..].iter().filter_map(|k| k.node()).collect();
        if pfs.is_empty() {
            // a type-rooted call (`Code.validate(s)`, `Name.parse(s)`) is all primary: in a test body it has the
            // implied `or fail` the checker recorded at its member name, as a call with postfixes has (14; D-308)
            let e = self.propagate(C::N(prim))?;
            return Ok(self.implied_fail(e, fortis_names::reading::primary_call_token(prim)));
        }
        let pk = prim.kids();
        // a field path a closure captured by copy or move (`copy h.n`, 8.3) is bound under the path's own name: the
        // longest such path at the start of the chain is read from its capture (re-check of 11 December; D-3169)
        if let (Some(C::T(t0)), 1) = (pk.first(), pk.len()) {
            let field_of = |pf: &N<'a>| -> Option<String> {
                if pf.name() == "methodCall" {
                    return None;
                }
                let k = pf.kids();
                match (k.first().and_then(|c| c.tok()).map(|t| t.text.as_str()), k.get(1)) {
                    (Some("."), Some(C::N(m))) if m.name() == "memberName" => Some(m.tokens()[0].text.clone()),
                    (Some("."), Some(C::T(t))) if t.kind == Kind::Int => Some(t.text.clone()),
                    _ => None,
                }
            };
            let mut path = t0.text.clone();
            let mut found = None;
            for (k, pf) in pfs.iter().enumerate() {
                let Some(field) = field_of(pf) else { break };
                path = format!("{path}.{field}");
                if let Some(l) = self.fb().lookup(&path) {
                    found = Some((l, k + 1));
                }
            }
            if let Some((l, taken)) = found {
                let lty = self.fb().locals[l as usize].ty.clone();
                let mut cur = Expr::new(ExprKind::Place(Place::local(l), Use::Read), lty, line);
                for (j, pf) in pfs.iter().enumerate().skip(taken) {
                    cur = self.hold(cur);
                    cur = self.apply_postfix(cur, *pf)?;
                    cur = self.implied_fail(cur, fortis_names::reading::postfix_call_token(&pfs, j, Some(prim)));
                }
                return Ok(cur);
            }
        }
        let mut start = 0usize;
        let mut cur: Expr;
        let first_lower = match pk.first() {
            Some(C::T(t)) if pk.len() == 1 && t.kind == Kind::Lower && self.resolve(&t.text, line).is_none() => Some((*t).clone()),
            _ => None,
        };
        if let Some(t0) = &first_lower {
            let pf0 = pfs[0];
            if self.ty.aliases.contains_key(&t0.text) {
                // `alias.member(...)`: a function of an imported module
                let mn = pf0.find("memberName").map(|m| m.tokens()[0].clone());
                let mn = match mn {
                    Some(m) => m,
                    None => return err(line, format!("module `{}` used as a value", t0.text)),
                };
                let q = format!("{}.{}", t0.text, mn.text);
                let d = self.ty.dc.table.get(&q).cloned().ok_or_else(|| BuildError { line, message: format!("`{q}` is not declared") })?;
                let ty = self.node_ty(pf0);
                cur = match d.kind.as_str() {
                    "func" => {
                        let sig = d.sig.clone().unwrap();
                        if pf0.kid(0).map_or(false, |c| c.is("methodCall")) {
                            let subst = self.call_subst(&sig, &ty);
                            let args = self.call_args(&sig, pf0.find("argList"), &subst, line)?;
                            let callee = match self.free_function(&d) {
                                Some(f) => Callee::Func(f),
                                None if d.module == "fortis.data" && matches!(d.name.as_str(), "execute" | "query") => Callee::Intrinsic(format!("fortis.data.{}", d.name)),
                                None => Callee::Intrinsic(d.name.clone()),
                            };
                            self.ordered_call(callee, args, &sig.params, vec![], ty, line)?
                        } else {
                            // A qualified function expression binds the function, without invoking it (LR 8.1).
                            match self.free_function(&d) {
                                Some(_) if !sig.type_params.is_empty() => self.declaration_as_function(&d, &d.name, &sig, &ty, &mn, line, &[])?,
                                Some(f) => Expr::new(ExprKind::FuncRef(f), ty, line),
                                None => self.declaration_as_function(&d, &d.name, &sig, &ty, &mn, line, &[])?,
                            }
                        }
                    }
                    "const" => {
                        let cty = self.const_use_ty(&d, Some(&ty));
                        Expr::new(ExprKind::Global(self.qualified(&self.ir_mod(&d), &mn.text)), cty, line)
                    }
                    k => return err(line, format!("module member of kind {k}")),
                };
                start = 1;
            } else if pf0.kids().first().map_or(false, |k| k.text_is("(")) {
                if let Some(d) = self.ty.dc.table.get(&t0.text).cloned() {
                    if d.kind == "func" {
                        let sig = d.sig.clone().unwrap();
                        let ty = self.node_ty(pf0);
                        let subst = self.call_subst(&sig, &ty);
                        let args = self.call_args(&sig, pf0.find("argList"), &subst, line)?;
                        let callee = match self.free_function(&d) {
                            Some(f) => Callee::Func(f),
                                None if d.module == "fortis.data" && matches!(d.name.as_str(), "execute" | "query") => Callee::Intrinsic(format!("fortis.data.{}", d.name)),
                            None => Callee::Intrinsic(t0.text.clone()),
                        };
                        cur = self.ordered_call(callee, args, &sig.params, vec![], ty, line)?;
                        start = 1;
                    } else {
                        cur = self.expr(prim)?;
                    }
                } else {
                    cur = self.expr(prim)?;
                }
            } else {
                cur = self.expr(prim)?;
            }
        } else {
            cur = self.expr(prim)?;
        }
        // a test body's implied `or fail` (14, X-345): the checker names each such call by its name token
        cur = if start == 1 { self.implied_fail(cur, first_lower.as_ref()) } else { self.implied_fail(cur, fortis_names::reading::primary_call_token(prim)) };
        for (j, pf) in pfs.iter().enumerate().skip(start) {
            // a call used as the receiver of the next postfix is a fresh value. Hold it when nothing owns it
            // yet, so `make().ping()` destroys the handle at the end of the statement (7.9). An owned method
            // takes that temporary back out.
            cur = self.hold(cur);
            cur = self.apply_postfix(cur, *pf)?;
            cur = self.implied_fail(cur, fortis_names::reading::postfix_call_token(&pfs, j, Some(prim)));
        }
        Ok(cur)
    }

    /// The call named at `tok` with the implied `or fail` of a test body (14, LANG-14-03; X-345), when the checker
    /// recorded one there: its success value, and its failure fails the test as `or fail` would.
    pub fn implied_fail(&self, e: Expr, tok: Option<&Token>) -> Expr {
        let Some(tok) = tok else { return e };
        if !self.ty.implied_fails.contains(&(tok.line, tok.col)) {
            return e;
        }
        let success = match strip(&e.ty) {
            Type::Named(n) if n.package.is_empty() && n.name == "Outcome" && !n.args.is_empty() => n.args[0].clone(),
            _ => return e,
        };
        let line = e.line;
        Expr { test_fail_site: Some((tok.line as u32, tok.col as u32)), ..Expr::new(ExprKind::OrFail(bx(e)), success, line) }
    }

    fn optional_method_call(&mut self, cur: Expr, mc: N<'a>, ty: Type, line: u32) -> BResult<Expr> {
        let inner = match strip(&cur.ty) { Type::Optional(i) => (**i).clone(), _ => return err(line, "optional method receiver is not optional") };
        let local = self.fb().add_local("optional_receiver", inner.clone(), false, LocalKind::Binding);
        let recv = Expr::new(ExprKind::Place(Place::local(local), Use::Read), inner, line);
        let mn = mc.find("memberName").unwrap().tokens()[0].clone();
        // Resolve the method's own result first, then inject exactly one optional layer.
        let result_ty = self.node_ty(mc.find("memberName").unwrap());
        let called = self.method_call(recv, &mn, mc.find("argList"), result_ty, line)?;
        // a method that reads or edits its receiver leaves it where it is; one that takes it (`owned self`) moves it
        let takes = receiver_moved(&called, local);
        let result = if matches!(strip(&called.ty), Type::Optional(_)) { called } else { Expr::new(ExprKind::Present(bx(called)), ty.clone(), line) };
        let arms = vec![
            Arm { coverage_site: None, pattern: Pattern::Present(Box::new(Pattern::Bind(local))), guard: None, locals: vec![local], body: ArmBody::Expr(result) },
            Arm { coverage_site: None, pattern: Pattern::Null, guard: None, locals: vec![], body: ArmBody::Expr(Expr::new(ExprKind::Const(Const::Null), ty.clone(), line)) },
        ];
        // A fresh receiver (a call's result, `make()?.get(k)`) is a temporary of the statement: it is destroyed at
        // the statement's end, not the arm's (7.9; D-2055). It is held in a statement temporary, and the match
        // reads it through a loan, so the arm destroys nothing and a result that borrows from it (`alias V from
        // self`) stays valid until the statement ends. A receiver the method takes is the method's to destroy.
        // A receiver that is itself a loan (`xs.get(0)?.m()`) owns nothing, so the arm's binding destroys nothing.
        let lent = cur.ty.is_loan() || matches!(strip(&cur.ty), Type::Optional(i) if i.is_loan());
        let fresh = !lent && !matches!(cur.kind, ExprKind::Place(..)) && !self.fbs.is_empty() && !self.fb().stmt_temps.is_empty();
        if fresh && !takes {
            let cty = cur.ty.clone();
            let (temp, held) = match cur.kind {
                ExprKind::Temp { local: t, .. } => (t, cur),
                _ => {
                    let t = self.fb().stmt_temp(cty.clone());
                    (t, Expr::new(ExprKind::Temp { local: t, value: bx(cur) }, cty.clone(), line))
                }
            };
            let scrutinee = Expr::new(ExprKind::Place(Place::local(temp), Use::Read), cty, line);
            let fill = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Discard(held) };
            let give = Stmt { source: vec![], line, temps: vec![], kind: StmtKind::Give(Expr::new(ExprKind::Match { scrutinee: bx(scrutinee), arms }, ty.clone(), line)) };
            return Ok(Expr::new(ExprKind::Block(Block { stmts: vec![fill, give], locals: vec![], line, defers: vec![] }), ty, line));
        }
        Ok(Expr::new(ExprKind::Match { scrutinee: bx(cur), arms }, ty, line))
    }

    pub fn apply_postfix(&mut self, cur: Expr, pf: N<'a>) -> BResult<Expr> {
        let line = line_of(pf);
        let ty = self.node_ty(pf);
        let k = pf.kids();
        if pf.name() == "methodCall" {
            if pf.tokens()[0].text == "?." { return self.optional_method_call(cur, pf, ty, line); }
            let mn = pf.find("memberName").unwrap().tokens()[0].clone();
            return self.method_call(cur, &mn, pf.find("argList"), ty, line);
        }
        let first = k[0];
        if let C::N(mc) = first {
            if mc.name() == "methodCall" {
                if mc.tokens()[0].text == "?." { return self.optional_method_call(cur, mc, ty, line); }
                let mn = mc.find("memberName").unwrap().tokens()[0].clone();
                return self.method_call(cur, &mn, mc.find("argList"), ty, line);
            }
        }
        let ft = first.tok().map(|t| t.text.clone()).unwrap_or_default();
        match ft.as_str() {
            "." => {
                let second = k[1];
                let (name, is_int) = match second {
                    C::T(t) => (t.text.clone(), t.kind == Kind::Int),
                    C::N(m) => (m.tokens()[0].text.clone(), false),
                };
                let mty = if known(&ty) { ty.clone() } else { self.member_ty(&cur.ty, &name) };
                match cur.kind {
                    ExprKind::Place(mut p, Use::Read) => {
                        p.proj.push(if is_int { Proj::Tuple(name.parse().unwrap_or(0)) } else { Proj::Field(name) });
                        Ok(Expr::new(ExprKind::Place(p, Use::Read), mty, line))
                    }
                    _ if is_int => Ok(Expr::new(ExprKind::TupleField(bx(cur), name.parse().unwrap_or(0)), mty, line)),
                    _ => Ok(Expr::new(ExprKind::Field(bx(cur), name), mty, line)),
                }
            }
            "?." => {
                let name = k[1].node().map(|m| m.tokens()[0].text.clone()).unwrap_or_default();
                Ok(Expr::new(ExprKind::OptField(bx(cur), name), ty, line))
            }
            "(" => self.call_value(cur, pf.find("argList"), ty, line),
            "[" => {
                let i = self.expr_c(k[1])?;
                Ok(Expr::new(ExprKind::Index(bx(cur), bx(i)), ty, line))
            }
            _ => err(line, "postfix"),
        }
    }

    fn marker(&mut self, n: N<'a>) -> BResult<Expr> {
        let kids = n.kids();
        let line = line_of(n);
        let ty = self.node_ty(n);
        let mk = kids[0].node().map(|m| m.tokens()[0].text.clone()).unwrap_or_default();
        let u = match mk.as_str() {
            "move" => Use::Move,
            "copy" => Use::Copy,
            "alias" => Use::Alias,
            _ => Use::Editable,
        };
        let pl = kids[1].node().unwrap();
        if kids.len() == 2 {
            let path = self.ty.path_of_place(pl);
            let first = pl.tokens()[0];
            if self.resolve(&first.text, line).is_none() && self.ty.dc.table.get(&path).map_or(false, |d| d.kind == "func") {
                let mut reference = first.clone();
                reference.text = path;
                return self.name_value(&reference, line, Some(&ty));
            }
            let e = self.place_expr(pl, u)?;
            // `copy v` of a local holding an optional loan is the owned value it lends, as the checker types it:
            // `T?`, or `T` where a null test narrowed `v` (7.5; D-341)
            if known(&ty) && matches!(strip(&e.ty), Type::Optional(i) if (u == Use::Copy && i.is_loan()) || !matches!(strip(&ty), Type::Optional(_))) {
                return Ok(Expr { ty, ..e });
            }
            // K4 (D-1842): `copy v` of a local holding a loan is the owned value it lends, as the checker types it, so
            // `let c = copy v` owns a copy (the correction for an `owned self` reached through a loan)
            if u == Use::Copy && known(&ty) && e.ty.is_loan() && !ty.is_loan() {
                return Ok(Expr { ty, ..e });
            }
            return Ok(e);
        }
        let rest = &kids[2..];
        let mut cur: Expr;
        let mut idx = 0usize;
        if rest[0].is("methodCall") {
            let recv = self.place_expr(pl, Use::Read)?;
            let recv = Expr { kind: match recv.kind { ExprKind::Place(p, _) => ExprKind::Place(p, u), k => k }, ..recv };
            let mc = rest[0].node().unwrap();
            let mn = mc.find("memberName").unwrap().tokens()[0].clone();
            let mty = self.node_ty(mc);
            cur = self.marked_method(recv, &mn, mc.find("argList"), if rest.len() == 1 { ty.clone() } else { mty }, line, u)?;
            idx = 1;
        } else if rest[0].text_is("(") {
            let al = rest.iter().find_map(|k| if k.is("argList") { k.node() } else { None });
            // a call that another follows (`move i.halves().pair()`) has its own type, not the whole expression's (D-2310)
            let ty = kids[0].node().map(|m| self.node_ty(m)).filter(|t| known(t) && rest.iter().any(|k| k.is("postfix"))).unwrap_or(ty);
            let pts = pl.tokens();
            if pts.len() >= 3 && pts[pts.len() - 2].text == "." {
                // `editable p.m(...)`: the place's last member names the method; the marker applies to `p`
                let (p, pty) = self.place_of(pl)?;
                let mut recv_p = p.clone();
                recv_p.proj.pop();
                // the checker records the receiver type on the place, narrowed when a null test says so (6.8)
                let recorded = self.node_ty(pl);
                let recv_ty = if known(&recorded) { recorded } else { self.place_prefix_ty(&p, pty) };
                let recv = Expr::new(ExprKind::Place(recv_p, u), recv_ty, line);
                let mn = pts[pts.len() - 1].clone();
                cur = self.marked_method(recv, &mn, al, ty.clone(), line, u)?;
            } else {
                let f = self.place_expr(pl, u)?;
                cur = self.call_value(f, al, ty.clone(), line)?;
            }
            while idx < rest.len() && !rest[idx].is("postfix") {
                idx += 1;
            }
        } else {
            cur = self.place_expr(pl, u)?;
        }
        for k in &rest[idx..] {
            if let C::N(pf) = k {
                if pf.name() == "postfix" || pf.name() == "methodCall" {
                    cur = self.apply_postfix(cur, *pf)?;
                }
            }
        }
        Ok(cur)
    }

    /// The type of a place without its last projection (the receiver of `editable p.m(...)`).
    fn place_prefix_ty(&mut self, p: &Place, _full: Type) -> Type {
        let mut t = self.local_ty(p.local);
        for pr in &p.proj[..p.proj.len().saturating_sub(1)] {
            t = match pr {
                Proj::Field(f) => self.member_ty(&t, f),
                Proj::Tuple(i) | Proj::Index(i) => self.member_ty(&t, &i.to_string()),
                Proj::IndexLocal(_) => self.member_ty(&t, "0"),
            };
        }
        t
    }

    /// A method call whose receiver carries an explicit marker: the marker decides the receiver's use.
    fn marked_method(&mut self, recv: Expr, mtok: &Token, al: Option<N<'a>>, ty: Type, line: u32, u: Use) -> BResult<Expr> {
        let plain = Expr { kind: match recv.kind.clone() { ExprKind::Place(p, _) => ExprKind::Place(p, Use::Read), k => k }, ..recv.clone() };
        let mut call = self.method_call(plain, mtok, al, ty, line)?;
        if let ExprKind::Call { args, .. } = &mut call.kind {
            if let Some(a) = args.first_mut() {
                if a.param == "self" {
                    if let ExprKind::Place(p, _) = &a.value.kind {
                        a.value.kind = ExprKind::Place(p.clone(), u);
                    }
                }
            }
        }
        Ok(call)
    }

    // ---- lambdas ---------------------------------------------------------------------------------------------

    fn lambda(&mut self, n: N<'a>) -> BResult<Expr> {
        let line = line_of(n);
        let ty = self.node_ty(n);
        let words: Vec<&Token> = n.direct_tokens();
        let fn_tok = words.iter().find(|t| t.text == "fn").map(|t| (*t).clone()).unwrap_or_else(|| n.tokens()[0].clone());
        let kind = if words.iter().any(|t| t.text == "once") { "fn once" } else if words.iter().any(|t| t.text == "mut") { "fn mut" } else { "fn" };
        // Use the checked expansion, including contracts, for both VM and native execution (X-752).
        let modifiers = match &ty {
            Type::Fn { modifiers, .. } => modifiers.clone(),
            _ => return err(line, "lambda has no checked function type"),
        };
        let label = self.synthetic_label(format!("lambda@{}:{}", fn_tok.line, fn_tok.col));
        let (pts, ret) = match &ty {
            Type::Fn { params, ret, .. } => (params.clone(), (**ret).clone()),
            _ => (vec![], n.child_node("type").map(|t| self.ty.dc.type_of(Some(t))).unwrap_or_else(|| unknown(""))),
        };
        let ret = match n.child_node("type") {
            Some(t) => self.ty.dc.type_of(Some(t)),
            None => ret,
        };
        // the lambda's own parts, not a nested lambda's (D-34)
        let cl = n.child_node("captureList");
        // A hook is built in its aspect's module, which can differ from the target's.
        let mut fb = Fb::new(&label, &self.fb().module, ret, modifiers.iter().any(|m| m == "try"));
        fb.lambda = Some(LambdaCtx { kind: kind.into(), explicit: cl.is_some() });
        // explicit captures are evaluated in the enclosing function
        let mut explicit: Vec<(String, CaptureMode, Expr)> = Vec::new();
        if let Some(cl) = cl {
            for cap in cl.child_nodes("capture") {
                let ck = cap.kids();
                match ck[0] {
                    C::T(t) => {
                        let v = self.place_expr_tok(t, Use::Copy)?;
                        explicit.push((t.text.clone(), CaptureMode::Value, v));
                    }
                    C::N(mk) => {
                        let marker = mk.tokens()[0].text.clone();
                        let pl = ck[1].node().unwrap();
                        let root = pl.tokens()[0].text.clone();
                        let (mode, u) = match marker.as_str() {
                            "alias" => (CaptureMode::Alias, Use::Alias),
                            "editable" => (CaptureMode::Editable, Use::Editable),
                            "copy" => (CaptureMode::Copy, Use::Copy),
                            _ => (CaptureMode::Move, Use::Move),
                        };
                        // A field-path loan captures a reference to the owner; the body still projects that path
                        // from its root. Binding the projected field under the root name gave `field of a List`
                        // on the VM and an invalid Rust field access (D-554). The checker loans the same owner.
                        let v = if matches!(mode, CaptureMode::Alias | CaptureMode::Editable) {
                            self.place_expr_tok(pl.tokens()[0], u)?
                        } else {
                            self.place_expr(pl, u)?
                        };
                        if matches!(mode, CaptureMode::Alias | CaptureMode::Editable) {
                            if let ExprKind::Place(p, _) = &v.kind {
                                let l = p.local;
                                self.fb().locals[l as usize].boxed = true;
                            }
                        }
                        // a copied or moved field path (`copy h.n`, `copy pair[0]`) captures that path only (8.3): the
                        // closure holds the path's value under the path's own name, which the body's `h.n` reads
                        // (`postfix_expr`), never the whole owner (re-check of 11 December; D-3169)
                        let path: Vec<String> = pl.tokens().iter().map(|t| t.text.clone()).filter(|t| !matches!(t.as_str(), "." | "[" | "]")).collect();
                        let name = if matches!(mode, CaptureMode::Copy | CaptureMode::Move) && path.len() > 1 { path.join(".") } else { root };
                        explicit.push((name, mode, v));
                    }
                }
            }
        }
        for (name, mode, v) in &explicit {
            let l = fb.add_local(name, v.ty.clone(), matches!(mode, CaptureMode::Move | CaptureMode::Editable), LocalKind::Capture);
            if matches!(mode, CaptureMode::Alias | CaptureMode::Editable) {
                fb.locals[l as usize].boxed = true;
            }
            fb.captures.push(CaptureDef { local: l, name: name.clone(), mode: *mode });
            fb.capture_values.push(v.clone());
            fb.bind(name, l);
        }
        if let Some(lp) = n.child_node("lambdaParams") {
            for (i, p) in lp.child_nodes("lambdaParam").into_iter().enumerate() {
                let pn = p.direct_tokens()[0].text.clone();
                let pty = match p.find("paramType") {
                    Some(pt) => self.ty.dc.type_of(pt.find("type")),
                    None => pts.get(i).cloned().unwrap_or_else(|| unknown("lambda parameter")),
                };
                let mode = match &ty {
                    Type::Fn { param_modes, .. } => match param_modes.get(i).map(String::as_str) {
                        Some("editable") => Mode::Editable,
                        Some("owned") => Mode::Owned,
                        _ => Mode::Read,
                    },
                    _ => Mode::Read,
                };
                let l = fb.add_local(&pn, pty, mode == Mode::Editable, LocalKind::Param);
                fb.params.push(Param { local: l, name: pn.clone(), mode, default: None });
                fb.bind(&pn, l);
            }
        }
        self.fbs.push(fb);
        let body = fortis_types::typer::expr::lambda_body(n).ok_or_else(|| BuildError { line, message: "a lambda without a body".into() });
        let built = body.and_then(|b| self.func_body(b));
        let fb = self.fbs.pop().unwrap();
        let built = built?;
        let effects = self
            .ty
            .closure_info
            .get(&n.id())
            .and_then(|c| c.eff.as_ref())
            .map(|s| Effects { effects: s.effects.clone(), footprint: s.footprint.iter().cloned().collect(), authorities: s.authorities.iter().cloned().collect() })
            .unwrap_or_default();
        let captures = fb.captures.clone();
        let values = fb.capture_values.clone();
        let name = fb.name.clone();
        let mut mods = modifiers.clone();
        if !mods.iter().any(|m| m == "try") && matches!(&ty, Type::Fn { modifiers: tm, .. } if tm.iter().any(|m| m == "try")) {
            mods.push("try".into());
        }
        // a lambda in a generic body keeps the bounds in force there, so a call through a type parameter in it
        // resolves as in the body (D-82)
        let scope: Vec<(String, NamedT)> = self.fbs.iter().flat_map(|b| b.bounds.iter().cloned()).collect();
        let mut lf = fb.finish(line, Some(built), mods, effects, None, Some(ClosureDef { kind: kind.into(), captures }));
        lf.bounds = self.ir_bounds(&scope);
        self.prog.functions.push(lf);
        Ok(Expr::new(ExprKind::Closure { func: name, captures: values }, ty, line))
    }

    fn place_expr_tok(&mut self, t: &Token, u: Use) -> BResult<Expr> {
        let line = tok_line(t);
        let l = self.resolve(&t.text, line).ok_or_else(|| BuildError { line, message: format!("capture of `{}`, which is not a local", t.text) })?;
        let lt = self.local_ty(l);
        Ok(Expr::new(ExprKind::Place(Place::local(l), u), lt, line))
    }

    // ---- match and if ----------------------------------------------------------------------------------------

    pub fn match_parts(&mut self, n: N<'a>, _as_expr: bool) -> BResult<(Expr, Vec<Arm>)> {
        let kids = n.kids();
        let moving = kids.iter().take(3).any(|k| k.text_is("move"));
        let sn = kids.iter().filter_map(|k| k.node()).find(|c| c.name() == "expr" || c.name() == "place").unwrap();
        let scrutinee = if moving {
            match Self::bare(sn, "place") {
                Some(pl) => self.place_expr(pl, Use::Move)?,
                None => {
                    let e = self.expr(sn)?;
                    match e.kind {
                        ExprKind::Place(p, Use::Read) => Expr { kind: ExprKind::Place(p, Use::Move), ..e },
                        _ => e,
                    }
                }
            }
        } else {
            self.expr(sn)?
        };
        let st = scrutinee.ty.clone();
        let mut arms = Vec::new();
        for arm in n.child_nodes("matchArm") {
            self.fb().push_scope();
            let r = self.arm(arm, &st);
            let locals = self.fb().pop_scope();
            let mut a = r?;
            a.locals = locals;
            // an or-pattern `A | B => body` (9.8, X-345) is one arm per alternative, in order, sharing the body built
            // once: the alternatives bind nothing and take no guard, so whichever matches runs the same code
            let mut alts = Vec::new();
            for p in arm.child_nodes("pattern").into_iter().skip(1) {
                let mut b = a.clone();
                b.pattern = self.pattern(p, &st, false)?;
                alts.push(b);
            }
            arms.push(a);
            arms.extend(alts);
        }
        Ok((scrutinee, arms))
    }

    fn arm(&mut self, arm: N<'a>, st: &Type) -> BResult<Arm> {
        let pat = arm.find("pattern").unwrap();
        let pattern = self.pattern(pat, st, false)?;
        let ak = arm.kids();
        let guard = if ak.iter().any(|k| k.text_is("when")) {
            let g = ak.iter().filter_map(|k| k.node()).find(|c| c.name() == "expr").unwrap();
            Some(self.expr(g)?)
        } else {
            None
        };
        let body_node = ak.last().unwrap().node().unwrap();
        let body = if body_node.name() == "block" { ArmBody::Block(self.block(body_node)?) } else { ArmBody::Expr(self.expr_moved(body_node)?) };
        Ok(Arm { coverage_site: Some((pos_token(arm).0, pos_token(arm).1)), pattern, guard, locals: vec![], body })
    }

    fn if_expr(&mut self, n: N<'a>) -> BResult<Expr> {
        let line = line_of(n);
        let ty = self.node_ty(n);
        let kids = n.kids();
        let mut cond = self.seal_cond(kids[1].node().unwrap())?;
        let p = pos_token(kids[1].node().unwrap());
        cond.coverage_site = Some((p.0, p.1, 0));
        cond.source.push(self.source_point(kids[1].node().unwrap()));
        let then = self.block(kids[2].node().unwrap())?;
        let tail = kids[4].node().unwrap();
        let els = if tail.name() == "ifExpr" {
            let e = self.if_expr(tail)?;
            let el = e.line;
            Block { stmts: vec![Stmt { source: vec![], line: el, temps: vec![], kind: StmtKind::Give(e) }], line: el, ..Default::default() }
        } else {
            self.block(tail)?
        };
        let value = Expr::new(ExprKind::If { cond: bx(cond), then, els }, ty.clone(), line);
        Ok(self.coerce(value, &ty))
    }

    // ---- literals --------------------------------------------------------------------------------------------

    pub fn literal_tok(&mut self, tk: &'a Token, ty: Option<Type>) -> BResult<Expr> {
        let line = tok_line(tk);
        let t = |d: Type| match &ty {
            Some(x) if known(x) => value_ty(x),
            _ => d,
        };
        let text = tk.text.replace('_', "");
        let c = match tk.kind {
            Kind::Int => {
                let v = if text.len() > 2 && matches!(&text[..2], "0x" | "0X") {
                    i128::from_str_radix(&text[2..], 16)
                } else if text.len() > 2 && matches!(&text[..2], "0b" | "0B") {
                    i128::from_str_radix(&text[2..], 2)
                } else if text.len() > 2 && matches!(&text[..2], "0o" | "0O") {
                    i128::from_str_radix(&text[2..], 8)
                } else {
                    text.parse::<i128>()
                };
                let v = v.map_err(|e| BuildError { line, message: format!("integer literal {}: {e}", tk.text) })?;
                return Ok(Expr::new(ExprKind::Const(Const::Int(v)), t(int()), line));
            }
            Kind::Float => {
                if let Some(x) = text.strip_suffix("f32") {
                    let v: f32 = x.parse().map_err(|_| BuildError { line, message: format!("float literal {}", tk.text) })?;
                    return Ok(Expr::new(ExprKind::Const(Const::Float32(v.to_bits())), named("Float32"), line));
                }
                let v: f64 = text.parse().map_err(|_| BuildError { line, message: format!("float literal {}", tk.text) })?;
                return Ok(Expr::new(ExprKind::Const(Const::Float(v.to_bits())), named("Float"), line));
            }
            Kind::Dec => Const::Decimal(text.trim_end_matches('d').to_string()),
            Kind::Dur => {
                let (num, unit) = text.split_at(text.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(text.len()));
                let n: i64 = num.parse().map_err(|_| BuildError { line, message: format!("duration literal {}", tk.text) })?;
                let mult: i64 = match unit {
                    "ns" => 1,
                    "us" => 1_000,
                    "ms" => 1_000_000,
                    "s" => 1_000_000_000,
                    "min" => 60_000_000_000,
                    "h" => 3_600_000_000_000,
                    u => return err(line, format!("duration unit {u}")),
                };
                Const::Duration(n.checked_mul(mult).ok_or_else(|| BuildError { line, message: "duration literal out of range".into() })?)
            }
            Kind::Str => { let value = self.string_literal(tk, line)?; return Ok(self.coerce(value, &t(string()))); },
            Kind::Raw => Const::Str(tk.text[3..tk.text.len() - 3].to_string()),
            Kind::Bytes => Const::Bytes(unescape(&tk.text[2..tk.text.len() - 1]).into_bytes()),
            Kind::Kw => match tk.text.as_str() {
                "true" => Const::Bool(true),
                "false" => Const::Bool(false),
                "null" => Const::Null,
                w => return err(line, format!("keyword literal {w}")),
            },
            _ => return err(line, format!("literal {}", tk.text)),
        };
        let dt = match &c {
            Const::Decimal(_) => named("Decimal"),
            Const::Duration(_) => named("Duration"),
            Const::Str(_) => string(),
            Const::Bytes(_) => named("Bytes"),
            Const::Bool(_) => boolean(),
            Const::Null => null_t(),
            _ => unknown("literal"),
        };
        Ok(self.coerce(Expr::new(ExprKind::Const(c), t(dt.clone()), line), &t(dt)))
    }

    fn string_literal(&mut self, tk: &'a Token, line: u32) -> BResult<Expr> {
        let cs: Vec<char> = tk.text.chars().collect();
        let body: Vec<char> = cs[1..cs.len() - 1].to_vec();
        let mut parts: Vec<Part> = Vec::new();
        let mut lit = String::new();
        let mut i = 0;
        let mut hole = 0usize;
        while i < body.len() {
            let c = body[i];
            if c == '\\' && i + 1 < body.len() {
                lit.push(match body[i + 1] {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    o => o,
                });
                i += 2;
            } else if c == '$' && i + 1 < body.len() && body[i + 1] == '{' {
                let (mut depth, mut j) = (1, i + 2);
                while j < body.len() && depth > 0 {
                    if body[j] == '{' {
                        depth += 1;
                    } else if body[j] == '}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                let src: String = body[i + 2..j - 1].iter().collect();
                if !lit.is_empty() {
                    parts.push(Part::Lit(std::mem::take(&mut lit)));
                }
                let parsed = fortis_types::typer::expr::hole_tree_at(tk, hole, &src).ok_or_else(|| BuildError { line, message: format!("interpolation `{src}` does not parse") })?;
                hole += 1;
                let root = N::new(&parsed.root, &parsed.toks);
                let e = self.expr(root)?;
                parts.push(Part::Show(e));
                i = j;
            } else {
                lit.push(c);
                i += 1;
            }
        }
        if parts.is_empty() {
            return Ok(Expr::new(ExprKind::Const(Const::Str(lit)), string(), line));
        }
        if !lit.is_empty() {
            parts.push(Part::Lit(lit));
        }
        Ok(Expr::new(ExprKind::Interpolate(parts), string(), line))
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The arguments of an argument list: `arg`s, or the `constArg`s of a constant expression's call (a field default
/// `List.of(10, 20)`, a constant `Money.of(…)`), whose arguments were once dropped (defect D-22).
/// One step of a checked region (6.4, X-345): a value into a temporary, or a checked operation whose success binds
/// the temporary (the failure binding, the intrinsic, its operands, the line).
enum RegionStep {
    Value(LocalId, Expr),
    /// a checked operator: its result local, its failure local, the intrinsic, the operands, the line, and the
    /// operator's (line, column), which a test body's implied `or fail` records when it fails (14; D-1673)
    Checked(LocalId, LocalId, String, Expr, Expr, u32, (u32, u32)),
    /// a fallible step that is no operator's checked operation: its result local, its failure local, the outcome it
    /// evaluates, the line and the operator's (line, column); an arithmetic newtype's checked construction (6.9, X-1404)
    Fallible(LocalId, LocalId, Expr, u32, (u32, u32)),
}

/// The checked intrinsic of an operator on a region's type (6.4): `Int.add`, `Decimal.add`, and on a sized integer
/// type its own, `Int32.add` (X-1377).
fn checked_intrinsic(ty: &Type, op: &str) -> String {
    let f = match op {
        "+" => "add",
        "-" => "sub",
        "*" => "mul",
        "/" => "div",
        "%" => "rem",
        ">>" => "shiftRight",
        _ => "shiftLeft",
    };
    format!("{}.{f}", core_name(ty).unwrap_or("Int"))
}

/// The labels of a call's arguments, in order: a named argument's, or a bare local name's where it is a pun (after a
/// named argument, or anywhere in a class's generated constructor: `wanted` is `wanted: wanted`, 5.8, 9.2, X-345);
/// `None` for a positional argument or a spread.
fn arg_labels(args: &[N], constructor: bool) -> Vec<Option<String>> {
    let mut seen_named = false;
    let mut out = Vec::new();
    for a in args {
        let at = a.direct_tokens();
        if at.len() > 1 && at[0].kind == Kind::Lower && at[1].text == ":" {
            seen_named = true;
            out.push(Some(at[0].text.clone()));
        } else if let Some(p) = (seen_named || constructor).then(|| fortis_types::typer::expr::pun_name(*a)).flatten() {
            seen_named = true;
            out.push(Some(p.text.clone()));
        } else {
            out.push(None);
        }
    }
    out
}

fn arg_nodes<'a>(al: N<'a>) -> Vec<N<'a>> {
    let args = al.child_nodes("arg");
    if args.is_empty() {
        al.child_nodes("constArg")
    } else {
        args
    }
}

fn pos_token(n: N<'_>) -> (u32, u32) { let t = n.first_token().unwrap(); (t.line as u32, t.col as u32) }

#[cfg(test)]
mod capacity_tests {
    use super::*;

    #[test]
    fn each_type_writes_its_capacity_in_its_own_position() {
        let int = named("Int");
        assert_eq!(written_capacity(&named_args("Array", vec![int.clone(), named("#2")])), Some(2));
        // `Array[T].filled(v)` leaves the size to the expected type, never to its element type
        assert_eq!(written_capacity(&named_args("Array", vec![named("T")])), None);
        assert_eq!(written_capacity(&named_args("FixedList", vec![int.clone(), named("#0x3")])), Some(3));
        assert_eq!(written_capacity(&named_args("FixedMap", vec![int.clone(), int.clone(), named("#4")])), Some(4));
        assert_eq!(written_capacity(&named_args("FixedMap", vec![int.clone(), int])), None);
    }
}
