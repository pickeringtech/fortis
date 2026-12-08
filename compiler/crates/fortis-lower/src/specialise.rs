//! A generic function instantiated at a call, where no adapter can carry a function value across its boundary
//! without allocating (LR Appendix C.1; X-1323).
//!
//! A function value keeps the Rust form of the type it was made under (X-1254): `fn(T) T` takes `&T`, `fn(Int) Int`
//! takes `i64`. A value passed straight to a generic function, or returned straight from one, crosses in an adapter
//! closure, which allocates nothing. Two shapes have no such adapter. A function type nested inside another type
//! (`VariantMap[Op, fn(T) T]`, `List[fn(T) Int]?`, a tuple or a record of them) would need the whole container rebuilt,
//! which allocates and needs the closures owned; and text passed as `&str` to a value made over `T = String` would
//! need a copy for every call. At such a call the lowering instantiates the generic function at the call's types
//! instead: a copy of it, and of every lambda it makes, with the type parameters put in, so each value is made and
//! passed in its own form and nothing is allocated or copied. The copy keeps the function's source name (its label
//! goes on with `#inst<k>`, which `source_name` drops), so records and traces name it as the other backends do.
//!
//! A call that needs an instantiation the lowering cannot make (a method of a generic class, a function with
//! interface bounds, one the program did not write) is refused with `E-INT-001` where it is lowered, naming the
//! function (D-2100).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::callable::{self, Subst};

/// How many instantiations one program may make: a generic function that calls itself at a larger type each time
/// would make them without end.
const LIMIT: usize = 256;

/// Instantiate every generic function at each call that needs it, and point the call at the instantiation. A call
/// left needing one (`needs` still holds) is refused where it is lowered (`refusal`), so a test build marks only its
/// test unbuilt.
pub fn prepare(prog: &mut Program) {
    let candidates: HashMap<String, Function> = prog.functions.iter().filter(|f| candidate(f)).map(|f| (f.name.clone(), f.clone())).collect();
    if candidates.is_empty() {
        return;
    }
    let mut made: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut queue: Vec<usize> = (0..prog.functions.len()).rev().collect();
    while let Some(i) = queue.pop() {
        let Some(mut body) = prog.functions[i].body.take() else { continue };
        let mut defaults: Vec<Option<Expr>> = prog.functions[i].params.iter_mut().map(|p| p.default.take()).collect();
        let mut pending: Vec<(String, Subst, String)> = Vec::new();
        {
            let prog_ref: &Program = prog;
            let mut visit = |e: &mut Expr| {
                let ExprKind::Call { callee: Callee::Func(name), args } = &mut e.kind else { return };
                if !candidates.contains_key(name.as_str()) || made.len() >= LIMIT {
                    return;
                }
                let Some(g) = prog_ref.function(name) else { return };
                let Some(s) = needs(g, args, &e.ty, prog_ref) else { return };
                let key = (name.clone(), show_subst(&s));
                let inst = match made.get(&key) {
                    Some(n) => n.clone(),
                    None => {
                        let suffix = format!("#inst{}", made.len() + 1);
                        let n = format!("{name}{suffix}");
                        made.insert(key, n.clone());
                        pending.push((name.clone(), s, suffix));
                        n
                    }
                };
                *name = inst;
            };
            visit_block_mut(&mut body, &mut visit);
            for d in defaults.iter_mut().flatten() {
                visit_expr_mut(d, &mut visit);
            }
        }
        prog.functions[i].body = Some(body);
        for (p, d) in prog.functions[i].params.iter_mut().zip(defaults) {
            p.default = d;
        }
        for (name, s, suffix) in pending {
            for f in instantiate(prog, &candidates[&name], &s, &suffix) {
                prog.functions.push(f);
                queue.push(prog.functions.len() - 1);
            }
        }
    }
}

