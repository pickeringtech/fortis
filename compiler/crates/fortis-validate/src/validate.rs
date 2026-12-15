//! The checks. Each walks the typed IR and reports violations under its registry id; none consults the checker:
//! the validator re-establishes every frontend-checked property from the IR alone (PROG-CMP-07).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use fortis_mir::model::*;
use fortis_types::types::{core_name, strip, NamedT, Type, COPYABLE_CONTAINERS, INSTANTIATION_BUDGET, NOT_COPYABLE, SELF_HOLDING_COPYABLE};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub check: &'static str,
    pub function: String,
    pub line: u32,
    pub message: String,
}

const HOST_IO: &[&str] = &["Console.print", "Network.resolve", "Clock.sleep", "Environment.get", "Process.run", "RawSql.execute"];
const NONDET: &[&str] = &["Random.below", "Clock.now", "Clock.elapsedSince"];
/// An empty `List`, `Map` or `Set` (`default()`) is no growth: it allocates nothing until its first element, as the
/// library states and both checkers' effect facts hold (C.3; D-3010).
const GROWTH: &[&str] = &[
    "List.of", "List.push", "Map.of", "Map.set", "Map.add", "Map.replace", "Set.of", "Set.add", "Set.replace", "String.from", "Builder.create", "Builder.append", "Builder.appendLine", "Builder.appendScalar",
    "Builder.finish", "Text.words", "Text.upper", "Text.lower", "Text.nfc", "Text.nfd", "List.iterate", "Array.filled",
];

/// The inline task storage, in bytes, that the v1 runtime host declares for a scope (Appendix C.3): none, so a
/// cooperative launch always boxes its future (SP-04-async, X-125).
const HOST_INLINE_TASK_STORAGE: usize = 0;

/// A named type's type arguments, a refinement's base's included.
fn type_args(t: &Type) -> Vec<Type> {
    match strip(t) {
        Type::Named(n) => n.args.clone(),
        Type::Refined { base, .. } => base.args.clone(),
        _ => Vec::new(),
    }
}

/// `t` with each type parameter `args` names replaced by its argument: a declaration's field type read at one
/// instantiation (6.11; X-1381).
fn put_args(t: &Type, args: &HashMap<String, Type>) -> Type {
    match t {
        Type::TypeParam(p) => args.get(p).cloned().unwrap_or_else(|| t.clone()),
        Type::Named(n) if n.args.is_empty() && args.contains_key(&n.name) => args[&n.name].clone(),
        Type::Named(n) => Type::Named(NamedT { args: n.args.iter().map(|a| put_args(a, args)).collect(), ..n.clone() }),
        Type::Refined { base, lo, hi, kind } => Type::Refined { base: NamedT { args: base.args.iter().map(|a| put_args(a, args)).collect(), ..base.clone() }, lo: *lo, hi: *hi, kind: kind.clone() },
        Type::Optional(i) => Type::Optional(Box::new(put_args(i, args))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| put_args(x, args)).collect()),
        Type::Record(fs) => Type::Record(fs.iter().map(|(k, x)| (k.clone(), put_args(x, args))).collect()),
        _ => t.clone(),
    }
}

pub fn type_name(t: &Type) -> Option<&str> {
    match strip(t) {
        Type::Named(n) => Some(n.name.as_str()),
        Type::Refined { base, .. } => Some(base.name.as_str()),
        _ => None,
    }
}

fn is_outcome(t: &Type) -> bool {
    core_name(strip(t)) == Some("Outcome")
}
fn is_optional(t: &Type) -> bool {
    matches!(strip(t), Type::Optional(_))
}

pub struct Ctx<'p> {
    pub prog: &'p Program,
    pub funcs: HashMap<&'p str, &'p Function>,
    pub types: HashMap<&'p str, &'p TypeDef>,
    pub out: Vec<Violation>,
}

impl<'p> Ctx<'p> {
    pub fn new(prog: &'p Program) -> Ctx<'p> {
        Ctx { prog, funcs: prog.functions.iter().map(|f| (f.name.as_str(), f)).collect(), types: prog.types.iter().map(|t| (t.name.as_str(), t)).collect(), out: vec![] }
    }

    fn v(&mut self, check: &'static str, f: &Function, line: u32, message: impl Into<String>) {
        self.out.push(Violation { check, function: f.name.clone(), line, message: message.into() });
    }

    /// Trivial values lower to `Copy` (the trivial table, 6.11): primitives; classes marked trivial; enums, newtypes,
    /// tuples, records and optionals whose parts are all trivial.
    pub fn trivial(&self, t: &Type) -> bool {
        self.trivial_seen(t, &mut Vec::new())
    }

    fn trivial_seen(&self, t: &Type, seen: &mut Vec<String>) -> bool {
        match strip(t) {
            Type::Optional(i) => self.trivial_seen(i, seen),
            Type::Tuple(ts) => ts.iter().all(|x| self.trivial_seen(x, seen)),
            Type::Record(fs) => fs.iter().all(|(_, x)| self.trivial_seen(x, seen)),
            Type::Named(_) | Type::Refined { .. } => {
                let n = type_name(t).unwrap_or("").to_string();
                if core_name(strip(t)).map_or(false, fortis_types::types::is_trivial_builtin) {
                    return true;
                }
                if seen.contains(&n) {
                    return false;
                }
                let d = match self.types.get(n.as_str()) {
                    Some(d) => *d,
                    None => return false,
                };
                seen.push(n);
                let r = match &d.kind {
                    TypeKind::Class { .. } => d.trivial,
                    TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| self.trivial_seen(ft, seen))),
                    TypeKind::Newtype { repr } => self.trivial_seen(repr, seen),
                    _ => false,
                };
                seen.pop();
                r
            }
            _ => false,
        }
    }

    /// A value that owns heap storage: anything not trivial except the inline containers, and a structure (an optional,
    /// a tuple, a record, a class, an enum or a newtype of the program) only through a part that owns some, as the
    /// checkers' `copy_allocates` judges a `copy` (6.11, C.3; D-1666); a recursive type owns heap storage.
    pub fn heap(&self, t: &Type) -> bool {
        self.heap_seen(t, &HashMap::new(), &mut Vec::new())
    }

    fn heap_seen(&self, t: &Type, args: &HashMap<String, Type>, seen: &mut Vec<String>) -> bool {
        if matches!(t, Type::Loan { .. }) {
            return false; // a loan owns nothing
        }
        match strip(t) {
            Type::TypeParam(p) => return args.get(p).map_or(false, |a| self.heap_seen(a, &HashMap::new(), seen)),
            Type::Unknown(_) | Type::Fn { .. } | Type::Loan { .. } => return false,
            Type::Optional(i) => return self.heap_seen(i, args, seen),
            Type::Tuple(ts) => return ts.iter().any(|x| self.heap_seen(x, args, seen)),
            Type::Record(fs) => return fs.iter().any(|(_, x)| self.heap_seen(x, args, seen)),
            _ => {}
        }
        let n = type_name(t).unwrap_or("").to_string();
        if matches!(n.as_str(), "Array" | "FixedList" | "FixedMap") || self.trivial(t) {
            return false;
        }
        let Some(d) = self.types.get(n.as_str()).copied() else { return true };
        if fortis_types::decls::is_standard(&d.module) {
            return true; // a library type that is not trivial (`String`, `List`) owns heap storage
        }
        if seen.contains(&n) {
            return true;
        }
        let targs = match strip(t) {
            Type::Named(nt) => nt.args.clone(),
            Type::Refined { base, .. } => base.args.clone(),
            _ => Vec::new(),
        };
        let inner: HashMap<String, Type> = d.type_params.iter().cloned().zip(targs.into_iter().map(|a| match &a {
            Type::TypeParam(p) => args.get(p).cloned().unwrap_or(a),
            _ => a,
        })).collect();
        seen.push(n);
        let r = match &d.kind {
            TypeKind::Class { fields } => fields.iter().any(|f| self.heap_seen(&f.ty, &inner, seen)),
            TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, ft)| self.heap_seen(ft, &inner, seen))),
            TypeKind::Newtype { repr } => self.heap_seen(repr, &inner, seen),
            _ => true,
        };
        seen.pop();
        r
    }

    /// `copy` is permitted (6.11): a declared type by its declaration's judgement at copyable type arguments, and a
    /// generic one at its own arguments too, its fields, payloads or representation judged with them put in, as the
    /// checkers judge an instantiation (X-1381, D-2556). A type that reaches the same instantiation again through its
    /// fields, or a chain longer than the instantiation budget, is not copyable (6.11, 6.10).
    fn copyable(&self, t: &Type) -> bool {
        self.copyable_seen(t, &mut Vec::new())
    }

    fn copyable_seen(&self, t: &Type, seen: &mut Vec<String>) -> bool {
        match strip(t) {
            Type::Named(_) | Type::Refined { .. } => {
                let n = type_name(t).unwrap_or("");
                if matches!(n, "Shared" | "Weak" | "Mutex" | "Failure" | "Task" | "Must" | "File") {
                    return false;
                }
                let Some(d) = self.types.get(n).copied() else {
                    // a core type: the "not copyable" list, and a container by its elements (6.11)
                    if NOT_COPYABLE.contains(&n) {
                        return false;
                    }
                    return !COPYABLE_CONTAINERS.contains(&n) || type_args(t).iter().filter(|a| !matches!(a, Type::Named(x) if x.name.starts_with('#'))).all(|a| self.copyable_seen(a, seen));
                };
                if d.trivial {
                    return true;
                }
                if !d.copyable_at_arguments {
                    return false;
                }
                if d.type_params.is_empty() {
                    return true;
                }
                let key = format!("{:?}", strip(t));
                if seen.contains(&key) {
                    return SELF_HOLDING_COPYABLE;
                }
                if seen.len() >= INSTANTIATION_BUDGET {
                    return false;
                }
                let args: HashMap<String, Type> = d.type_params.iter().cloned().zip(type_args(t)).collect();
                seen.push(key);
                let r = match &d.kind {
                    TypeKind::Class { fields } => fields.iter().all(|f| self.copyable_seen(&put_args(&f.ty, &args), seen)),
                    TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| self.copyable_seen(&put_args(ft, &args), seen))),
                    TypeKind::Newtype { repr } => self.copyable_seen(&put_args(repr, &args), seen),
                    _ => true,
                };
                seen.pop();
                r
            }
            Type::Optional(i) => self.copyable_seen(i, seen),
            _ => true,
        }
    }
}

// ---- generic traversal ------------------------------------------------------------------------------------------

pub fn walk_block<'a>(b: &'a Block, f: &mut dyn FnMut(Node<'a>)) {
    f(Node::Block(b));
    for d in &b.defers {
        walk_block(d, f);
    }
    for s in &b.stmts {
        walk_stmt(s, f);
    }
}