/// The refusal of a call of `g` that needs an instantiation the lowering does not make, for a function type nested
/// in another type (D-2100). One whose adapter would copy text keeps the adapter, which copies outside `noalloc` and
/// is refused inside it (`FnGen::adapts`).
pub fn refusal(caller: &Function, g: &Function, args: &[Arg], ty: &Type, prog: &Program) -> Option<String> {
    let (_, nested) = need(g, args, ty, prog)?;
    nested.then(|| format!(
        "`{}` passes `{}` a function value nested in another type, whose native form at this call is not the one `{}` declares, and native code instantiates only a generic function the program writes without interface bounds (D-2100); pass the function itself as a parameter, or declare the container over the concrete function type",
        caller.label, g.label, g.label))
}

/// A generic function the lowering may instantiate: a free function the program writes, with a body and no
/// interface bounds (a call through a bound names a trait that a concrete type need not implement), not observed.
fn candidate(f: &Function) -> bool {
    f.label.starts_with("function ") && f.written_in_program() && f.body.is_some() && f.bounds.is_empty() && f.observe.is_none() && !signature_params(f).is_empty()
}

/// The type parameters a function's signature names.
fn signature_params(f: &Function) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for p in &f.params {
        crate::type_params_in(&f.locals[p.local as usize].ty, &mut out);
    }
    crate::type_params_in(&f.ret, &mut out);
    out
}

/// A type with no type parameter and nothing unknown in it.
fn concrete(t: &Type) -> bool {
    let mut ps = BTreeSet::new();
    crate::type_params_in(t, &mut ps);
    ps.is_empty() && fortis_types::types::known(t)
}

/// The substitution at which a call of the generic function `g` must be instantiated, or `None` when its values
/// cross in their own forms or by an adapter (X-1254), or when the call does not fix every type parameter to a
/// concrete type that is not a function type.
pub fn needs(g: &Function, args: &[Arg], ty: &Type, prog: &Program) -> Option<Subst> {
    need(g, args, ty, prog).map(|(s, _)| s)
}

/// `needs`, and whether a function type nested in another type is why (rather than an adapter's copy of text).
fn need(g: &Function, args: &[Arg], ty: &Type, prog: &Program) -> Option<(Subst, bool)> {
    let names = signature_params(g);
    if names.is_empty() {
        return None;
    }
    let pairs: Vec<(Type, Type)> = args.iter().enumerate().filter_map(|(i, a)| {
        let p = g.params.iter().find(|p| p.name == a.param).or_else(|| g.params.get(i))?;
        Some((g.locals[p.local as usize].ty.clone(), a.value.ty.clone()))
    }).collect();
    // a `try` function's result is the success inside the call's `Outcome`
    let result = if g.is_try() { crate::types::args_of(ty).first().cloned().unwrap_or_else(|| ty.clone()) } else { ty.clone() };
    let mut s = Subst::new();
    for (d, a) in &pairs {
        callable::bind(d, a, &mut s);
    }
    callable::bind(&g.ret, &result, &mut s);
    s.retain(|k, _| names.contains(k));
    if names.iter().any(|n| !s.contains_key(n)) || !s.values().all(|t| concrete(t) && !matches!(strip(t), Type::Fn { .. })) {
        return None;
    }
    let found: Vec<Cross> = pairs.iter().map(|(d, a)| crosses(a, &Subst::new(), d, &s, prog)).chain([crosses(&g.ret, &s, &result, &Subst::new(), prog)]).collect();
    if found.iter().all(|c| *c == Cross::No) {
        return None;
    }
    let nested = found.contains(&Cross::Nested);
    Some((s, nested))
}

/// Why a value needs an instantiation to cross a generic boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cross {
    No,
    /// a function type nested in another type takes another form: no adapter reaches it
    Nested,
    /// the value's adapter would copy text for each call
    Copy,
}

/// Whether a value of type `have` (under `hs`) used where `want` (under `ws`) is expected needs an instantiation: a
/// function type nested in it takes another form, or, for a function value itself, its adapter would copy text.
fn crosses(have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program) -> Cross {
    let nested = |b: bool| if b { Cross::Nested } else { Cross::No };
    if let (Type::Fn { params: hp, ret: hr, .. }, Type::Fn { params: wp, ret: wr, .. }) = (strip(have), strip(want)) {
        if callable::differs(have, hs, want, ws, prog) && callable::adapter("__probe", have, hs, want, ws, prog, false, 0).is_some() {
            return Cross::No;
        }
        if callable::copies_text(have, hs, want, ws, prog) {
            return Cross::Copy;
        }
        // a function value whose own parameters or result hold a function type in another type
        return nested(hp.len() == wp.len() && (hp.iter().zip(wp).any(|(h, w)| nested_differs(h, hs, w, ws, prog)) || nested_differs(hr, hs, wr, ws, prog)));
    }
    nested(nested_differs(have, hs, want, ws, prog))
}

/// Whether a function type somewhere inside `have` (under `hs`) takes another Rust form than the one at the same place
/// inside `want` (under `ws`). A function type at the top is compared by its parameters' and result's insides only:
/// the adapter carries it.
fn nested_differs(have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program) -> bool {
    let inner = |h: &Type, w: &Type| match (strip(h), strip(w)) {
        (Type::Fn { .. }, Type::Fn { .. }) => callable::differs(h, hs, w, ws, prog) || nested_differs(h, hs, w, ws, prog),
        _ => nested_differs(h, hs, w, ws, prog),
    };
    match (strip(have), strip(want)) {
        (Type::Named(h), Type::Named(w)) | (Type::Dynamic(h), Type::Dynamic(w)) if h.name == w.name && h.args.len() == w.args.len() => h.args.iter().zip(&w.args).any(|(h, w)| inner(h, w)),
        (Type::Optional(h), Type::Optional(w)) => inner(h, w),
        (Type::Tuple(h), Type::Tuple(w)) if h.len() == w.len() => h.iter().zip(w).any(|(h, w)| inner(h, w)),
        (Type::Record(h), Type::Record(w)) => h.iter().any(|(n, h)| w.iter().find(|(m, _)| m == n).is_some_and(|(_, w)| inner(h, w))),
        (Type::Fn { params: hp, ret: hr, .. }, Type::Fn { params: wp, ret: wr, .. }) if hp.len() == wp.len() => hp.iter().zip(wp).any(|(h, w)| inner(h, w)) || inner(hr, wr),
        _ => false,
    }
}

/// A substitution as text, the key of one instantiation.
fn show_subst(s: &Subst) -> String {
    s.iter().map(|(k, t)| format!("{k}={}", t.show())).collect::<Vec<_>>().join(",")
}

/// The copy of `g` at `s`, and of every lambda its body makes, each renamed with `suffix`.
fn instantiate(prog: &Program, g: &Function, s: &Subst, suffix: &str) -> Vec<Function> {
    let mut names = vec![g.name.clone()];
    let mut at = 0;
    while at < names.len() {
        let f = if at == 0 { Some(g) } else { prog.function(&names[at]) };
        if let Some(b) = f.and_then(|f| f.body.as_ref()) {
            crate::visit_block(b, &mut |e| {
                if let ExprKind::Closure { func, .. } = &e.kind {
                    if !names.contains(func) {
                        names.push(func.clone());
                    }
                }
            });
        }
        at += 1;
    }
    let renamed: HashMap<String, String> = names.iter().map(|n| (n.clone(), format!("{n}{suffix}"))).collect();
    let mut out = Vec::new();
    for (k, n) in names.iter().enumerate() {
        let Some(f) = (if k == 0 { Some(g) } else { prog.function(n) }) else { continue };
        let mut f = f.clone();
        f.name = renamed[n].clone();
        f.label = format!("{}{suffix}", f.label);
        let sub = |t: &mut Type| *t = crate::subst_tparams(t, s);
        sub(&mut f.ret);
        f.locals.iter_mut().for_each(|l| sub(&mut l.ty));
        let mut visit = |e: &mut Expr| {
            sub(&mut e.ty);
            match &mut e.kind {
                ExprKind::Codec { target, .. } => sub(target),
                ExprKind::Closure { func, .. } => {
                    if let Some(r) = renamed.get(func.as_str()) {
                        *func = r.clone();
                    }
                }
                _ => {}
            }
        };
        if let Some(b) = &mut f.body {
            visit_block_mut(b, &mut visit);
        }
        for p in &mut f.params {
            if let Some(d) = &mut p.default {
                visit_expr_mut(d, &mut visit);
            }
        }
        out.push(f);
    }
    out
}