#[derive(Clone, Copy)]
pub enum Node<'a> {
    Block(&'a Block),
    Stmt(&'a Stmt),
    Expr(&'a Expr),
}

pub fn walk_stmt<'a>(s: &'a Stmt, f: &mut dyn FnMut(Node<'a>)) {
    f(Node::Stmt(s));
    match &s.kind {
        StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => walk_expr(init, f),
        StmtKind::Assign { value, .. } | StmtKind::Compound { value, .. } => walk_expr(value, f),
        StmtKind::Expr(e) | StmtKind::Discard(e) | StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) => walk_expr(e, f),
        StmtKind::Return(e) => {
            if let Some(e) = e {
                walk_expr(e, f)
            }
        }
        StmtKind::If { cond, then, els } => {
            walk_expr(cond, f);
            walk_block(then, f);
            if let Some(b) = els {
                walk_block(b, f);
            }
        }
        StmtKind::Loop { body, .. } => walk_block(body, f),
        StmtKind::For { source, body, .. } => {
            match source {
                ForSource::Range { lo, hi, .. } => {
                    walk_expr(lo, f);
                    walk_expr(hi, f);
                }
                ForSource::Items(e) => walk_expr(e, f),
            }
            walk_block(body, f);
        }
        StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => walk_block(b, f),
        StmtKind::Defer(_) => {}
        StmtKind::Match { scrutinee, arms } => {
            walk_expr(scrutinee, f);
            walk_arms(arms, f);
        }
        StmtKind::Capture { value, .. } => walk_expr(value, f),
        StmtKind::Record { fields, .. } => fields.iter().for_each(|(_, e)| walk_expr(e, f)),
        StmtKind::Report { value, .. } => walk_expr(value, f),
        StmtKind::Expect { cond, evidence, .. } => {
            walk_expr(cond, f);
            if let Some((a, _, b)) = evidence {
                walk_expr(a, f);
                walk_expr(b, f);
            }
        }
        StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Drop(_) => {}
    }
}

fn walk_arms<'a>(arms: &'a [Arm], f: &mut dyn FnMut(Node<'a>)) {
    for a in arms {
        if let Some(g) = &a.guard {
            walk_expr(g, f);
        }
        match &a.body {
            ArmBody::Expr(e) => walk_expr(e, f),
            ArmBody::Block(b) => walk_block(b, f),
        }
    }
}

pub fn walk_expr<'a>(e: &'a Expr, f: &mut dyn FnMut(Node<'a>)) {
    f(Node::Expr(e));
    match &e.kind {
        ExprKind::Const(_) | ExprKind::Place(..) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Codec { arg: a, .. }
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. }
        | ExprKind::Temp { value: a, .. } => walk_expr(a, f),
        ExprKind::Call { callee, args } => {
            if let Callee::Value(v) = callee {
                walk_expr(v, f);
            }
            args.iter().for_each(|a| walk_expr(&a.value, f));
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => fields.iter().for_each(|(_, x)| walk_expr(x, f)),
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => es.iter().for_each(|x| walk_expr(x, f)),
        ExprKind::Interpolate(parts) => parts.iter().for_each(|p| {
            if let Part::Show(x) = p {
                walk_expr(x, f)
            }
        }),
        ExprKind::Catch { value, handler, .. } => {
            walk_expr(value, f);
            walk_block(handler, f);
        }
        ExprKind::If { cond, then, els } => {
            walk_expr(cond, f);
            walk_block(then, f);
            walk_block(els, f);
        }
        ExprKind::Match { scrutinee, arms } => {
            walk_expr(scrutinee, f);
            walk_arms(arms, f);
        }
        ExprKind::Block(b) => walk_block(b, f),
    }
}

/// Every place an expression tree uses, with its use.
fn places_in_expr(e: &Expr) -> Vec<(&Place, Use)> {
    let mut out = Vec::new();
    walk_expr(e, &mut |n| {
        if let Node::Expr(x) = n {
            if let ExprKind::Place(p, u) = &x.kind {
                out.push((p, *u));
            }
        }
    });
    out
}

fn mentions(s: &Stmt, l: LocalId) -> bool {
    let mut hit = false;
    walk_stmt(s, &mut |n| match n {
        Node::Expr(x) => {
            if let ExprKind::Place(p, _) = &x.kind {
                if p.local == l {
                    hit = true;
                }
            }
        }
        Node::Stmt(st) => match &st.kind {
            StmtKind::Assign { place, .. } | StmtKind::Compound { place, .. } if place.local == l => hit = true,
            _ => {}
        },
        _ => {}
    });
    hit
}

/// A block (or arm) whose every path ends in `return`, `fail` or `recover` (or another exit).
pub fn terminates(b: &Block) -> bool {
    match b.stmts.last() {
        None => false,
        Some(s) => stmt_terminates(s),
    }
}

fn stmt_terminates(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Recover(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Give(_) => true,
        StmtKind::Expr(e) | StmtKind::Discard(e) => matches!(e.kind, ExprKind::Fail(_)) || type_name(&e.ty) == Some("Never"),
        StmtKind::If { then, els: Some(e), .. } => terminates(then) && terminates(e),
        StmtKind::Block(b) => terminates(b),
        StmtKind::Match { arms, .. } => !arms.is_empty() && arms.iter().all(|a| match &a.body {
            ArmBody::Block(b) => terminates(b),
            ArmBody::Expr(e) => matches!(e.kind, ExprKind::Fail(_)),
        }),
        StmtKind::Loop { body, .. } => !contains_break(body),
        _ => false,
    }
}

fn contains_break(b: &Block) -> bool {
    let mut hit = false;
    walk_block(b, &mut |n| {
        if let Node::Stmt(s) = n {
            if matches!(s.kind, StmtKind::Break(_)) {
                hit = true;
            }
        }
    });
    hit
}

// ---- the checks -------------------------------------------------------------------------------------------------

pub fn run(ctx: &mut Ctx) {
    run_selected(ctx, &|_| true)
}

/// `run` over the entities `keep` selects by the name their violations carry: a function's `module::name`, a type's
/// `type module::name`, an `implement` block's `type Target` (D-2262). Every violation names the function or type
/// whose own check found it (that check reads other functions and types without validating them), so the result is
/// `run`'s, filtered by `keep`.
pub fn run_selected(ctx: &mut Ctx, keep: &dyn Fn(&str) -> bool) {
    let prog = ctx.prog;
    // an `implement` block whose target the assembled program lacks: its methods could never be reached (9.5, X-180)
    for imp in &prog.impls {
        let anchor = Function { name: format!("type {}", imp.target), label: String::new(), module: String::new(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
        if keep(&anchor.name) {
            ctx.v("implement-target", &anchor, 0, format!("`implement {} for {}`: the program has no type `{}` to fold the block into", imp.iface, imp.target, imp.target));
        }
    }
    types(ctx, keep);
    for f in &prog.functions {
        if keep(&f.name) {
            function(ctx, f);
        }
    }
    ctx.out.retain(|v| keep(&v.function));
    ctx.out.sort();
    ctx.out.dedup();
}

/// Type-level rows: the trivial table, one lifetime parameter, mixin conflicts and requirements, interface
/// substitutability.
fn types(ctx: &mut Ctx, keep: &dyn Fn(&str) -> bool) {
    let prog = ctx.prog;
    for t in &prog.types {
        let anchor = Function { name: format!("type {}::{}", t.module, t.name), label: String::new(), module: t.module.clone(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
        if !keep(&anchor.name) {
            continue;
        }
        if t.trivial {
            if let TypeKind::Class { fields } = &t.kind {
                for fd in fields {
                    if !ctx.trivial(&fd.ty) {
                        ctx.v("C1.trivial", &anchor, 0, format!("trivial class {} has the non-trivial field `{}: {}`", t.name, fd.name, fd.ty.show()));
                    }
                }
            }
            if let TypeKind::Enum { variants } = &t.kind {
                for v in variants {
                    for (n, ft) in &v.fields {
                        if !ctx.trivial(ft) {
                            ctx.v("C1.trivial", &anchor, 0, format!("trivial enum {} has the non-trivial payload `{}.{n}: {}`", t.name, v.name, ft.show()));
                        }
                    }
                }
            }
        }
        if !t.lifetimes.is_empty() {
            ctx.v("C1.standard-loans", &anchor, 0, format!("type {} declares a lifetime parameter; only the standard views and cursors store a loan (Appendix C.1, X-137)", t.name));
        }
        let mut seen = HashSet::new();
        for (m, _) in &t.methods {
            if !seen.insert(m.clone()) {
                ctx.v("C1.mixin", &anchor, 0, format!("{} receives method `{m}` twice (a mixin conflict)", t.name));
            }
        }
        for mx in &t.mixins {
            if let Some(TypeKind::Mixin { requires, .. }) = ctx.types.get(mx.as_str()).map(|d| &d.kind) {
                for r in requires.clone() {
                    let has = t.methods.iter().any(|(m, _)| *m == r) || matches!(&t.kind, TypeKind::Class { fields } if fields.iter().any(|fd| fd.name == r));
                    if !has {
                        ctx.v("C1.mixin", &anchor, 0, format!("{} uses mixin {mx}, which requires `{r}`", t.name));
                    }
                }
            }
        }
        for iname in &t.implements {
            let methods = match ctx.types.get(iname.as_str()).map(|d| &d.kind) {
                Some(TypeKind::Interface { methods }) => methods.clone(),
                _ => continue,
            };
            for (m, mods) in methods {
                let fname = match t.methods.iter().find(|(x, _)| *x == m) {
                    Some((_, f)) => f.clone(),
                    None => continue,
                };
                let f = match ctx.funcs.get(fname.as_str()) {
                    Some(f) => *f,
                    None => continue,
                };
                if mods.iter().any(|x| x == "pure") {
                    for e in ["io", "mutate", "nondet", "block", "suspend"] {
                        if f.effects.has(e) {
                            ctx.v("C1.interface", f, f.line, format!("{}.{m} has `{e}` but {iname}.{m} is pure: an implementation may not exceed its interface", t.name));
                        }
                    }
                }
                if !mods.iter().any(|x| x == "try") && f.is_try() {
                    ctx.v("C1.interface", f, f.line, format!("{}.{m} is `try` but {iname}.{m} is not", t.name));
                }
            }
        }
    }
}

struct Walk<'f> {
    f: &'f Function,
    /// the path of block ids declaring each local
    decl: HashMap<LocalId, Vec<usize>>,
    path: Vec<usize>,
    next_block: usize,
    loops: Vec<Option<String>>,
    in_value_block: usize,
    in_catch: usize,
}

fn function(ctx: &mut Ctx, f: &Function) {
    let body = match &f.body {
        Some(b) => b,
        None => return,
    };
    // ---- wf.locals: every local referenced exists; each is declared by at most one block
    let n = f.locals.len() as LocalId;
    let mut declared: HashMap<LocalId, usize> = HashMap::new();
    walk_block(body, &mut |node| {
        if let Node::Block(b) = node {
            for l in &b.locals {
                *declared.entry(*l).or_insert(0) += 1;
            }
        }
    });
    for (l, c) in &declared {
        if *c > 1 {
            ctx.v("wf.locals", f, f.line, format!("local _{l} is declared by {c} blocks"));
        }
    }
    let mut bad_locals = Vec::new();
    walk_block(body, &mut |node| match node {
        Node::Expr(e) => {
            if let ExprKind::Place(p, _) = &e.kind {
                if p.local >= n {
                    bad_locals.push((e.line, p.local));
                }
            }
        }
        Node::Stmt(s) => match &s.kind {
            StmtKind::Let { local, .. } if *local >= n => bad_locals.push((s.line, *local)),
            StmtKind::Assign { place, .. } | StmtKind::Compound { place, .. } if place.local >= n => bad_locals.push((s.line, place.local)),
            _ => {}
        },
        _ => {}
    });
    for (line, l) in bad_locals {
        ctx.v("wf.locals", f, line, format!("local _{l} is not declared (the function has {n})"));
    }
    if declared.keys().any(|l| *l >= n) {
        ctx.v("wf.locals", f, f.line, "a block declares a local the function does not have");
        return;
    }
    // ---- wf.calls and per-expression checks
    let mut w = Walk { f, decl: HashMap::new(), path: vec![], next_block: 0, loops: vec![], in_value_block: 0, in_catch: 0 };
    for p in &f.params {
        w.decl.insert(p.local, vec![]);
    }
    if let Some(c) = &f.closure {
        for cd in &c.captures {
            w.decl.insert(cd.local, vec![]);
        }
    }
    block(ctx, &mut w, body);
    effects(ctx, f, body);
    lambda_kind(ctx, f, body);
    observation(ctx, f, body);
    use_after_move(ctx, f, body);
    noalloc(ctx, f, body);
    cleanup_effects(ctx, f, body);
    async_rows(ctx, f, body);
}

fn block(ctx: &mut Ctx, w: &mut Walk, b: &Block) {
    let id = w.next_block;
    w.next_block += 1;
    w.path.push(id);
    for l in &b.locals {
        w.decl.insert(*l, w.path.clone());
    }
    for d in &b.defers {
        block(ctx, w, d);
    }
    for (i, s) in b.stmts.iter().enumerate() {
        stmt(ctx, w, s);
        exclusive_loan(ctx, w.f, b, i);
    }
    // C1.try: a Failure held by a local of this block is consumed in it, never dropped
    for l in &b.locals {
        let d = &w.f.locals[*l as usize];
        if type_name(&d.ty) == Some("Failure") && d.kind != LocalKind::Temp {
            let consumed = b.stmts.iter().any(|s| consumes(s, *l));
            if !consumed {
                ctx.v("C1.try", w.f, b.line, format!("the Failure in `{}` is dropped at the end of its block (no Drop of a live Failure is emitted)", d.name));
            }
        }
    }
    w.path.pop();
}

/// The statement moves, reports, fails with, returns or propagates the local.
fn consumes(s: &Stmt, l: LocalId) -> bool {
    let mut hit = false;
    walk_stmt(s, &mut |n| match n {
        Node::Expr(e) => match &e.kind {
            ExprKind::Place(p, Use::Move) if p.local == l => hit = true,
            ExprKind::Place(p, _) if p.local == l => hit = true,
            _ => {}
        },
        _ => {}
    });
    hit
}

fn stmt(ctx: &mut Ctx, w: &mut Walk, s: &Stmt) {
    let f = w.f;
    match &s.kind {
        StmtKind::Let { local, init } => {
            identity(ctx, f, &init.ty, &f.local(*local).ty, s.line);
            expr(ctx, w, init);
            // C1.read-loan: a local holding a loan of a place lives no longer than that place's block
            if let ExprKind::Place(p, Use::Alias | Use::Editable) = &init.kind {
                if let (Some(lp), Some(op)) = (w.decl.get(local), w.decl.get(&p.local)) {
                    if !lp.starts_with(op) {
                        ctx.v("C1.read-loan", f, s.line, format!("`{}` holds a loan of `{}` beyond the block that owns it", f.local(*local).name, f.local(p.local).name));
                    }
                }
            }
            // C1.try: an outcome bound and never used is dropped
            if is_outcome(&init.ty) && f.local(*local).kind != LocalKind::Temp {
                // checked by the enclosing block's statements after this one
            }
            shared_dup(ctx, f, init, s.line);
        }
        StmtKind::LetPattern { pattern, init } => {
            expr(ctx, w, init);
            pattern_check(ctx, f, pattern, &init.ty, s.line);
        }
        StmtKind::Assign { place, value, .. } => {
            if place.proj.is_empty() { identity(ctx, f, &value.ty, &f.local(place.local).ty, s.line); }
            expr(ctx, w, value);
            shared_dup(ctx, f, value, s.line);
        }
        StmtKind::Compound { value, .. } => expr(ctx, w, value),
        StmtKind::Expr(e) => {
            expr(ctx, w, e);
            if is_outcome(&e.ty) && !matches!(e.kind, ExprKind::Catch { .. } | ExprKind::OrFail(_) | ExprKind::OrRecover(..)) {
                ctx.v("C1.try", f, s.line, "an outcome is dropped at the end of its statement (or fail, recover, catch or match it)");
            }
        }
        StmtKind::Discard(e) => {
            expr(ctx, w, e);
            if is_outcome(&e.ty) {
                ctx.v("C1.try", f, s.line, "`discard` of an outcome: a linear value is consumed, never discarded");
            }
        }
        StmtKind::If { cond, then, els } => {
            expr(ctx, w, cond);
            block(ctx, w, then);
            if let Some(b) = els {
                block(ctx, w, b);
            }
        }
        StmtKind::Loop { label, body } => {
            w.loops.push(label.clone());
            block(ctx, w, body);
            w.loops.pop();
        }
        StmtKind::For { label, binding, source, body } => {
            match source {
                ForSource::Range { lo, hi, .. } => {
                    expr(ctx, w, lo);
                    expr(ctx, w, hi);
                }
                ForSource::Items(e) => expr(ctx, w, e),
            }
            if let Some(b) = binding {
                w.decl.insert(*b, w.path.clone());
            }
            w.loops.push(label.clone());
            block(ctx, w, body);
            w.loops.pop();
        }
        StmtKind::Break(l) | StmtKind::Continue(l) => {
            let ok = match l {
                None => !w.loops.is_empty(),
                Some(l) => w.loops.iter().any(|x| x.as_deref() == Some(l.as_str())),
            };
            if !ok {
                ctx.v("wf.control", f, s.line, format!("`break`/`continue` outside a loop{}", l.as_ref().map_or(String::new(), |l| format!(" labelled `{l}`"))));
            }
        }
        StmtKind::Return(e) => {
            if let Some(e) = e {
                expr(ctx, w, e);
                identity(ctx, f, &e.ty, &f.ret, s.line);
                from_return(ctx, f, e, s.line);
            }
        }
        StmtKind::Give(e) => {
            expr(ctx, w, e);
            if w.in_value_block == 0 {
                ctx.v("wf.control", f, s.line, "`give` outside a block expression");
            }
        }
        StmtKind::Recover(e) => {
            expr(ctx, w, e);
            if w.in_catch == 0 {
                ctx.v("wf.control", f, s.line, "`recover` outside a `catch` block");
            }
        }
        StmtKind::Fail(e) => expr(ctx, w, e),
        StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => block(ctx, w, b),
        StmtKind::Defer(_) | StmtKind::Drop(_) => {}
        StmtKind::Match { scrutinee, arms } => {
            expr(ctx, w, scrutinee);
            match_arms(ctx, w, scrutinee, arms, false);
        }
        StmtKind::Capture { value, .. } => expr(ctx, w, value),
        StmtKind::Record { fields, .. } => fields.iter().for_each(|(_, e)| expr(ctx, w, e)),
        StmtKind::Report { value, bind } => {
            expr(ctx, w, value);
            if let Some(b) = bind {
                w.decl.insert(*b, w.path.clone());
            }
        }
        StmtKind::Expect { cond, evidence, .. } => {
            expr(ctx, w, cond);
            if let Some((a, _, b)) = evidence {
                expr(ctx, w, a);
                expr(ctx, w, b);
            }
        }
    }
}

fn match_arms(ctx: &mut Ctx, w: &mut Walk, scrutinee: &Expr, arms: &[Arm], value: bool) {
    let f = w.f;
    // a match over `move p`, over `copy p` (a duplicate of its own, which its bindings own as a fresh value's do: 7.5,
    // 9.8; D-2571, D-2811, D-2816) or over a fresh value owns what it binds
    let moving = matches!(scrutinee.kind, ExprKind::Place(_, Use::Move | Use::Copy)) || !matches!(scrutinee.kind, ExprKind::Place(..));
    for a in arms {
        pattern_check(ctx, f, &a.pattern, &scrutinee.ty, scrutinee.line);
        for l in &a.locals {
            w.decl.insert(*l, w.path.clone());
        }
        if let Some(g) = &a.guard {
            expr(ctx, w, g);
        }
        match &a.body {
            ArmBody::Expr(e) => expr(ctx, w, e),
            ArmBody::Block(b) => {
                if value {
                    w.in_value_block += 1;
                }
                block(ctx, w, b);
                if value {
                    w.in_value_block -= 1;
                }
            }
        }
        // C1.match: the bindings of a match over a borrowed scrutinee are loans; none is moved out
        if !moving {
            let bound: Vec<LocalId> = a.locals.iter().copied().filter(|l| ctx.heap(&f.local(*l).ty)).collect();
            let mut moved_out = Vec::new();
            let mut check = |e: &Expr| {
                for (p, u) in places_in_expr(e) {
                    if u == Use::Move && p.proj.is_empty() && bound.contains(&p.local) {
                        moved_out.push(p.local);
                    }
                }
            };
            match &a.body {
                ArmBody::Expr(e) => check(e),
                ArmBody::Block(b) => walk_block(b, &mut |n| {
                    if let Node::Expr(e) = n {
                        if let ExprKind::Place(p, Use::Move) = &e.kind {
                            if p.proj.is_empty() && bound.contains(&p.local) {
                                moved_out.push(p.local);
                            }
                        }
                    }
                }),
            }
            for l in moved_out {
                ctx.v("C1.match", f, scrutinee.line, format!("`{}` is bound by a match over a borrowed value and moved out of it", f.local(l).name));
            }
        }
    }
}

// D-592: even a malformed typed IR cannot exchange two declarations of one spelling.
// This is a nominal check, not a second inference pass over generics or refinements.
fn identity(ctx: &mut Ctx, f: &Function, have: &Type, want: &Type, line: u32) {
    let why = fortis_types::literals::origin_clash(have, want);
    if !why.is_empty() { ctx.v("wf.calls", f, line, format!("type identity: {why}")); }
}

fn pattern_check(ctx: &mut Ctx, f: &Function, p: &Pattern, t: &Type, line: u32) {
    match p {
        Pattern::Null | Pattern::Present(_) if is_outcome(t) => ctx.v("C1.optional", f, line, format!("an absence pattern on an outcome ({})", t.show())),
        Pattern::Success(_) | Pattern::Failure(_) if is_optional(t) => ctx.v("C1.optional", f, line, format!("an outcome pattern on an optional ({})", t.show())),
        _ => {}
    }
}

fn expr(ctx: &mut Ctx, w: &mut Walk, e: &Expr) {
    let f = w.f;
    match &e.kind {
        ExprKind::Place(p, Use::Copy) => {
            let t = &e.ty;
            if !ctx.copyable(t) {
                ctx.v("C1.copy", f, e.line, format!("`copy` of `{}`: {} is not copyable", f.local(p.local).name, t.show()));
            } else if ctx.heap(t) && !f.effects.has("alloc") {
                ctx.v("C1.copy", f, e.line, format!("`copy` of a heap-owning {} allocates, but the summary has no `alloc`", t.show()));
            }
            if type_name(t) == Some("Shared") || type_name(t) == Some("Weak") {
                ctx.v("C1.shared", f, e.line, "a Shared handle is duplicated only by `retain` (7.8)");
            }
        }
        ExprKind::Call { callee, args } => {
            match callee {
                Callee::Func(n) => {
                    if let Some(callee) = ctx.funcs.get(n.as_str()).copied() {
                        for (a, p) in args.iter().zip(&callee.params) {
                            identity(ctx, f, &a.value.ty, &callee.local(p.local).ty, e.line);
                        }
                        identity(ctx, f, &callee.ret, &e.ty, e.line);
                    } else {
                        ctx.v("wf.calls", f, e.line, format!("call of `{n}`, which the program does not define"));
                    }
                }
                Callee::Value(v) => expr(ctx, w, v),
                _ => {}
            }
            for a in args {
                expr(ctx, w, &a.value);
                if a.mode == Mode::Owned {
                    shared_dup(ctx, f, &a.value, e.line);
                }
            }
            return;
        }
        ExprKind::Construct { ty, fields } => {
            match ctx.types.get(ty.as_str()).copied() {
                None => ctx.v("wf.calls", f, e.line, format!("construction of `{ty}`, which the program does not define")),
                Some(d) => {
                    // The checked LocalPath literal conversion constructs its private value. Reprove the
                    // exact constant here; arbitrary private construction is still refused (Platform 4.1).
                    let local_literal = d.module == "fortis.http.server" && d.name == "LocalPath"
                        && matches!(fields.as_slice(), [(name, value)] if name == "value"
                            && matches!(&value.kind, ExprKind::Const(Const::Str(s)) if fortis_types::http::local_path_text(s)));
                    // C1.class: every other class built outside its module has every field visible there.
                    if d.module != f.lexical_module() && !local_literal {
                        if let TypeKind::Class { fields: fds } = &d.kind {
                            for fd in fds {
                                if !fd.exported {
                                    ctx.v("C1.class", f, e.line, format!("{ty} is constructed outside {} but its field `{}` is not exported", d.module, fd.name));
                                }
                            }
                        }
                    }
                }
            }
            for (_, x) in fields {
                expr(ctx, w, x);
                shared_dup(ctx, f, x, e.line);
            }
            return;
        }
        ExprKind::Variant { ty, .. } | ExprKind::MakeFailure { ty, .. } => {
            if !ctx.types.contains_key(ty.as_str()) {
                ctx.v("wf.calls", f, e.line, format!("`{ty}` is not defined by the program"));
            }
        }
        ExprKind::Wrap { ty, value } => {
            // C1.newtype: a refined newtype is built from a constant within its refinement or from `validate`
            if let Some(TypeKind::Newtype { repr: Type::Refined { lo, hi, .. } }) = ctx.types.get(ty.as_str()).map(|d| &d.kind) {
                match &value.kind {
                    ExprKind::Const(Const::Int(n)) => {
                        if lo.map_or(false, |l| *n < l) || hi.map_or(false, |h| *n > h) {
                            ctx.v("C1.newtype", f, e.line, format!("{ty}({n}) lies outside its refinement"));
                        }
                    }
                    ExprKind::Validate { .. } | ExprKind::OrFail(_) => {}
                    ExprKind::Const(Const::Str(s)) => {
                        let n = s.chars().count() as i128;
                        if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
                            ctx.v("C1.newtype", f, e.line, format!("{ty} built from a string of {n} scalars, outside its refinement"));
                        }
                    }
                    _ => {}
                }
            }
        }
        ExprKind::ToDynamic { iface, value, borrowed } => {
            if let Some(tn) = type_name(&value.ty) {
                let eligible = ctx.types.get(tn).map_or(true, |d| d.implements.iter().any(|i| i == iface));
                if !eligible {
                    ctx.v("C1.dynamic", f, e.line, format!("{tn} does not implement {iface}, so it is not eligible as `dynamic {iface}`"));
                }
            }
            if !borrowed && !f.effects.has("alloc") {
                ctx.v("C1.dynamic", f, e.line, format!("an owned `dynamic {iface}` is boxed, but the summary has no `alloc`"));
            }
        }
        ExprKind::OrFail(a) | ExprKind::OrRecover(a, _) | ExprKind::Catch { value: a, .. } => {
            if is_optional(&a.ty) {
                ctx.v("C1.optional", f, e.line, format!("outcome handling of an optional value ({}): absence is not failure", a.ty.show()));
            }
        }
        ExprKind::Coalesce(a, _) | ExprKind::OptField(a, _) => {
            if is_outcome(&a.ty) {
                ctx.v("C1.optional", f, e.line, format!("absence handling of an outcome ({}): failure is not absence", a.ty.show()));
            }
        }
        ExprKind::Present(a) if is_outcome(&a.ty) => {
            // An optional may contain an outcome, whose failure remains linear and
            // must still be handled. Reject an injection that erases that layer (X-800).
            if !matches!(strip(&e.ty), Type::Optional(inner) if is_outcome(inner)) {
                ctx.v("C1.optional", f, e.line, "an outcome made present: failure is not absence");
            }
        }
        _ => {}
    }
    // descend, with the context of value blocks and catch handlers
    match &e.kind {
        ExprKind::Catch { value, handler, .. } => {
            expr(ctx, w, value);
            if !terminates(handler) {
                ctx.v("C1.catch", f, e.line, "a `catch` block must end in `recover`, `return` or `fail` on every path");
            }
            w.in_catch += 1;
            block(ctx, w, handler);
            w.in_catch -= 1;
        }
        ExprKind::If { cond, then, els } => {
            expr(ctx, w, cond);
            w.in_value_block += 1;
            block(ctx, w, then);
            block(ctx, w, els);
            w.in_value_block -= 1;
        }
        ExprKind::Match { scrutinee, arms } => {
            expr(ctx, w, scrutinee);
            match_arms(ctx, w, scrutinee, arms, true);
        }
        ExprKind::Block(b) => {
            w.in_value_block += 1;
            block(ctx, w, b);
            w.in_value_block -= 1;
        }
        _ => {
            // the direct children only: nested statements are visited by `block`
            let mut kids: Vec<&Expr> = Vec::new();
            match &e.kind {
                ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
                    kids.push(a);
                    kids.push(b);
                }
                ExprKind::Unary(_, a)
                | ExprKind::Codec { arg: a, .. }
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
                | ExprKind::ToDynamic { value: a, .. } => kids.push(a),
                ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => kids.extend(fields.iter().map(|(_, x)| x)),
                ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => kids.extend(es.iter()),
                ExprKind::Interpolate(parts) => kids.extend(parts.iter().filter_map(|p| if let Part::Show(x) = p { Some(x) } else { None })),
                _ => {}
            }
            for k in kids {
                expr(ctx, w, k);
            }
        }
    }
}

/// C1.shared: a Shared or Weak handle stored into a new owner by a plain read duplicates it without `retain`.
fn shared_dup(ctx: &mut Ctx, f: &Function, e: &Expr, line: u32) {
    if let ExprKind::Place(_, Use::Read) = &e.kind {
        if matches!(type_name(&e.ty), Some("Shared") | Some("Weak")) {
            ctx.v("C1.shared", f, line, "a Shared handle stored into a new owner without `retain` or `move` (7.8)");
        }
    }
}

/// C1.from-return: a function whose result is a loan `from x` returns loans of `x` only.
fn from_return(ctx: &mut Ctx, f: &Function, e: &Expr, line: u32) {
    let origin = match &f.ret {
        Type::Loan { origin, .. } => origin.clone(),
        _ => return,
    };
    if origin == "self" || origin == "static" || !f.params.iter().any(|p| p.name == origin) {
        return;
    }
    if let Some(root) = loan_root(f, e) {
        if root != origin {
            ctx.v("C1.from-return", f, line, format!("the result is a loan from `{origin}`, but this return lends `{root}`"));
        }
    }
}

fn loan_root(f: &Function, e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Place(p, _) => {
            let d = f.local(p.local);
            if matches!(d.kind, LocalKind::Param | LocalKind::SelfParam) {
                Some(d.name.clone())
            } else {
                None
            }
        }
        ExprKind::Present(a) | ExprKind::Field(a, _) => loan_root(f, a),
        _ => None,
    }
}

/// C1.exclusive-loan: while a local holds an editable loan of a place (until its last use in the block), the
/// place is not used directly.
fn exclusive_loan(ctx: &mut Ctx, f: &Function, b: &Block, i: usize) {
    let (holder, owner) = match &b.stmts[i].kind {
        StmtKind::Let { local, init: Expr { kind: ExprKind::Place(p, Use::Editable), .. } } => (*local, p.clone()),
        _ => return,
    };
    let last = match b.stmts.iter().enumerate().rev().find(|(_, s)| mentions(s, holder)) {
        Some((j, _)) if j > i => j,
        _ => return,
    };
    for s in &b.stmts[i + 1..last] {
        let mut hit = false;
        walk_stmt(s, &mut |n| {
            if let Node::Expr(e) = n {
                if let ExprKind::Place(p, _) = &e.kind {
                    if p.local == owner.local && (p.proj.starts_with(&owner.proj) || owner.proj.starts_with(&p.proj)) {
                        hit = true;
                    }
                }
            }
        });
        if hit {
            ctx.v("C1.exclusive-loan", f, s.line, format!("`{}` is used while `{}` holds an editable loan of it", f.local(owner.local).name, f.local(holder).name));
        }
    }
}

/// A future carries its poll facts through storage and returns. A direct call
/// also provides evidence when validating independently constructed IR.
fn future_has(ctx: &Ctx, value: &Expr, effect: &str) -> bool {
    if let fortis_types::types::Type::Named(n) = fortis_types::types::strip(&value.ty) {
        if let Some(info) = &n.deferred { return info.poll.has(effect); }
    }
    match &value.kind {
        ExprKind::Call { callee: Callee::Func(name), .. } => ctx.funcs.get(name.as_str()).is_some_and(|g| g.effects.has(effect)),
        _ => false,
    }
}

/// What a value holds of an authority, for C1.capability (11.6): nothing, all of it, or some of its parts (a field or a
/// tuple element by name, each with what it holds). A collection holds what its elements hold, joined.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    No,
    Whole,
    Parts(BTreeMap<String, Held>),
}

impl Held {
    fn any(&self) -> bool {
        !matches!(self, Held::No)
    }
    fn join(self, other: Held) -> Held {
        match (self, other) {
            (Held::No, x) | (x, Held::No) => x,
            (Held::Whole, _) | (_, Held::Whole) => Held::Whole,
            (Held::Parts(mut a), Held::Parts(b)) => {
                for (k, v) in b {
                    let cur = a.remove(&k).unwrap_or(Held::No);
                    a.insert(k, cur.join(v));
                }
                Held::Parts(a)
            }
        }
    }
    fn part(&self, key: &str) -> Held {
        match self {
            Held::Whole => Held::Whole,
            Held::Parts(m) => m.get(key).cloned().unwrap_or(Held::No),
            Held::No => Held::No,
        }
    }
    fn parts(items: impl Iterator<Item = (String, Held)>) -> Held {
        let m: BTreeMap<String, Held> = items.filter(|(_, h)| h.any()).collect();
        if m.is_empty() { Held::No } else { Held::Parts(m) }
    }
}

/// Whether a value of this type may hold an authority (11.6), so that a parameter, `self` or a capture of it supplies
/// one: an authority or a handle obtained through one, or a type that may contain one (a `Shared[Console]`, a class
/// with such a field, a type parameter, a `dynamic` value, a library type this walk does not know). Numbers, text,
/// bytes, times, failures and their collections hold none, so a value built from them holds no authority.
fn may_hold(t: &Type, types: &HashMap<&str, &TypeDef>, seen: &mut Vec<String>) -> bool {
    const PLAIN: &[&str] = &["Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte", "Bool", "Float",
        "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView", "Bytes", "BytesView", "Scalar", "Void", "Never", "Failure", "Report"];
    const CONTAINERS: &[&str] = &["List", "Map", "Set", "OrderedMap", "Array", "FixedList", "FixedMap", "VariantMap", "ListView", "Outcome",
        "Shared", "Weak", "Mutex"];
    match t {
        Type::Loan { inner, .. } | Type::Optional(inner) => may_hold(inner, types, seen),
        Type::Tuple(ts) => ts.iter().any(|x| may_hold(x, types, seen)),
        Type::Record(fs) => fs.iter().any(|(_, x)| may_hold(x, types, seen)),
        Type::Fn { ret, .. } => may_hold(ret, types, seen),
        Type::TypeParam(_) | Type::Dynamic(_) | Type::Unknown(_) => true,
        Type::Refined { base, .. } => !PLAIN.contains(&base.name.as_str()) || base.args.iter().any(|x| may_hold(x, types, seen)),
        Type::Named(n) => {
            let name = n.name.as_str();
            if fortis_types::effects::AUTHORITIES.contains(&name) {
                return true;
            }
            if PLAIN.contains(&name) {
                return false;
            }
            if n.args.iter().any(|x| may_hold(x, types, seen)) {
                return true;
            }
            match types.get(name).filter(|d| is_user_module(&d.module)) {
                Some(d) => {
                    if seen.iter().any(|s| s == name) {
                        return false;
                    }
                    seen.push(name.to_string());
                    let found = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().any(|x| may_hold(&x.ty, types, seen)),
                        TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, x)| may_hold(x, types, seen))),
                        TypeKind::Newtype { repr } => may_hold(repr, types, seen),
                        TypeKind::Error { .. } | TypeKind::Observation { .. } => false,
                        TypeKind::Interface { .. } | TypeKind::Mixin { .. } => true,
                    };
                    seen.pop();
                    found
                }
                // a standard container holds what its arguments hold; any other library type may be a handle
                None => !CONTAINERS.contains(&name),
            }
        }
    }
}