/// `crate::visit_block`, mutably: `f` sees every expression, outer before inner.
pub fn visit_block_mut(b: &mut Block, f: &mut dyn FnMut(&mut Expr)) {
    for d in &mut b.defers {
        visit_block_mut(d, f);
    }
    for s in &mut b.stmts {
        match &mut s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::Compound { value: e, .. } | StmtKind::Expr(e) | StmtKind::Discard(e) | StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) | StmtKind::Capture { value: e, .. } | StmtKind::Report { value: e, .. } => visit_expr_mut(e, f),
            StmtKind::Return(Some(e)) => visit_expr_mut(e, f),
            StmtKind::If { cond, then, els } => {
                visit_expr_mut(cond, f);
                visit_block_mut(then, f);
                if let Some(e) = els {
                    visit_block_mut(e, f);
                }
            }
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => visit_block_mut(body, f),
            StmtKind::For { source, body, .. } => {
                match source {
                    ForSource::Range { lo, hi, .. } => {
                        visit_expr_mut(lo, f);
                        visit_expr_mut(hi, f);
                    }
                    ForSource::Items(e) => visit_expr_mut(e, f),
                }
                visit_block_mut(body, f);
            }
            StmtKind::Match { scrutinee, arms } => {
                visit_expr_mut(scrutinee, f);
                arms.iter_mut().for_each(|a| visit_arm_mut(a, f));
            }
            StmtKind::Record { fields, .. } => fields.iter_mut().for_each(|(_, e)| visit_expr_mut(e, f)),
            StmtKind::Expect { cond, evidence, .. } => {
                visit_expr_mut(cond, f);
                if let Some((a, _, b)) = evidence {
                    visit_expr_mut(a, f);
                    visit_expr_mut(b, f);
                }
            }
            _ => {}
        }
    }
}

fn visit_arm_mut(a: &mut Arm, f: &mut dyn FnMut(&mut Expr)) {
    if let Some(g) = &mut a.guard {
        visit_expr_mut(g, f);
    }
    match &mut a.body {
        ArmBody::Expr(e) => visit_expr_mut(e, f),
        ArmBody::Block(b) => visit_block_mut(b, f),
    }
}