/// What an expression's value holds, given what each local holds.
fn holds(e: &Expr, held: &[Held]) -> Held {
    let local = |l: LocalId| held.get(l as usize).cloned().unwrap_or(Held::No);
    let all = |es: &mut dyn Iterator<Item = &Expr>| es.fold(Held::No, |acc, x| acc.join(holds(x, held)));
    let any_whole = |h: Held| if h.any() { Held::Whole } else { Held::No };
    match &e.kind {
        ExprKind::Place(p, _) => place_held(local(p.local), &p.proj),
        ExprKind::Field(a, f) | ExprKind::OptField(a, f) => holds(a, held).part(f),
        ExprKind::TupleField(a, i) => holds(a, held).part(&i.to_string()),
        ExprKind::OrFail(a) | ExprKind::Present(a) | ExprKind::Success(a) | ExprKind::Index(a, _) | ExprKind::Temp { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. } | ExprKind::Await(a) => holds(a, held),
        ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => holds(a, held).join(holds(b, held)),
        ExprKind::Catch { value, handler, .. } => holds(value, held).join(given(handler, held)),
        ExprKind::If { then, els, .. } => given(then, held).join(given(els, held)),
        ExprKind::Block(b) => given(b, held),
        ExprKind::Match { arms, .. } => arms.iter().fold(Held::No, |acc, a| acc.join(match &a.body {
            ArmBody::Expr(x) => holds(x, held),
            ArmBody::Block(b) => given(b, held),
        })),
        // an intrinsic's result holds what its arguments do: a receiver's handle (`fs.subtree(p)`), or an element
        // (`List.of(Holder(out: out.retain()))`, `hs.get(0)`); `Host.capabilities` makes them (D-2970)
        ExprKind::Call { callee: Callee::Intrinsic(n), args } => {
            if n == "Host.capabilities" { Held::Whole } else { all(&mut args.iter().map(|a| &a.value)) }
        }
        // a value a function, a method or a function value makes from a value holding an authority may hold it
        // anywhere (D-397): `let d = make(console, "x")`
        ExprKind::Call { callee: Callee::Func(_) | Callee::Virtual { .. }, args } => any_whole(all(&mut args.iter().map(|a| &a.value))),
        ExprKind::Call { callee: Callee::Value(head), args } => any_whole(holds(head, held).join(all(&mut args.iter().map(|a| &a.value)))),
        ExprKind::Closure { captures, .. } => any_whole(all(&mut captures.iter())),
        // a class, a variant, a record or a tuple built in place holds, in each part, what that part's value holds
        // (D-2970): `Holder(label: copy label, out: out.retain())` holds the authority in `out` only
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::Record(fields) => {
            Held::parts(fields.iter().map(|(k, v)| (k.clone(), holds(v, held))))
        }
        ExprKind::Tuple(items) => Held::parts(items.iter().enumerate().map(|(i, v)| (i.to_string(), holds(v, held)))),
        _ => Held::No,
    }
}

/// What a place holds: its local's, then each projection's part (an index reads an element: the collection's own).
fn place_held(h: Held, proj: &[Proj]) -> Held {
    proj.iter().fold(h, |h, p| match p {
        Proj::Field(f) => h.part(f),
        Proj::Tuple(i) => h.part(&i.to_string()),
        Proj::Index(_) | Proj::IndexLocal(_) => h,
    })
}

/// What a stored value makes its local hold when it is stored through a projection: nested parts down that path.
fn nested(proj: &[Proj], h: Held) -> Held {
    if !h.any() {
        return Held::No;
    }
    proj.iter().rev().fold(h, |h, p| match p {
        Proj::Field(f) => Held::Parts(BTreeMap::from([(f.clone(), h)])),
        Proj::Tuple(i) => Held::Parts(BTreeMap::from([(i.to_string(), h)])),
        Proj::Index(_) | Proj::IndexLocal(_) => h,
    })
}

/// What the `give`s and `recover`s of a value block give, at any depth of its own statements.
fn given(b: &Block, held: &[Held]) -> Held {
    let mut out = Held::No;
    for s in &b.stmts {
        let h = match &s.kind {
            StmtKind::Give(v) | StmtKind::Recover(v) => holds(v, held),
            StmtKind::If { then, els, .. } => given(then, held).join(els.as_ref().map_or(Held::No, |e| given(e, held))),
            StmtKind::Block(b) | StmtKind::Scope { body: b, .. } | StmtKind::Loop { body: b, .. } | StmtKind::For { body: b, .. } => given(b, held),
            StmtKind::Match { arms, .. } => arms.iter().fold(Held::No, |acc, a| acc.join(match &a.body {
                ArmBody::Block(b) => given(b, held),
                ArmBody::Expr(x) => holds(x, held),
            })),
            _ => Held::No,
        };
        out = out.join(h);
    }
    out
}

/// The locals a pattern binds, each with the part of the matched value it binds.
fn bind(p: &Pattern, h: Held, out: &mut Vec<(LocalId, Held)>) {
    if !h.any() {
        return;
    }
    match p {
        Pattern::Bind(l) | Pattern::Otherwise(Some(l)) => out.push((*l, h)),
        Pattern::Is { fields, bind: b, .. } => {
            if let Some(l) = b {
                out.push((*l, h.clone()));
            }
            fields.iter().for_each(|(k, f)| bind(f, h.part(k), out));
        }
        Pattern::Present(i) | Pattern::Success(i) | Pattern::Failure(i) => bind(i, h, out),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().for_each(|(k, f)| bind(f, h.part(k), out)),
        Pattern::Tuple(items) => items.iter().enumerate().for_each(|(i, f)| bind(f, h.part(&i.to_string()), out)),
        _ => {}
    }
}