/// `crate::visit_expr`, mutably.
pub fn visit_expr_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    f(e);
    match &mut e.kind {
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
            visit_expr_mut(a, f);
            visit_expr_mut(b, f);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Temp { value: a, .. }
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. }
        | ExprKind::Codec { arg: a, .. } => visit_expr_mut(a, f),
        ExprKind::Call { callee, args } => {
            if let Callee::Value(v) = callee {
                visit_expr_mut(v, f);
            }
            args.iter_mut().for_each(|a| visit_expr_mut(&mut a.value, f));
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => fields.iter_mut().for_each(|(_, x)| visit_expr_mut(x, f)),
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => es.iter_mut().for_each(|x| visit_expr_mut(x, f)),
        ExprKind::Interpolate(parts) => parts.iter_mut().for_each(|p| {
            if let Part::Show(x) = p {
                visit_expr_mut(x, f)
            }
        }),
        ExprKind::Catch { value, handler, .. } => {
            visit_expr_mut(value, f);
            visit_block_mut(handler, f);
        }
        ExprKind::If { cond, then, els } => {
            visit_expr_mut(cond, f);
            visit_block_mut(then, f);
            visit_block_mut(els, f);
        }
        ExprKind::Match { scrutinee, arms } => {
            visit_expr_mut(scrutinee, f);
            arms.iter_mut().for_each(|a| visit_arm_mut(a, f));
        }
        ExprKind::Block(b) => visit_block_mut(b, f),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::{named, named_args};

    fn func(params: Vec<Type>, ret: Type) -> Type {
        Type::Fn { deferred: Default::default(), failures: None, param_modes: params.iter().map(|_| "read".to_string()).collect(), params, ret: Box::new(ret), kind: "fn".into(),
            modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![] }
    }

    fn t() -> Type {
        Type::TypeParam("T".into())
    }

    fn subst(x: Type) -> Subst {
        Subst::from([("T".to_string(), x)])
    }

    fn expr(kind: ExprKind, ty: Type) -> Expr {
        Expr { source: vec![], owner_args: vec![], test_fail_site: None, coverage_site: None, kind, ty, line: 3 }
    }

    fn local(name: &str, ty: Type) -> LocalDecl {
        LocalDecl { name: name.into(), ty, mutable: false, kind: LocalKind::Param, boxed: false }
    }

    /// `func run[T](fs: <param>, x: T) <ret> { return <body> }`
    fn generic(param: Type, ret: Type, body: Expr) -> Function {
        Function {
            name: "main::function run".into(), label: "function run".into(), module: "main".into(), body_module: None, source: vec![], line: 1,
            modifiers: vec![], effects: Effects::default(), observe: None, closure: None, bounds: vec![], ret,
            params: vec![Param { local: 0, name: "fs".into(), mode: Mode::Read, default: None }, Param { local: 1, name: "x".into(), mode: Mode::Read, default: None }],
            locals: vec![local("fs", param), local("x", t())],
            body: Some(Block { stmts: vec![Stmt::new(2, StmtKind::Return(Some(body)))], ..Block::default() }),
        }
    }

    fn arg(name: &str, ty: Type) -> Arg {
        Arg { param: name.into(), mode: Mode::Read, value: expr(ExprKind::Place(Place { local: 0, proj: vec![] }, Use::Read), ty) }
    }

    #[test]
    fn a_function_type_nested_in_another_type_crosses_when_its_forms_differ() {
        // X-1323, D-2099: no adapter reaches a function inside a container, an optional, a tuple or a record
        let prog = Program::default();
        let s = subst(named("Int"));
        let none = Subst::new();
        let shapes = |f: fn(Type) -> Type| (f(func(vec![named("Int")], named("Int"))), f(func(vec![t()], t())));
        for wrap in [
            (|x| named_args("List", vec![x])) as fn(Type) -> Type,
            |x| named_args("VariantMap", vec![named("Op"), x]),
            |x| Type::Optional(Box::new(named_args("List", vec![x]))),
            |x| Type::Optional(Box::new(x)),
            |x| Type::Tuple(vec![x, named("Int")]),
            |x| Type::Record(vec![("f".into(), x)]),
            // inside a direct callable's own parameter
            |x| func(vec![named_args("List", vec![x])], named("Int")),
        ] {
            let (have, want) = shapes(wrap);
            assert_eq!(crosses(&have, &none, &want, &s, &prog), Cross::Nested, "{}", want.show());
        }
        // at a class instantiation, both forms lend the value: nothing crosses
        let (have, want) = (named_args("List", vec![func(vec![named("Box")], named("Int"))]), named_args("List", vec![func(vec![t()], named("Int"))]));
        assert_eq!(crosses(&have, &none, &want, &subst(named("Box")), &prog), Cross::No);
    }

    #[test]
    fn a_direct_callable_crosses_only_when_its_adapter_would_copy_text() {
        let prog = Program::default();
        let none = Subst::new();
        // the adapter carries `fn(Int) Int` to `fn(T) Int`, allocating nothing
        assert_eq!(crosses(&func(vec![named("Int")], named("Int")), &none, &func(vec![t()], named("Int")), &subst(named("Int")), &prog), Cross::No);
        // a result made over `T = String` used as `fn(String) Int` would copy each call's text
        assert_eq!(crosses(&func(vec![t()], named("Int")), &subst(named("String")), &func(vec![named("String")], named("Int")), &none, &prog), Cross::Copy);
        // forms that agree cross as they are
        assert_eq!(crosses(&named("Int"), &none, &t(), &subst(named("Int")), &prog), Cross::No);
    }

    #[test]
    fn a_call_is_instantiated_at_the_types_it_fixes() {
        let prog = Program::default();
        let decl = named_args("List", vec![func(vec![t()], named("Int"))]);
        let g = generic(decl.clone(), named("Int"), expr(ExprKind::Const(Const::Int(1)), named("Int")));
        let ints = named_args("List", vec![func(vec![named("Int")], named("Int"))]);
        let s = needs(&g, &[arg("fs", ints.clone()), arg("x", named("Int"))], &named("Int"), &prog).unwrap();
        assert_eq!(show_subst(&s), "T=Int");
        assert_eq!(need(&g, &[arg("fs", ints), arg("x", named("Int"))], &named("Int"), &prog).map(|(_, n)| n), Some(true));
        // a call that leaves `T` open, or fixes it to a function type, is not instantiated
        assert_eq!(needs(&g, &[arg("fs", decl.clone())], &named("Int"), &prog), None);
        let fnlist = named_args("List", vec![func(vec![func(vec![], named("Int"))], named("Int"))]);
        assert_eq!(needs(&g, &[arg("fs", fnlist), arg("x", func(vec![], named("Int")))], &named("Int"), &prog), None);
        // a generic function with interface bounds is no candidate
        let mut bounded = g.clone();
        bounded.bounds.push(("T".into(), "Named".into(), vec![]));
        assert!(candidate(&g) && !candidate(&bounded));
    }

    #[test]
    fn an_instantiation_substitutes_every_type_and_renames_its_lambdas() {
        let decl = named_args("List", vec![func(vec![t()], named("Int"))]);
        let lambda_ty = func(vec![t()], named("Int"));
        let body = expr(ExprKind::Closure { func: "main::lambda@2:10".into(), captures: vec![] }, lambda_ty.clone());
        let g = generic(decl, lambda_ty.clone(), body);
        let mut lambda = generic(named("Int"), named("Int"), expr(ExprKind::Const(Const::Int(1)), named("Int")));
        lambda.name = "main::lambda@2:10".into();
        lambda.label = "lambda@2:10".into();
        lambda.locals = vec![local("item", t())];
        lambda.params = vec![Param { local: 0, name: "item".into(), mode: Mode::Read, default: None }];
        let prog = Program { functions: vec![g.clone(), lambda], ..Program::default() };
        let made = instantiate(&prog, &g, &subst(named("String")), "#inst1");
        let names: Vec<_> = made.iter().map(|f| (f.name.as_str(), f.label.as_str())).collect();
        assert_eq!(names, [("main::function run#inst1", "function run#inst1"), ("main::lambda@2:10#inst1", "lambda@2:10#inst1")]);
        assert_eq!(made[0].locals[0].ty.show(), "List[fn(read String) Int]");
        assert_eq!(made[0].ret.show(), "fn(read String) Int");
        let Some(StmtKind::Return(Some(e))) = made[0].body.as_ref().map(|b| &b.stmts[0].kind) else { panic!() };
        assert!(matches!(&e.kind, ExprKind::Closure { func, .. } if func == "main::lambda@2:10#inst1"));
        assert_eq!(e.ty.show(), "fn(read String) Int");
        assert_eq!(made[1].locals[0].ty.show(), "String");
        // the copy keeps the source name records and traces give it
        assert_eq!(crate::gen::source_name(&made[0]), "run");
    }

    #[test]
    fn the_mutable_walk_reaches_nested_calls() {
        let inner = expr(ExprKind::Call { callee: Callee::Func("main::function run".into()), args: vec![] }, named("Int"));
        let outer = expr(ExprKind::Binary(BinOp::Add, Box::new(expr(ExprKind::Const(Const::Int(1)), named("Int"))), Box::new(inner)), named("Int"));
        let mut b = Block { stmts: vec![Stmt::new(1, StmtKind::Expr(outer))], ..Block::default() };
        let mut seen = 0;
        visit_block_mut(&mut b, &mut |e| {
            if let ExprKind::Call { callee: Callee::Func(n), .. } = &mut e.kind {
                *n = format!("{n}#inst1");
                seen += 1;
            }
        });
        assert_eq!(seen, 1);
        let mut names = vec![];
        crate::visit_block(&b, &mut |e| if let ExprKind::Call { callee: Callee::Func(n), .. } = &e.kind { names.push(n.clone()) });
        assert_eq!(names, ["main::function run#inst1"]);
    }
}