/// C1.effects and C1.capability: effects the IR shows (I/O through host intrinsics or callees, nondeterminism,
/// failure) are in the declared summary; a pure function has no I/O, mutation or nondeterminism; I/O needs an
/// authority parameter.
fn effects(ctx: &mut Ctx, f: &Function, body: &Block) {
    let mut found: BTreeSet<&'static str> = BTreeSet::new();
    let mut lines: HashMap<&'static str, u32> = HashMap::new();
    // a host call whose receiver does not come from an authority: a parameter, `self`, a capture, or main's own
    let mut direct_io: Option<u32> = None;
    let funcs = &ctx.funcs;
    // what each local holds of an authority (11.6): a parameter, `self` or a capture whose type may hold one holds all
    // of it; a value built or obtained from one holds what it was given, part by part, so a class built from an
    // authority and a string holds the authority in its field and nothing in the other (D-2970; the outside review's
    // follow-up: a value built from a string parameter beside a handle no parameter supplied launders nothing)
    let types = &ctx.types;
    let mut held: Vec<Held> = f.locals.iter().map(|l| {
        let seeded = matches!(l.kind, LocalKind::Param | LocalKind::SelfParam | LocalKind::Capture) && may_hold(&l.ty, types, &mut Vec::new());
        if seeded { Held::Whole } else { Held::No }
    }).collect();
    // repeated until nothing more is held: the lattice is finite (a value's parts are its program's constructions)
    for _ in 0..(f.locals.len() + 16) {
        let before = held.clone();
        let mut more: Vec<(LocalId, Held)> = Vec::new();
        walk_block(body, &mut |n| match n {
            Node::Stmt(s) => match &s.kind {
                StmtKind::Let { local, init } => more.push((*local, holds(init, &held))),
                StmtKind::LetPattern { pattern, init } => bind(pattern, holds(init, &held), &mut more),
                StmtKind::Assign { place, value, .. } => more.push((place.local, nested(&place.proj, holds(value, &held)))),
                StmtKind::For { binding: Some(b), source: ForSource::Items(items), .. } => more.push((*b, holds(items, &held))),
                StmtKind::Match { scrutinee, arms } => {
                    let h = holds(scrutinee, &held);
                    arms.iter().for_each(|a| bind(&a.pattern, h.clone(), &mut more));
                }
                _ => {}
            },
            Node::Expr(e) => match &e.kind {
                ExprKind::Match { scrutinee, arms } => {
                    let h = holds(scrutinee, &held);
                    arms.iter().for_each(|a| bind(&a.pattern, h.clone(), &mut more));
                }
                // a call that changes a place it is given may store the other arguments there: an intrinsic as an
                // element (`hs.push(h)`), a function or a method anywhere in it (`store.add(h)`)
                ExprKind::Call { callee, args } => {
                    let given = args.iter().filter(|a| !matches!(&a.value.kind, ExprKind::Place(_, Use::Editable))).fold(Held::No, |acc, a| acc.join(holds(&a.value, &held)));
                    if given.any() {
                        let stored = if matches!(callee, Callee::Intrinsic(_)) { given } else { Held::Whole };
                        for (i, a) in args.iter().enumerate() {
                            if let ExprKind::Place(p, u) = &a.value.kind {
                                if *u == Use::Editable || (i == 0 && matches!(callee, Callee::Intrinsic(_))) {
                                    more.push((p.local, nested(&p.proj, stored.clone())));
                                }
                            }
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        });
        for (l, h) in more {
            if let Some(slot) = held.get_mut(l as usize) {
                *slot = std::mem::replace(slot, Held::No).join(h);
            }
        }
        if held == before {
            break;
        }
    }
    let from_authority = |e: &Expr| -> bool { holds(e, &held).any() };
    walk_block(body, &mut |n| match n {
        Node::Expr(e) => match &e.kind {
            ExprKind::Call { callee: Callee::Intrinsic(name), args } => {
                if fortis_types::future_effects::is_future(&e.ty) { return; }
                let fam = name.split('.').next().unwrap_or("");
                if HOST_IO.contains(&name.as_str()) || matches!(fam, "FileSystem" | "File") {
                    found.insert("io");
                    lines.entry("io").or_insert(e.line);
                    if !args.first().map_or(false, |a| from_authority(&a.value)) {
                        direct_io.get_or_insert(e.line);
                    }
                }
                if name.starts_with("log.") {
                    // a log statement writes to the diagnostic plane: `io`, with no authority, like `report` (13)
                    found.insert("io");
                    lines.entry("io").or_insert(e.line);
                }
                if NONDET.contains(&name.as_str()) {
                    found.insert("nondet");
                    lines.entry("nondet").or_insert(e.line);
                }
            }
            ExprKind::Call { callee: Callee::Func(name), .. } => {
                if let Some(g) = funcs.get(name.as_str()) {
                    if !g.has("async") && g.effects.has("io") {
                        found.insert("io");
                        lines.entry("io").or_insert(e.line);
                    }
                }
            }
            ExprKind::Await(value) => {
                for effect in ["io", "nondet", "mutate", "block", "recovers"] {
                    if future_has(ctx, value, effect) {
                        found.insert(effect);
                        lines.entry(effect).or_insert(e.line);
                    }
                }
            }
            ExprKind::OrFail(_) | ExprKind::Fail(_) => {
                found.insert("fail");
                lines.entry("fail").or_insert(e.line);
            }
            _ => {}
        },
        Node::Stmt(s) => {
            if let StmtKind::Fail(_) = s.kind {
                found.insert("fail");
                lines.entry("fail").or_insert(s.line);
            }
        }
        _ => {}
    });
    let woven = f.label.contains('#') || f.label.starts_with("aspect ") || f.label.starts_with("test ");
    for e in &found {
        if !f.effects.has(e) && !woven && !(*e == "fail" && !f.effects.effects.is_empty() && f.is_try()) {
            if *e == "fail" && f.is_try() {
                continue;
            }
            ctx.v("C1.effects", f, lines[e], format!("the body has `{e}`, which the summary does not declare"));
        }
    }
    if f.has("pure") {
        for e in ["io", "mutate", "nondet", "block", "suspend"] {
            if f.effects.has(e) || found.contains(e) {
                ctx.v("C1.effects", f, f.line, format!("{} is pure but has `{e}`", f.label));
            }
        }
    }
    // I/O through a host capability needs an authority parameter (11.6); reporting goes to the task's reporter
    if let Some(line) = direct_io {
        if f.label != "function main" && !woven {
            ctx.v("C1.capability", f, line, format!("{} performs I/O through a capability that no parameter, receiver or capture supplies", f.label));
        }
    }
}

/// C1.lambda: a `fn` lambda neither assigns nor moves its captures; a `fn mut` lambda does not move them out.
fn lambda_kind(ctx: &mut Ctx, f: &Function, body: &Block) {
    let c = match &f.closure {
        Some(c) => c,
        None => return,
    };
    let caps: HashSet<LocalId> = c.captures.iter().map(|x| x.local).collect();
    let (mut mutates, mut moves) = (None, None);
    walk_block(body, &mut |n| match n {
        Node::Stmt(s) => match &s.kind {
            StmtKind::Assign { place, .. } | StmtKind::Compound { place, .. } if caps.contains(&place.local) => {
                mutates.get_or_insert(s.line);
            }
            _ => {}
        },
        Node::Expr(e) => match &e.kind {
            ExprKind::Place(p, Use::Editable) if caps.contains(&p.local) => {
                mutates.get_or_insert(e.line);
            }
            ExprKind::Place(p, Use::Move) if caps.contains(&p.local) && p.proj.is_empty() => {
                moves.get_or_insert(e.line);
            }
            _ => {}
        },
        _ => {}
    });
    if let Some(l) = moves {
        if c.kind != "fn once" {
            ctx.v("C1.lambda", f, l, format!("this `{}` lambda moves a capture out: it needs `fn once`", c.kind));
        }
    }
    if let Some(l) = mutates {
        if c.kind == "fn" {
            ctx.v("C1.lambda", f, l, "this `fn` lambda mutates a capture: it needs `fn mut`");
        }
    }
}

/// C1.observation: on every exit, the frame fields the schema requires on it are captured on every path.
fn observation(ctx: &mut Ctx, f: &Function, body: &Block) {
    // The weave's #body fills the outer activation's frame. Keep its capture proof on that
    // source body, and independently verify the delegation instead of demanding a second
    // set of captures in the wrapper (X-1074). A borrowed frame cannot cross activations.
    let mut borrowed = Vec::new();
    walk_block(body, &mut |node| {
        if let Node::Expr(Expr { kind: ExprKind::Call { callee: Callee::Func(name), .. }, line, .. }) = node {
            if let Some(callee) = ctx.funcs.get(name.as_str()).filter(|g| g.borrows_observation()) {
                borrowed.push((*line, *callee));
            }
        }
    });
    let body_label = format!("{}#body", f.label);
    for (line, callee) in &borrowed {
        if callee.module != f.module || callee.label != body_label || callee.observe != f.observe {
            ctx.v("C1.observation", f, *line, "a source body must borrow its own activation's observation frame");
        }
    }
    let schema = match &f.observe {
        Some(s) => s,
        None => return,
    };
    if let Some(source) = ctx.prog.functions.iter().find(|g| g.module == f.module && g.label == body_label) {
        if source.observe.as_ref() != Some(schema) || borrowed.len() != 1 || borrowed[0].1.name != source.name {
            ctx.v("C1.observation", f, f.line, "an observed weave must delegate capture exactly once to its source body with the same schema");
        }
        // Every function is validated independently, including this source body's required
        // captures on each exit. Before hooks may end the activation without entering it.
        return;
    }
    let fields = match ctx.types.get(schema.as_str()).map(|d| &d.kind) {
        Some(TypeKind::Observation { fields, .. }) => fields.clone(),
        _ => return,
    };
    let need = |kind: &str| -> Vec<String> { fields.iter().filter(|(_, _, r)| r == "all" || r == kind).map(|(n, _, _)| n.clone()).collect() };
    let (succ, fail) = (need("success"), need("failure"));
    let mut obs = Obs { succ: &succ, fail: &fail, problems: Vec::new(), defers: Vec::new(), gives: Vec::new() };
    let (have, term) = obs.block(body, BTreeSet::new());
    if !term {
        obs.exit(&have, true, body.line);
    }
    let problems = obs.problems;
    for (line, m) in problems {
        ctx.v("C1.observation", f, line, m);
    }
}

/// The frame walk of C1.observation, as the checkers judge it (13): a capture inside an expression's block counts on
/// the paths through it (D-1447, D-1823), a `give` or `recover` leaves its block expression with the frame it has
/// there, and a deferred block's captures count at the exits that run it (12.1; D-1449).
struct Obs<'s> {
    succ: &'s [String],
    fail: &'s [String],
    problems: Vec<(u32, String)>,
    /// the fields each deferred block registered in the blocks being walked captures on every path, innermost last
    defers: Vec<BTreeSet<String>>,
    /// per enclosing block expression or catch handler: the defer depth at its start and the frames at its exits
    gives: Vec<(usize, Vec<BTreeSet<String>>)>,
}

impl Obs<'_> {
    fn with_defers(&self, have: &BTreeSet<String>, from: usize) -> BTreeSet<String> {
        let mut out = have.clone();
        for d in &self.defers[from.min(self.defers.len())..] {
            out.extend(d.iter().cloned());
        }
        out
    }

    /// An exit of the activation (`success` or `failure`), after every registered deferred block runs.
    fn exit(&mut self, have: &BTreeSet<String>, success: bool, line: u32) {
        let have = self.with_defers(have, 0);
        let (need, what) = if success { (self.succ, "success") } else { (self.fail, "failure") };
        for n in need {
            if !have.contains(n) {
                self.problems.push((line, format!("`{n}` is not captured on every path to this {what} exit")));
            }
        }
    }

    fn meet(states: Vec<BTreeSet<String>>) -> Option<BTreeSet<String>> {
        let mut it = states.into_iter();
        let first = it.next()?;
        Some(it.fold(first, |a, b| a.intersection(&b).cloned().collect()))
    }

    /// A block: (the frame where it falls through, after its deferred blocks run; whether every path leaves it).
    fn block(&mut self, b: &Block, mut have: BTreeSet<String>) -> (BTreeSet<String>, bool) {
        let mark = self.defers.len();
        for s in &b.stmts {
            if let StmtKind::Defer(i) = &s.kind {
                // a deferred block's exits are not the activation's: only what it captures on every path counts
                let caps = match b.defers.get(*i) {
                    Some(d) => self.block(d, BTreeSet::new()).0,
                    None => BTreeSet::new(),
                };
                self.defers.push(caps);
                continue;
            }
            let (h, term) = self.stmt(s, have);
            have = h;
            if term {
                self.defers.truncate(mark);
                return (have, true);
            }
        }
        let out = self.with_defers(&have, mark);
        self.defers.truncate(mark);
        (out, false)
    }

    /// A block whose value leaves at `give` or `recover`: the frames at its exits, and at its end if it falls through.
    fn block_expr(&mut self, b: &Block, have: BTreeSet<String>) -> Vec<BTreeSet<String>> {
        self.gives.push((self.defers.len(), vec![]));
        let (h, term) = self.block(b, have);
        let mut out = self.gives.pop().map(|g| g.1).unwrap_or_default();
        if !term {
            out.push(h);
        }
        out
    }

    /// An expression's frame where it completes, or None when no path completes.
    fn expr(&mut self, e: &Expr, have: BTreeSet<String>) -> Option<BTreeSet<String>> {
        match &e.kind {
            ExprKind::OrFail(a) => {
                let h = self.expr(a, have)?;
                self.exit(&h, false, e.line);
                Some(h)
            }
            ExprKind::Fail(a) => {
                let h = self.expr(a, have)?;
                self.exit(&h, false, e.line);
                None
            }
            ExprKind::If { cond, then, els } => {
                let h = self.expr(cond, have)?;
                let mut ends = self.block_expr(then, h.clone());
                ends.extend(self.block_expr(els, h));
                Self::meet(ends)
            }
            ExprKind::Match { scrutinee, arms } => {
                let h = self.expr(scrutinee, have)?;
                let mut ends = vec![];
                for a in arms {
                    if let Some(g) = &a.guard {
                        self.expr(g, h.clone());
                    }
                    match &a.body {
                        ArmBody::Expr(x) => ends.extend(self.expr(x, h.clone())),
                        ArmBody::Block(b) => ends.extend(self.block_expr(b, h.clone())),
                    }
                }
                Self::meet(ends)
            }
            ExprKind::Block(b) => Self::meet(self.block_expr(b, have)),
            ExprKind::Catch { value, handler, .. } => {
                let h = self.expr(value, have)?;
                let mut ends = vec![h.clone()]; // the value succeeded: the handler does not run
                ends.extend(self.block_expr(handler, h));
                Self::meet(ends)
            }
            // the right operand runs on some paths only: its exits count, its captures do not
            ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
                let h = self.expr(a, have)?;
                self.expr(b, h.clone());
                Some(h)
            }
            ExprKind::Const(_) | ExprKind::Place(..) | ExprKind::Global(_) | ExprKind::FuncRef(_) => Some(have),
            // a lambda's body is its own activation (13): only its captured places are evaluated here
            _ => {
                let mut subs: Vec<&Expr> = vec![];
                match &e.kind {
                    ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => subs.extend([&**a, &**b]),
                    ExprKind::Unary(_, a)
                    | ExprKind::Codec { arg: a, .. }
                    | ExprKind::Field(a, _)
                    | ExprKind::TupleField(a, _)
                    | ExprKind::OptField(a, _)
                    | ExprKind::Present(a)
                    | ExprKind::Success(a)
                    | ExprKind::Await(a)
                    | ExprKind::Validate { value: a, .. }
                    | ExprKind::Wrap { value: a, .. }
                    | ExprKind::ToDynamic { value: a, .. }
                    | ExprKind::Temp { value: a, .. } => subs.push(a),
                    ExprKind::Call { callee, args } => {
                        if let Callee::Value(v) = callee {
                            subs.push(v);
                        }
                        subs.extend(args.iter().map(|a| &a.value));
                    }
                    ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => subs.extend(fields.iter().map(|(_, x)| x)),
                    ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => subs.extend(es.iter()),
                    ExprKind::Interpolate(parts) => subs.extend(parts.iter().filter_map(|p| if let Part::Show(x) = p { Some(x) } else { None })),
                    _ => {}
                }
                let mut h = have;
                for x in subs {
                    h = self.expr(x, h)?;
                }
                Some(h)
            }
        }
    }

    /// A statement: (the frame after it, whether every path leaves the enclosing block here).
    fn stmt(&mut self, s: &Stmt, have: BTreeSet<String>) -> (BTreeSet<String>, bool) {
        let after = |me: &mut Self, e: &Expr, have: BTreeSet<String>| -> (BTreeSet<String>, bool) {
            match me.expr(e, have.clone()) {
                Some(h) => (h, false),
                None => (have, true),
            }
        };
        match &s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::Compound { value: e, .. } | StmtKind::Expr(e) | StmtKind::Discard(e) => after(self, e, have),
            StmtKind::Report { value, .. } => after(self, value, have),
            StmtKind::Capture { field, value } => {
                let (mut h, term) = after(self, value, have);
                h.insert(field.clone());
                (h, term)
            }
            StmtKind::Record { fields, .. } => {
                let mut h = have;
                for (_, x) in fields {
                    let (n, term) = after(self, x, h);
                    if term {
                        return (n, true);
                    }
                    h = n;
                }
                (h, false)
            }
            StmtKind::Expect { cond, .. } => after(self, cond, have),
            StmtKind::Return(e) => {
                let h = match e {
                    Some(e) => match self.expr(e, have.clone()) {
                        Some(h) => h,
                        None => return (have, true),
                    },
                    None => have,
                };
                self.exit(&h, true, s.line);
                (h, true)
            }
            StmtKind::Fail(e) => {
                if let Some(h) = self.expr(e, have.clone()) {
                    self.exit(&h, false, s.line);
                }
                (have, true)
            }
            StmtKind::Give(e) | StmtKind::Recover(e) => {
                if let Some(h) = self.expr(e, have.clone()) {
                    let from = self.gives.last().map_or(0, |g| g.0);
                    let frame = self.with_defers(&h, from);
                    if let Some(g) = self.gives.last_mut() {
                        g.1.push(frame);
                    }
                }
                (have, true)
            }
            StmtKind::If { cond, then, els } => {
                let (h, term) = after(self, cond, have);
                if term {
                    return (h, true);
                }
                let (a, ta) = self.block(then, h.clone());
                let (b, tb) = match els {
                    Some(e) => self.block(e, h.clone()),
                    None => (h, false),
                };
                match (ta, tb) {
                    (true, true) => (a, true),
                    (true, false) => (b, false),
                    (false, true) => (a, false),
                    (false, false) => (a.intersection(&b).cloned().collect(), false),
                }
            }
            StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => self.block(b, have),
            StmtKind::Loop { body, .. } => {
                self.block(body, have.clone());
                (have, false)
            }
            StmtKind::For { source, body, .. } => {
                let (h, term) = match source {
                    ForSource::Range { lo, hi, .. } => {
                        let (h, term) = after(self, lo, have);
                        if term { (h, true) } else { after(self, hi, h) }
                    }
                    ForSource::Items(e) => after(self, e, have),
                };
                if term {
                    return (h, true);
                }
                self.block(body, h.clone());
                (h, false)
            }
            StmtKind::Match { scrutinee, arms } => {
                let (h, term) = after(self, scrutinee, have);
                if term {
                    return (h, true);
                }
                let mut acc: Option<BTreeSet<String>> = None;
                let mut all_term = !arms.is_empty();
                for a in arms {
                    if let Some(g) = &a.guard {
                        self.expr(g, h.clone());
                    }
                    let (end, t) = match &a.body {
                        ArmBody::Block(b) => self.block(b, h.clone()),
                        ArmBody::Expr(x) => after(self, x, h.clone()),
                    };
                    if !t {
                        all_term = false;
                        acc = Some(match acc {
                            None => end,
                            Some(x) => x.intersection(&end).cloned().collect(),
                        });
                    }
                }
                (acc.unwrap_or(h), all_term)
            }
            StmtKind::Defer(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Drop(_) => (have, false),
        }
    }
}

/// Each local a pattern binds.
fn pattern_locals(p: &Pattern, out: &mut impl FnMut(LocalId)) {
    match p {
        Pattern::Bind(l) => out(*l),
        Pattern::Otherwise(b) => b.iter().for_each(|l| out(*l)),
        Pattern::Is { fields, bind, .. } => {
            bind.iter().for_each(|l| out(*l));
            fields.iter().for_each(|(_, x)| pattern_locals(x, out));
        }
        Pattern::Present(x) | Pattern::Success(x) | Pattern::Failure(x) => pattern_locals(x, out),
        Pattern::Variant { fields, .. } | Pattern::Class { fields, .. } | Pattern::Record(fields) => fields.iter().for_each(|(_, x)| pattern_locals(x, out)),
        Pattern::Tuple(ps) => ps.iter().for_each(|x| pattern_locals(x, out)),
        Pattern::Wildcard | Pattern::Literal(_) | Pattern::Null | Pattern::Range { .. } => {}
    }
}

/// C1.move: a whole local moved on some path is not used again until it is reassigned.
fn use_after_move(ctx: &mut Ctx, f: &Function, body: &Block) {
    let mut problems: Vec<(u32, String)> = Vec::new();
    fn note(p: &Place, u: Use, line: u32, moved: &mut BTreeSet<LocalId>, f: &Function, problems: &mut Vec<(u32, String)>) {
        if moved.contains(&p.local) {
            problems.push((line, format!("`{}` is used after it was moved", f.local(p.local).name)));
        }
        if u == Use::Move && p.proj.is_empty() && !f.local(p.local).boxed {
            moved.insert(p.local);
        }
    }
    /// One expression, in evaluation order. A `match` or `if` forks the moved set per arm: the arms are mutually
    /// exclusive, so a move in one is not a use after move in another (the same join as a statement `match`).
    fn ex(e: &Expr, moved: &mut BTreeSet<LocalId>, f: &Function, problems: &mut Vec<(u32, String)>) {
        match &e.kind {
            ExprKind::Const(_) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
            ExprKind::Place(p, u) => note(p, *u, e.line, moved, f, problems),
            ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
                ex(a, moved, f, problems);
                ex(b, moved, f, problems);
            }
            ExprKind::Unary(_, a)
            | ExprKind::Codec { arg: a, .. }
            | ExprKind::Field(a, _)
            | ExprKind::TupleField(a, _)
            | ExprKind::OptField(a, _)
            | ExprKind::Present(a)
            | ExprKind::Success(a)
            | ExprKind::OrFail(a)
            | ExprKind::Fail(a)
            | ExprKind::Await(a)
            | ExprKind::Validate { value: a, .. }
            | ExprKind::Wrap { value: a, .. }
            | ExprKind::ToDynamic { value: a, .. } => ex(a, moved, f, problems),
            // A statement temporary evaluates its initialiser. Its local is not a user place, so destroying
            // it at the end of the statement is not a use of a moved place, and a value taken back out of it
            // (an owned method) is not destroyed again.
            ExprKind::Temp { value: a, .. } => ex(a, moved, f, problems),
            ExprKind::Call { callee, args } => {
                if let Callee::Value(v) = callee {
                    ex(v, moved, f, problems);
                }
                for a in args {
                    ex(&a.value, moved, f, problems);
                }
            }
            ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => {
                for (_, x) in fields {
                    ex(x, moved, f, problems);
                }
            }
            ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => {
                for x in es {
                    ex(x, moved, f, problems);
                }
            }
            ExprKind::Interpolate(parts) => {
                for p in parts {
                    if let Part::Show(x) = p {
                        ex(x, moved, f, problems);
                    }
                }
            }
            ExprKind::Catch { value, bind, handler } => {
                ex(value, moved, f, problems);
                // Each failed evaluation initialises this handler's failure binding,
                // including on a later loop iteration (D-54.10).
                // The handler runs only when the value fails: a handler that leaves (returns, fails again)
                // moves nothing on the path that goes on, and one that recovers joins it (D-1325).
                let mut h = moved.clone();
                h.remove(bind);
                if !bl(handler, &mut h, f, problems) {
                    *moved = moved.union(&h).cloned().collect();
                }
            }
            ExprKind::Block(b) => {
                bl(b, moved, f, problems);
            }
            ExprKind::If { cond, then, els } => {
                ex(cond, moved, f, problems);
                let mut a = moved.clone();
                let ta = bl(then, &mut a, f, problems);
                let mut b = moved.clone();
                let tb = bl(els, &mut b, f, problems);
                if !(ta && tb) {
                    *moved = match (ta, tb) {
                        (true, false) => b,
                        (false, true) => a,
                        _ => a.union(&b).cloned().collect(),
                    };
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                ex(scrutinee, moved, f, problems);
                let start = moved.clone();
                let mut acc: BTreeSet<LocalId> = BTreeSet::new();
                let mut all_term = !arms.is_empty();
                for a in arms {
                    let mut m = start.clone();
                    for l in &a.locals {
                        m.remove(l);
                    }
                    if let Some(g) = &a.guard {
                        ex(g, &mut m, f, problems);
                    }
                    let t = match &a.body {
                        ArmBody::Expr(e) => {
                            ex(e, &mut m, f, problems);
                            false
                        }
                        ArmBody::Block(b) => bl(b, &mut m, f, problems),
                    };
                    if !t {
                        all_term = false;
                        acc = acc.union(&m).cloned().collect();
                    }
                }
                if !all_term {
                    *moved = acc;
                }
            }
        }
    }
    fn bl(b: &Block, moved: &mut BTreeSet<LocalId>, f: &Function, problems: &mut Vec<(u32, String)>) -> bool {
        for s in &b.stmts {
            if st(s, moved, f, problems) {
                return true;
            }
        }
        false
    }
    fn st(s: &Stmt, moved: &mut BTreeSet<LocalId>, f: &Function, problems: &mut Vec<(u32, String)>) -> bool {
        match &s.kind {
            StmtKind::Let { local, init } => {
                ex(init, moved, f, problems);
                moved.remove(local);
                false
            }
            StmtKind::LetPattern { pattern, init } => {
                ex(init, moved, f, problems);
                // the pattern's bindings are initialised afresh, as a plain `let`'s local is: in a loop, a binding
                // moved in one iteration is a new value in the next (D-2581)
                pattern_locals(pattern, &mut |l| {
                    moved.remove(&l);
                });
                false
            }
            StmtKind::Assign { place, value, .. } => {
                ex(value, moved, f, problems);
                if place.proj.is_empty() {
                    moved.remove(&place.local);
                }
                false
            }
            StmtKind::Compound { value, .. } | StmtKind::Capture { value, .. } => {
                ex(value, moved, f, problems);
                false
            }
            StmtKind::Expr(value) | StmtKind::Discard(value) => {
                ex(value, moved, f, problems);
                // a `fail` written as an expression, or any expression of type Never, leaves the block as a `fail`
                // statement does, so what it moved reaches nothing after it (D-3205; `Stmt::terminates`)
                s.terminates()
            }
            StmtKind::Report { value, .. } => {
                ex(value, moved, f, problems);
                false
            }
            StmtKind::Record { fields, .. } => {
                fields.iter().for_each(|(_, e)| ex(e, moved, f, problems));
                false
            }
            StmtKind::Expect { cond, .. } => {
                ex(cond, moved, f, problems);
                false
            }
            StmtKind::Return(e) => {
                if let Some(e) = e {
                    ex(e, moved, f, problems);
                }
                true
            }
            StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) => {
                ex(e, moved, f, problems);
                true
            }
            StmtKind::Break(_) | StmtKind::Continue(_) => true,
            StmtKind::If { cond, then, els } => {
                ex(cond, moved, f, problems);
                let mut a = moved.clone();
                let ta = bl(then, &mut a, f, problems);
                let mut b = moved.clone();
                let tb = match els {
                    Some(e) => bl(e, &mut b, f, problems),
                    None => false,
                };
                *moved = match (ta, tb) {
                    (true, true) => return true,
                    (true, false) => b,
                    (false, true) => a,
                    (false, false) => a.union(&b).cloned().collect(),
                };
                false
            }
            StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => bl(b, moved, f, problems),
            StmtKind::Defer(_) => false,
            StmtKind::Drop(p) => {
                if p.proj.is_empty() {
                    moved.insert(p.local);
                }
                false
            }
            StmtKind::Loop { body, .. } | StmtKind::For { body, .. } => {
                let mut fresh: Option<LocalId> = None;
                if let StmtKind::For { source, binding, .. } = &s.kind {
                    match source {
                        ForSource::Range { lo, hi, .. } => {
                            ex(lo, moved, f, problems);
                            ex(hi, moved, f, problems);
                        }
                        ForSource::Items(e) => ex(e, moved, f, problems),
                    }
                    fresh = *binding;
                }
                // twice: a move in one iteration reaches the next (the loop binding is fresh in each)
                let mut once = moved.clone();
                if let Some(b) = fresh {
                    once.remove(&b);
                }
                bl(body, &mut once, f, problems);
                let mut twice = once.clone();
                if let Some(b) = fresh {
                    twice.remove(&b);
                }
                bl(body, &mut twice, f, problems);
                *moved = moved.union(&once).cloned().collect();
                false
            }
            StmtKind::Match { scrutinee, arms } => {
                ex(scrutinee, moved, f, problems);
                let mut acc: BTreeSet<LocalId> = BTreeSet::new();
                let start = moved.clone();
                let mut all_term = !arms.is_empty();
                for a in arms {
                    let mut m = start.clone();
                    for l in &a.locals {
                        m.remove(l);
                    }
                    if let Some(g) = &a.guard {
                        ex(g, &mut m, f, problems);
                    }
                    let t = match &a.body {
                        ArmBody::Expr(e) => {
                            ex(e, &mut m, f, problems);
                            false
                        }
                        ArmBody::Block(b) => bl(b, &mut m, f, problems),
                    };
                    if !t {
                        all_term = false;
                        acc = acc.union(&m).cloned().collect();
                    }
                }
                if !all_term {
                    *moved = acc;
                }
                all_term
            }
        }
    }
    let mut moved = BTreeSet::new();
    bl(body, &mut moved, f, &mut problems);
    problems.sort();
    problems.dedup();
    for (line, m) in problems {
        ctx.v("C1.move", f, line, m);
    }
}

/// C1.noalloc and the C.3 patterns: every operation of a `noalloc` function is on the whitelist.
fn noalloc(ctx: &mut Ctx, f: &Function, body: &Block) {
    if !f.has("noalloc") {
        return;
    }
    if f.effects.has("alloc") {
        ctx.v("C1.noalloc", f, f.line, "a noalloc function whose summary has `alloc`");
    }
    let mut found: Vec<(&'static str, u32, String)> = Vec::new();
    let c: &Ctx = ctx;
    walk_block(body, &mut |n| {
        if let Node::Expr(e) = n {
            match &e.kind {
                ExprKind::Call { callee: Callee::Intrinsic(name), .. } => {
                    if GROWTH.contains(&name.as_str()) {
                        found.push(("C3.growth", e.line, format!("`{name}` grows a List, String or Map")));
                    }
                    // a Mutex is the same Rc-shared cell as a Shared handle (C.2): making one allocates (D-3010)
                    if name == "Shared.create" || name == "Mutex.create" {
                        found.push(("C3.shared-create", e.line, format!("`{name}` allocates")));
                    }
                }
                ExprKind::Call { callee: Callee::Func(name), .. } => {
                    if let Some(g) = c.funcs.get(name.as_str()) {
                        if !g.has("async") && g.effects.has("alloc") {
                            found.push(("C3.call", e.line, format!("calls `{name}`, whose summary has `alloc`")));
                        }
                    }
                }
                ExprKind::Await(value) => {
                    if future_has(c, value, "alloc") {
                        found.push(("C3.call", e.line, "polls a future whose summary has `alloc`".into()));
                    }
                }
                ExprKind::Interpolate(_) => found.push(("C3.growth", e.line, "an interpolated string grows a String".into())),
                ExprKind::ToDynamic { borrowed: false, iface, .. } => found.push(("C3.dynamic-create", e.line, format!("an owned `dynamic {iface}` is boxed"))),
                ExprKind::Place(_, Use::Copy) if c.heap(&e.ty) => found.push(("C3.copy-heap", e.line, format!("`copy` of a heap-owning {}", e.ty.show()))),
                ExprKind::MakeFailure { fields, ty } => {
                    if fields.iter().any(|(_, x)| c.heap(&x.ty)) {
                        found.push(("C3.failure-payload", e.line, format!("failure {ty} carries a heap payload (an extended payload allocates)")));
                    }
                }
                ExprKind::Construct { ty, fields } => {
                    // a class's storage is inline (C.3, X-137): constructing it allocates only when a field value is a
                    // heap value created here; a moved value, a retained handle, a fresh aggregate (visited on its own)
                    // and a call (C3.call) allocate nowhere in this expression
                    let created_here = |x: &Expr| {
                        c.heap(&x.ty)
                            && !matches!(&x.kind,
                                ExprKind::Place(_, Use::Move)
                                | ExprKind::Construct { .. }
                                | ExprKind::Variant { .. }
                                | ExprKind::Tuple(_)
                                | ExprKind::Record(_)
                                | ExprKind::Call { callee: Callee::Func(_), .. })
                            && !matches!(&x.kind, ExprKind::Call { callee: Callee::Intrinsic(n), .. } if n.ends_with("retain") || n.ends_with("downgrade"))
                    };
                    let inline = match c.types.get(ty.as_str()).map(|d| (d.trivial, &d.kind)) {
                        Some((true, _)) => true,
                        Some((false, TypeKind::Class { fields: fds })) => fds.iter().all(|fd| !c.heap(&fd.ty)) || !fields.iter().any(|(_, x)| created_here(x)),
                        _ => !fields.iter().any(|(_, x)| created_here(x)),
                    };
                    if !inline {
                        found.push(("C3.inline-construct", e.line, format!("{ty} is neither trivial nor inline: constructing it allocates")));
                    }
                }
                _ => {}
            }
        }
    });
    for (id, line, m) in found {
        ctx.v(id, f, line, format!("{m} in noalloc {}", f.label));
    }
}

/// C1.cleanup: a function that destroys a value whose class has `cleanup` includes the cleanup's effects.
fn cleanup_effects(ctx: &mut Ctx, f: &Function, body: &Block) {
    // a local that holds a loan, whole (`let t = alias p`, a loan type) or inside an optional, is a path to the owner:
    // its end destroys nothing it borrows (7.9; D-400)
    let mut lent: HashSet<LocalId> = HashSet::new();
    walk_block(body, &mut |n| {
        if let Node::Stmt(s) = n {
            if let StmtKind::Let { local, init } = &s.kind {
                if matches!(&init.kind, ExprKind::Place(_, Use::Alias | Use::Editable)) {
                    lent.insert(*local);
                }
            }
        }
    });
    let mut dropped: Vec<(LocalId, String)> = Vec::new();
    walk_block(body, &mut |n| {
        if let Node::Block(b) = n {
            for l in &b.locals {
                let ty = &f.local(*l).ty;
                let mut core = ty;
                while let Type::Optional(i) = core {
                    core = i;
                }
                if core.is_loan() || lent.contains(l) {
                    continue;
                }
                if let Some(tn) = type_name(ty) {
                    dropped.push((*l, tn.to_string()));
                }
            }
        }
    });
    for (l, tn) in dropped {
        let cleanup = match ctx.types.get(tn.as_str()).and_then(|d| d.cleanup.clone()) {
            Some(c) => c,
            None => continue,
        };
        let moved = {
            let mut m = false;
            walk_block(body, &mut |n| {
                if let Node::Expr(e) = n {
                    if let ExprKind::Place(p, Use::Move) = &e.kind {
                        if p.local == l {
                            m = true;
                        }
                    }
                }
            });
            m
        };
        if moved {
            continue;
        }
        let ce: Vec<String> = ctx.funcs.get(cleanup.as_str()).map(|g| g.effects.effects.iter().map(|(e, _)| e.clone()).collect()).unwrap_or_default();
        for e in ce {
            if e != "mutate" && !f.effects.has(&e) && !f.label.contains('#') {
                ctx.v("C1.cleanup", f, f.line, format!("destroying `{}` runs the cleanup of {tn}, whose `{e}` the summary does not include", f.local(l).name));
            }
        }
    }
}

// ---- the asynchronous rows (DEL-39) ------------------------------------------------------------------------------

fn contains(b: &Block, pred: &dyn Fn(&Expr) -> bool) -> bool {
    let mut hit = false;
    walk_block(b, &mut |n| {
        if let Node::Expr(e) = n {
            if pred(e) {
                hit = true;
            }
        }
    });
    hit
}

fn stmt_contains(s: &Stmt, pred: &dyn Fn(&Expr) -> bool) -> bool {
    let mut hit = false;
    walk_stmt(s, &mut |n| {
        if let Node::Expr(e) = n {
            if pred(e) {
                hit = true;
            }
        }
    });
    hit
}

fn is_await(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Await(_))
}

/// The locals an expression tree reads, by place.
fn places_in(b: &Block) -> Vec<(LocalId, u32)> {
    let mut out = vec![];
    walk_block(b, &mut |n| {
        if let Node::Expr(e) = n {
            if let ExprKind::Place(p, _) = &e.kind {
                out.push((p.local, e.line));
            }
        }
    });
    out
}

fn launched_callee<'a>(e: &'a Expr) -> Option<(&'a str, &'a Expr, &'a [Arg])> {
    if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
        if n.starts_with("Scope.launch") {
            if let Some(fut) = args.get(1) {
                if let ExprKind::Call { args: fargs, .. } = &fut.value.kind {
                    return Some((n.as_str(), &fut.value, fargs.as_slice()));
                }
                return Some((n.as_str(), &fut.value, &[]));
            }
        }
    }
    None
}

/// C1.mutex, C1.async, C1.scope, C1.launch-parallel, C1.defer, and the C.3 patterns C3.defer, C3.launch,
/// C3.boxed-future, C3.parallel.
fn async_rows(ctx: &mut Ctx, f: &Function, body: &Block) {
    // C1.mutex: no MutexGuard is live across an await (12.3)
    fn guards(ctx: &mut Ctx, f: &Function, b: &Block, live: &mut Vec<LocalId>) {
        let base = live.len();
        for s in &b.stmts {
            if !live.is_empty() && stmt_contains(s, &is_await) && !matches!(s.kind, StmtKind::Block(_) | StmtKind::If { .. } | StmtKind::Loop { .. } | StmtKind::For { .. } | StmtKind::Scope { .. } | StmtKind::Match { .. }) {
                let g = live[live.len() - 1];
                ctx.v("C1.mutex", f, s.line, format!("the MutexGuard `{}` is live across an await", f.local(g).name));
            }
            match &s.kind {
                StmtKind::Let { local, .. } if type_name(&f.local(*local).ty) == Some("MutexGuard") => live.push(*local),
                StmtKind::Block(inner) | StmtKind::Loop { body: inner, .. } | StmtKind::For { body: inner, .. } | StmtKind::Scope { body: inner, .. } => guards(ctx, f, inner, live),
                StmtKind::If { then, els, .. } => {
                    guards(ctx, f, then, live);
                    if let Some(e) = els {
                        guards(ctx, f, e, live);
                    }
                }
                _ => {}
            }
        }
        live.truncate(base);
    }
    guards(ctx, f, body, &mut vec![]);

    // C1.async: a future is linear: a future-typed local is consumed (awaited, launched, returned) at least once
    let mut futures: Vec<(LocalId, u32)> = vec![];
    walk_block(body, &mut |n| {
        if let Node::Stmt(s) = n {
            if let StmtKind::Let { local, .. } = &s.kind {
                if type_name(&f.local(*local).ty) == Some("Future") {
                    futures.push((*local, s.line));
                }
            }
        }
    });
    let reads = places_in(body);
    for (l, line) in futures {
        if !reads.iter().any(|(r, _)| *r == l) {
            ctx.v("C1.async", f, line, format!("the future `{}` is never awaited, launched or returned (a future is linear)", f.local(l).name));
        }
    }

    // C1.scope: a task launched on a scope does not leave it (no return or outward store of a Task)
    fn scopes(ctx: &mut Ctx, f: &Function, b: &Block, outer: &[LocalId]) {
        for s in &b.stmts {
            match &s.kind {
                StmtKind::Scope { body, .. } => {
                    let mut tasks: Vec<LocalId> = vec![];
                    walk_block(body, &mut |n| {
                        if let Node::Stmt(st) = n {
                            if let StmtKind::Let { local, .. } = &st.kind {
                                if type_name(&f.local(*local).ty) == Some("Task") {
                                    tasks.push(*local);
                                }
                            }
                        }
                    });
                    let mut escapes: Vec<(u32, LocalId)> = vec![];
                    walk_block(body, &mut |n| {
                        if let Node::Stmt(st) = n {
                            match &st.kind {
                                StmtKind::Return(Some(Expr { kind: ExprKind::Place(p, _), .. })) if tasks.contains(&p.local) => escapes.push((st.line, p.local)),
                                StmtKind::Assign { place, value: Expr { kind: ExprKind::Place(p, _), .. }, .. } if tasks.contains(&p.local) && outer.contains(&place.local) => escapes.push((st.line, p.local)),
                                _ => {}
                            }
                        }
                    });
                    for (line, t) in escapes {
                        ctx.v("C1.scope", f, line, format!("the task `{}` leaves the scope it was launched on (it is joined at the scope's exit)", f.local(t).name));
                    }
                    let mut inner_outer = outer.to_vec();
                    inner_outer.extend(b.locals.iter().copied());
                    scopes(ctx, f, body, &inner_outer);
                }
                StmtKind::Block(inner) | StmtKind::Loop { body: inner, .. } | StmtKind::For { body: inner, .. } => scopes(ctx, f, inner, outer),
                StmtKind::If { then, els, .. } => {
                    scopes(ctx, f, then, outer);
                    if let Some(e) = els {
                        scopes(ctx, f, e, outer);
                    }
                }
                _ => {}
            }
        }
    }
    let params: Vec<LocalId> = f.params.iter().map(|p| p.local).collect();
    let mut outer = params.clone();
    outer.extend(body.locals.iter().copied());
    scopes(ctx, f, body, &outer);

    // C1.launch-parallel: a future launched on a parallel pool holds no loan (Shareable; C.2)
    let mut loans: Vec<(u32, String)> = vec![];
    walk_block(body, &mut |n| {
        if let Node::Expr(e) = n {
            if let Some((name, _, args)) = launched_callee(e) {
                if name == "Scope.launchParallel" {
                    for a in args {
                        let loan = matches!(a.value.kind, ExprKind::Place(_, Use::Alias | Use::Editable)) || matches!(a.value.ty, fortis_types::types::Type::Loan { .. });
                        if loan {
                            loans.push((e.line, a.param.clone()));
                        }
                    }
                }
            }
        }
    });
    for (line, p) in loans {
        ctx.v("C1.launch-parallel", f, line, format!("the future launched on a parallel pool holds a loan in `{p}` (it must own what it holds)"));
    }

    // C1.defer: a deferred block uses only places initialised where it is registered
    fn defers(ctx: &mut Ctx, f: &Function, b: &Block, bound: &mut Vec<LocalId>) {
        let base = bound.len();
        for s in &b.stmts {
            match &s.kind {
                StmtKind::Let { local, .. } => bound.push(*local),
                StmtKind::LetPattern { .. } => {}
                StmtKind::Defer(i) => {
                    if let Some(d) = b.defers.get(*i) {
                        let own: Vec<LocalId> = {
                            let mut v = vec![];
                            walk_block(d, &mut |n| {
                                if let Node::Block(x) = n {
                                    v.extend(x.locals.iter().copied());
                                }
                            });
                            v
                        };
                        for (l, line) in places_in(d) {
                            if !bound.contains(&l) && !own.contains(&l) && f.local(l).kind != LocalKind::Capture {
                                ctx.v("C1.defer", f, line, format!("the deferred block uses `{}`, which is not initialised where the block is registered", f.local(l).name));
                            }
                        }
                    }
                }
                StmtKind::Block(inner) | StmtKind::Loop { body: inner, .. } | StmtKind::Scope { body: inner, .. } => defers(ctx, f, inner, bound),
                StmtKind::For { binding, body: inner, .. } => {
                    if let Some(l) = binding {
                        bound.push(*l);
                    }
                    defers(ctx, f, inner, bound);
                }
                StmtKind::If { then, els, .. } => {
                    defers(ctx, f, then, bound);
                    if let Some(e) = els {
                        defers(ctx, f, e, bound);
                    }
                }
                _ => {}
            }
        }
        bound.truncate(base);
    }
    let mut bound: Vec<LocalId> = params;
    bound.extend(f.closure.as_ref().map(|c| c.captures.iter().map(|x| x.local).collect::<Vec<_>>()).unwrap_or_default());
    // pattern, catch and report bindings are bound where they are introduced; treat them as bound throughout
    bound.extend(f.locals.iter().enumerate().filter(|(_, l)| matches!(l.kind, LocalKind::Binding | LocalKind::Temp | LocalKind::SelfParam)).map(|(i, _)| i as LocalId));
    defers(ctx, f, body, &mut bound);

    // C3.defer (noalloc): a deferred block is on the whitelist only when its body is
    if f.has("noalloc") {
        let c: &Ctx = ctx;
        let mut found: Vec<u32> = vec![];
        walk_block(body, &mut |n| {
            if let Node::Block(b) = n {
                for d in &b.defers {
                    if contains(d, &|e| allocates(c, e)) {
                        found.push(d.line);
                    }
                }
            }
        });
        for line in found {
            ctx.v("C3.defer", f, line, format!("a deferred block of noalloc {} allocates", f.label));
        }
    }

    // C3.launch: a cooperative launch is allocation-free only for a future that fits the scope's inline storage
    // declared by the runtime host; the v1 host declares none (SP-04-async, X-125), so every launch allocates and
    // the summary must say so
    if HOST_INLINE_TASK_STORAGE == 0 && !f.effects.has("alloc") {
        let mut found: Vec<u32> = vec![];
        walk_block(body, &mut |n| {
            if let Node::Expr(e) = n {
                if let Some(("Scope.launch", _, _)) = launched_callee(e) {
                    found.push(e.line);
                }
            }
        });
        for line in found {
            ctx.v("C3.launch", f, line, format!("a cooperative launch allocates (the v1 runtime host declares no inline task storage), but the summary of {} has no `alloc`", f.label));
        }
    }

    // C3.boxed-future and C3.parallel: the operations allocate, so the summary has `alloc`
    if !f.effects.has("alloc") {
        let mut boxed: Vec<u32> = vec![];
        let mut pools: Vec<(u32, String)> = vec![];
        let c: &Ctx = ctx;
        walk_block(body, &mut |n| {
            if let Node::Expr(e) = n {
                if let ExprKind::Call { callee: Callee::Virtual { method }, args } = &e.kind {
                    let dynamic = args.first().map_or(false, |a| matches!(fortis_types::types::strip(&a.value.ty), fortis_types::types::Type::Dynamic(_)));
                    if dynamic && async_method(c, &args[0].value.ty, method) {
                        boxed.push(e.line);
                    }
                }
                if let ExprKind::Call { callee: Callee::Intrinsic(name), .. } = &e.kind {
                    if name == "Scope.launchParallel" || name == "Scope.launchBlocking" {
                        pools.push((e.line, name.clone()));
                    }
                }
            }
        });
        for line in boxed {
            ctx.v("C3.boxed-future", f, line, format!("an async call through `dynamic` boxes its future, but the summary of {} has no `alloc`", f.label));
        }
        for (line, name) in pools {
            ctx.v("C3.parallel", f, line, format!("`{name}` allocates, but the summary of {} has no `alloc`", f.label));
        }
    }
}

/// Whether an expression allocates (the C.3 list).
fn allocates(c: &Ctx, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call { callee: Callee::Intrinsic(name), .. } => GROWTH.contains(&name.as_str()) || name == "Shared.create" || name == "Mutex.create",
        ExprKind::Call { callee: Callee::Func(name), .. } => c.funcs.get(name.as_str()).map_or(false, |g| g.effects.has("alloc")),
        ExprKind::Interpolate(_) => true,
        ExprKind::ToDynamic { borrowed: false, .. } => true,
        ExprKind::Place(_, Use::Copy) => c.heap(&e.ty),
        _ => false,
    }
}

/// Whether a dynamic receiver's interface method is `async`.
fn async_method(c: &Ctx, recv: &fortis_types::types::Type, method: &str) -> bool {
    let iface = match fortis_types::types::strip(recv) {
        fortis_types::types::Type::Dynamic(n) => n.name.clone(),
        _ => return false,
    };
    match c.types.get(iface.as_str()).map(|d| &d.kind) {
        Some(TypeKind::Interface { methods }) => methods.iter().any(|(m, mods)| m == method && mods.iter().any(|x| x == "async")),
        _ => false,
    }
}
