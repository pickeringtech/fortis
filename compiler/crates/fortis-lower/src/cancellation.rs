//! Native-only calling convention for synchronous frames that can reach checkpoint (X-1134).
//!
//! One value-flow analysis decides it (D-1611, X-1155): the functions a value of a function type may be, followed
//! through bindings, parameters, captures, returns and the wrappers `present`, `success` and `or fail`. Pool work is
//! every function that may run on a pool task: the launched work, and everything it calls directly, through a
//! method or through such a value. A synchronous recursive helper keeps the allocation-free `checkpoint_sync` form
//! only when no pool work can reach it. Where pool work calls a value whose origin is not followed (a field, an
//! element, a payload, an intrinsic's result), every value that escaped into such a place counts as pool work too,
//! and a call that a value reaching `checkpoint()` may be is refused (`E-INT-001`): no pool work runs a checkpoint
//! that cannot observe cancellation.
use std::collections::{BTreeSet, HashMap, HashSet};
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

pub const MARKER: &str = "__checkpoint";
pub const BOXED: &str = "__checkpoint_boxed";
pub const ALLOCATES: &str = "__checkpoint_allocates";
pub fn callable(t: &Type) -> bool {
    matches!(strip(t), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == MARKER))
}
pub fn function(f: &Function) -> bool { f.has("async") || f.has(MARKER) }

/// A native build the convention cannot make cancellable, refused with `E-INT-001`: (function, line, message).
pub type Refusal = (String, u32, String);

/// Whether a value of this type may be a function: a function type, a type parameter (a generic body passes a
/// closure on), or an optional, outcome or future of one.
fn holds_fn(t: &Type) -> bool {
    match strip(t) {
        Type::Fn { .. } | Type::TypeParam(_) | Type::Unknown(_) => true,
        Type::Optional(i) => holds_fn(i),
        Type::Named(n) if matches!(n.name.as_str(), "Outcome" | "Future") => n.args.first().is_some_and(holds_fn),
        _ => false,
    }
}

/// A source `async fn` value: its call is a future the caller awaits, never a synchronous frame.
fn source_async(t: &Type) -> bool {
    matches!(strip(t), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async"))
}

/// Two function types of one shape (parameters and result), whatever their modifiers and identities.
fn same_shape(a: &Type, b: &Type) -> bool {
    match (strip(a), strip(b)) {
        (Type::TypeParam(_) | Type::Unknown(_), _) | (_, Type::TypeParam(_) | Type::Unknown(_)) => true,
        (Type::Fn { params: pa, ret: ra, .. }, Type::Fn { params: pb, ret: rb, .. }) =>
            pa.len() == pb.len() && pa.iter().zip(pb).all(|(x, y)| same_shape(x, y)) && same_shape(ra, rb),
        (Type::Optional(x), Type::Optional(y)) => same_shape(x, y),
        (Type::Tuple(xs), Type::Tuple(ys)) => xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same_shape(x, y)),
        (Type::Named(x), Type::Named(y)) => x.name == y.name && x.args.len() == y.args.len() && x.args.iter().zip(&y.args).all(|(p, q)| same_shape(p, q)),
        (x, y) => x == y,
    }
}

/// The functions a value may be; `open` when it may also be one whose origin is not followed.
#[derive(Clone, Debug, Default, PartialEq)]
struct Src { fns: BTreeSet<String>, open: bool }

impl Src {
    fn open() -> Src { Src { fns: BTreeSet::new(), open: true } }
    fn join(&mut self, other: &Src) -> bool {
        let before = (self.fns.len(), self.open);
        self.fns.extend(other.fns.iter().cloned());
        self.open |= other.open;
        before != (self.fns.len(), self.open)
    }
}

/// Every implementation a call through an interface or type parameter may reach.
fn methods(prog: &Program, method: &str) -> Vec<String> {
    prog.types.iter().flat_map(|t| t.methods.iter()).filter(|(m, _)| m == method).map(|(_, f)| f.clone()).collect()
}

/// The parameter an argument binds: by name, else by position (a closure's, or an implementation's whose names differ).
fn param_local(g: &Function, arg: &Arg, i: usize) -> Option<LocalId> {
    g.params.iter().find(|p| p.name == arg.param).or_else(|| g.params.get(i)).map(|p| p.local)
}

struct Flow<'p> {
    prog: &'p Program,
    /// the values each local of a function type may hold: (function, local)
    locals: HashMap<(String, LocalId), Src>,
    /// the values each function may return
    rets: HashMap<String, Src>,
}

impl<'p> Flow<'p> {
    fn build(prog: &'p Program) -> Flow<'p> {
        let mut flow = Flow { prog, locals: HashMap::new(), rets: HashMap::new() };
        // a value a pattern, a `for` or a `catch` binds was taken out of another value: not followed
        for f in &prog.functions {
            for (i, l) in f.locals.iter().enumerate() {
                if l.kind == LocalKind::Binding && holds_fn(&l.ty) {
                    flow.locals.insert((f.name.clone(), i as LocalId), Src::open());
                }
            }
        }
        let tracked = |g: &Function, l: LocalId| g.locals.get(l as usize).is_some_and(|d| holds_fn(&d.ty));
        loop {
            let mut from_exprs: Vec<((String, LocalId), Src)> = Vec::new();
            let mut from_stmts: Vec<((String, LocalId), Src)> = Vec::new();
            let mut rets: Vec<(String, Src)> = Vec::new();
            for f in &prog.functions {
                let Some(body) = &f.body else { continue };
                crate::visit_block_with(body, &mut |e| match &e.kind {
                    ExprKind::Call { callee, args } => {
                        let (targets, _) = flow.targets(f, callee);
                        for (i, a) in args.iter().enumerate().filter(|(_, a)| holds_fn(&a.value.ty)) {
                            let s = flow.eval(f, &a.value);
                            for g in targets.iter().filter_map(|t| prog.function(t)) {
                                if let Some(l) = param_local(g, a, i).filter(|l| tracked(g, *l)) {
                                    from_exprs.push(((g.name.clone(), l), s.clone()));
                                }
                            }
                            // an `editable` argument may be replaced by the callee
                            if a.mode == Mode::Editable {
                                if let ExprKind::Place(p, _) = &a.value.kind {
                                    if p.proj.is_empty() { from_exprs.push(((f.name.clone(), p.local), Src::open())); }
                                }
                            }
                        }
                    }
                    ExprKind::Closure { func, captures } => {
                        if let Some(l) = prog.function(func) {
                            for (c, v) in l.closure.iter().flat_map(|c| c.captures.iter()).zip(captures) {
                                if tracked(l, c.local) { from_exprs.push(((func.clone(), c.local), flow.eval(f, v))); }
                                // a closure that may assign what it captures changes the captured place
                                if matches!(c.mode, CaptureMode::Editable | CaptureMode::Implicit) && holds_fn(&v.ty) {
                                    if let ExprKind::Place(p, _) = &v.kind {
                                        if p.proj.is_empty() { from_exprs.push(((f.name.clone(), p.local), Src::open())); }
                                    }
                                }
                            }
                        }
                    }
                    ExprKind::Temp { local, value } if tracked(f, *local) => from_exprs.push(((f.name.clone(), *local), flow.eval(f, value))),
                    _ => {}
                }, &mut |s| match &s.kind {
                    StmtKind::Let { local, init } if tracked(f, *local) => from_stmts.push(((f.name.clone(), *local), flow.eval(f, init))),
                    StmtKind::Assign { place, value, .. } if place.proj.is_empty() && tracked(f, place.local) => {
                        from_stmts.push(((f.name.clone(), place.local), flow.eval(f, value)))
                    }
                    StmtKind::Return(Some(v)) if holds_fn(&v.ty) => rets.push((f.name.clone(), flow.eval(f, v))),
                    _ => {}
                });
            }
            let mut changed = false;
            for (k, s) in from_exprs.into_iter().chain(from_stmts) { changed |= flow.locals.entry(k).or_default().join(&s); }
            for (k, s) in rets { changed |= flow.rets.entry(k).or_default().join(&s); }
            if !changed { break; }
        }
        flow
    }

    fn eval(&self, f: &Function, e: &Expr) -> Src {
        match &e.kind {
            ExprKind::FuncRef(n) | ExprKind::Closure { func: n, .. } => Src { fns: [n.clone()].into_iter().collect(), open: false },
            ExprKind::Temp { value, .. } | ExprKind::Success(value) | ExprKind::OrFail(value) | ExprKind::Present(value) | ExprKind::Await(value) => self.eval(f, value),
            ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
                let mut s = self.eval(f, a);
                s.join(&self.eval(f, b));
                s
            }
            ExprKind::Place(p, _) if p.proj.is_empty() && f.locals.get(p.local as usize).is_some_and(|d| holds_fn(&d.ty)) => {
                self.locals.get(&(f.name.clone(), p.local)).cloned().unwrap_or_default()
            }
            ExprKind::Call { callee, .. } => {
                let (targets, open) = self.targets(f, callee);
                let mut s = Src { fns: BTreeSet::new(), open };
                for t in &targets {
                    match self.prog.function(t) {
                        Some(g) if g.body.is_some() => { if let Some(r) = self.rets.get(t) { s.join(r); } }
                        _ => s.open = true,
                    }
                }
                s
            }
            _ => Src::open(),
        }
    }

    /// The functions a call may run, and whether it may run one not followed.
    fn targets(&self, f: &Function, callee: &Callee) -> (Vec<String>, bool) {
        match callee {
            Callee::Func(n) => (vec![n.clone()], false),
            Callee::Virtual { method } => (methods(self.prog, method), false),
            Callee::Value(v) => {
                let s = self.eval(f, v);
                (s.fns.into_iter().collect(), s.open)
            }
            Callee::Intrinsic(_) => (vec![], true),
        }
    }

    /// The functions whose bodies a launch (or an await) runs, and whether it may run one not followed: the work
    /// closure, the function a future was made by (directly or through a binding), or the futures `join` joins.
    fn launched(&self, f: &Function, a: &Expr, out: &mut BTreeSet<String>) -> bool {
        let mut a = a;
        while let ExprKind::Temp { value, .. } = &a.kind { a = value; }
        if holds_fn(&a.ty) {
            let s = self.eval(f, a);
            out.extend(s.fns);
            return s.open;
        }
        match &a.kind {
            ExprKind::Call { callee: Callee::Intrinsic(_), args } => {
                let mut open = false;
                for x in args.iter().filter(|x| crate::types::name_of(&x.value.ty) == Some("Future")) {
                    open |= self.launched(f, &x.value, out);
                }
                open
            }
            ExprKind::Call { callee, .. } => {
                let (targets, open) = self.targets(f, callee);
                out.extend(targets);
                open
            }
            ExprKind::Place(p, _) if p.proj.is_empty() => {
                let mut inits = Vec::new();
                if let Some(body) = &f.body {
                    crate::visit_block_with(body, &mut |_| {}, &mut |s| {
                        if let StmtKind::Let { local, init } = &s.kind {
                            if *local == p.local { inits.push(init.clone()); }
                        }
                    });
                }
                if inits.is_empty() { return true; }
                inits.iter().fold(false, |open, init| self.launched(f, init, out) | open)
            }
            _ => true,
        }
    }

    /// The functions whose values reach a place the flow does not follow: a field, an element, a payload, an
    /// intrinsic's argument, an argument of a call whose target is not followed, a `give`, or the result of a
    /// function that is itself a value. Pool work that calls a value not followed may call any of these.
    fn escaped(&self) -> BTreeSet<String> {
        let prog = self.prog;
        let mut taken = HashSet::new();
        for f in &prog.functions {
            if let Some(b) = &f.body {
                crate::visit_block(b, &mut |e| {
                    if let ExprKind::FuncRef(n) | ExprKind::Closure { func: n, .. } = &e.kind { taken.insert(n.clone()); }
                });
            }
        }
        fn keep(e: &Expr, kept: &mut HashSet<*const Expr>) {
            kept.insert(e as *const Expr);
            match &e.kind {
                ExprKind::Temp { value, .. } | ExprKind::Success(value) | ExprKind::OrFail(value) | ExprKind::Present(value) | ExprKind::Await(value) => keep(value, kept),
                ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => {
                    keep(a, kept);
                    keep(b, kept);
                }
                _ => {}
            }
        }
        let mut out = BTreeSet::new();
        for f in &prog.functions {
            let Some(body) = &f.body else { continue };
            // a parameter or capture assigned through writes into the caller's place
            let writes_through = |l: LocalId| f.params.iter().any(|p| p.local == l && p.mode == Mode::Editable)
                || f.closure.as_ref().is_some_and(|c| c.captures.iter().any(|c| c.local == l && matches!(c.mode, CaptureMode::Editable | CaptureMode::Implicit)));
            let mut by_exprs = HashSet::new();
            let mut by_stmts = HashSet::new();
            crate::visit_block_with(body, &mut |e| match &e.kind {
                ExprKind::Call { callee, args } => {
                    let (targets, open) = self.targets(f, callee);
                    if let Callee::Value(v) = callee { keep(v, &mut by_exprs); }
                    let followed = !open && !targets.is_empty() && targets.iter().all(|t| prog.function(t).is_some_and(|g| g.body.is_some()));
                    let launch = matches!(callee, Callee::Intrinsic(n) if matches!(n.as_str(), "Scope.launchBlocking" | "Scope.launchParallel"));
                    if followed || launch {
                        for a in args { keep(&a.value, &mut by_exprs); }
                    }
                }
                ExprKind::Closure { captures, .. } => for c in captures { keep(c, &mut by_exprs); },
                _ => {}
            }, &mut |s| match &s.kind {
                StmtKind::Let { init, .. } => keep(init, &mut by_stmts),
                StmtKind::Assign { place, value, .. } if place.proj.is_empty() && !writes_through(place.local) => keep(value, &mut by_stmts),
                StmtKind::Return(Some(v)) if !taken.contains(&f.name) => keep(v, &mut by_stmts),
                _ => {}
            });
            crate::visit_block(body, &mut |e| {
                let at = e as *const Expr;
                if holds_fn(&e.ty) && !by_exprs.contains(&at) && !by_stmts.contains(&at) {
                    out.extend(self.eval(f, e).fns);
                }
            });
        }
        out
    }

    /// Whether this function calls a value, or hands an intrinsic one, whose origin is not followed.
    fn calls_open(&self, f: &Function) -> bool {
        let mut open = false;
        if let Some(body) = &f.body {
            crate::visit_block(body, &mut |e| match &e.kind {
                ExprKind::Call { callee: Callee::Value(v), .. } => open |= self.eval(f, v).open,
                ExprKind::Call { callee: Callee::Intrinsic(_), args } => {
                    open |= args.iter().any(|a| matches!(strip(&a.value.ty), Type::Fn { .. }) && self.eval(f, &a.value).open);
                }
                _ => {}
            });
        }
        open
    }
}

pub fn value(prog: &Program, f: &Function, v: &Expr) -> bool {
    fn resolves(prog: &Program, f: &Function, v: &Expr, seen: &mut HashSet<LocalId>) -> bool {
        if callable(&v.ty) { return true; }
        match &v.kind {
            ExprKind::Call { callee: Callee::Func(n), .. } => prog.function(n).is_some_and(|g| callable(&g.ret)),
            ExprKind::FuncRef(n) | ExprKind::Closure { func: n, .. } => prog.function(n).is_some_and(|g| g.has(MARKER)),
            ExprKind::Temp { value, .. } => resolves(prog, f, value, seen),
            ExprKind::Place(p, _) if p.proj.is_empty() => {
                if callable(&f.locals[p.local as usize].ty) { return true; }
                if !seen.insert(p.local) { return false; }
                let mut found = false;
                if let Some(body) = &f.body {
                    crate::visit_block_with(body, &mut |_| {}, &mut |s| {
                        if let StmtKind::Let { local, init } = &s.kind {
                            if *local == p.local { found = resolves(prog, f, init, seen); }
                        }
                    });
                }
                found
            }
            _ => false,
        }
    }
    resolves(prog, f, v, &mut HashSet::new())
}

pub fn call(prog: &Program, f: &Function, callee: &Callee) -> bool {
    match callee {
        Callee::Func(n) => prog.function(n).is_some_and(|f| f.has(MARKER)),
        Callee::Value(v) => value(prog, f, v),
        _ => false,
    }
}

/// Mark a function type (behind a loan too) with the cancellable convention, unless it has it or is a source
/// `async fn`.
fn mark(t: &mut Type) {
    let t = match t {
        Type::Loan { inner, .. } => &mut **inner,
        t => t,
    };
    if let Type::Fn { modifiers, .. } = t {
        if !modifiers.iter().any(|m| m == MARKER || m == "async") {
            modifiers.push(MARKER.into());
            modifiers.push("async".into());
        }
    }
}

/// Keep source async and internal suspension distinct: a synchronous call still runs immediately,
/// and it observes cancellation only if its checkpoint runs on a pool. Returns the native builds it refuses.
pub fn prepare(prog: &mut Program) -> Vec<Refusal> {
    let mut identities = HashMap::new();
    for f in &prog.functions {
        if let Some(body) = &f.body {
            crate::visit_block(body, &mut |e| {
                if let ExprKind::FuncRef(name) | ExprKind::Closure { func: name, .. } = &e.kind {
                    if let Type::Fn { identity, .. } = strip(&e.ty) {
                        if !identity.is_empty() { identities.insert(identity.clone(), name.clone()); }
                    }
                }
            });
        }
    }
    let flow = Flow::build(prog);
    // Follow resolved bodies and callable values from each pool launch. A helper shared by
    // cooperative and pool work needs the cancellable convention in both contexts.
    let edges: HashMap<_, _> = prog.functions.iter().map(|f| {
        let mut called = BTreeSet::new();
        if let Some(body) = &f.body {
            crate::callees(body, prog, &mut called);
            crate::visit_block(body, &mut |e| match &e.kind {
                ExprKind::FuncRef(n) => { called.insert(n.clone()); }
                ExprKind::Call { callee: Callee::Value(v), .. } => called.extend(flow.eval(f, v).fns),
                // an intrinsic that takes a function value may call it in this frame
                ExprKind::Call { callee: Callee::Intrinsic(_), args } => {
                    for a in args.iter().filter(|a| matches!(strip(&a.value.ty), Type::Fn { .. })) { called.extend(flow.eval(f, &a.value).fns); }
                }
                _ => {}
            });
        }
        (f.name.clone(), called)
    }).collect();
    fn extend(roots: HashSet<String>, edges: &HashMap<String, BTreeSet<String>>) -> HashSet<String> {
        let mut reached = roots;
        let mut pending: Vec<_> = reached.iter().cloned().collect();
        while let Some(name) = pending.pop() {
            for n in edges.get(&name).into_iter().flatten() {
                if reached.insert(n.clone()) { pending.push(n.clone()); }
            }
        }
        reached
    }
    let recursive: HashSet<_> = edges.iter().filter_map(|(name, called)| {
        extend(called.iter().cloned().collect(), &edges).contains(name).then(|| name.clone())
    }).collect();
    // The launched work, and any launch whose work is not followed (D-1611).
    let mut roots = BTreeSet::new();
    let mut open_launches = Vec::new();
    for f in &prog.functions {
        if let Some(body) = &f.body {
            crate::visit_block(body, &mut |e| {
                if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                    if matches!(n.as_str(), "Scope.launchBlocking" | "Scope.launchParallel") {
                        for a in args.iter().skip(1) {
                            if flow.launched(f, &a.value, &mut roots) { open_launches.push((f.name.clone(), e.line, a.value.ty.clone())); }
                        }
                    }
                }
            });
        }
    }
    let escaped = flow.escaped();
    let mut pool = extend(roots.into_iter().collect(), &edges);
    // Pool work that runs a value (or a future) whose origin is not followed may run any value that escaped, or
    // any async function's body: all of them count as pool work.
    loop {
        let open = !open_launches.is_empty() || pool.iter().filter_map(|n| prog.function(n)).any(|f| flow.calls_open(f));
        if !open { break; }
        let more: HashSet<String> = escaped.iter().cloned()
            .chain(prog.functions.iter().filter(|f| f.has("async") && f.body.is_some()).map(|f| f.name.clone()))
            .filter(|n| !pool.contains(n)).collect();
        if more.is_empty() { break; }
        pool = extend(pool.into_iter().chain(more).collect(), &edges);
    }
    // A callee shared with pool work must remain cancellable. Such a recursive caller also
    // needs indirection, even if its own entry is cooperative; never suppress the pool checkpoint.
    let synchronous = extend(recursive.iter().filter(|n|
        !extend([(*n).clone()].into_iter().collect(), &edges).iter().any(|g| pool.contains(g))
    ).cloned().collect(), &edges);
    let mut cancelling: HashSet<String> = HashSet::new();
    loop {
        let mut next = cancelling.clone();
        for f in &prog.functions {
            let Some(body) = &f.body else { continue };
            if next.contains(&f.name) || synchronous.contains(&f.name) || f.has("async") || f.label.starts_with("test ") { continue; }
            let mut reaches = false;
            crate::visit_block(body, &mut |e| {
                if let ExprKind::Call { callee, .. } = &e.kind {
                    reaches |= match callee {
                        Callee::Intrinsic(n) => n == "checkpoint",
                        Callee::Func(n) => cancelling.contains(n),
                        Callee::Value(v) => flow.eval(f, v).fns.iter().any(|n| cancelling.contains(n))
                            || matches!(strip(&v.ty), Type::Fn { identity, .. } if identities.get(identity).is_some_and(|n| cancelling.contains(n))),
                        Callee::Virtual { .. } => false,
                    };
                }
            });
            if reaches { next.insert(f.name.clone()); }
        }
        if next == cancelling { break; }
        cancelling = next;
    }
    // Pool work that calls a value not followed, synchronously, when a value reaching checkpoint() that escaped
    // has its type: native code cannot make that call cancellable, so the build is refused (D-1611, X-1155).
    let mut refusals = Vec::new();
    let refuse = |function: &str, line: u32, ty: &Type, refusals: &mut Vec<Refusal>| {
        if callable(ty) || source_async(ty) { return; }
        let mut reaching: Vec<String> = escaped.iter().filter(|n| cancelling.contains(*n)).filter_map(|n| prog.function(n))
            .filter(|g| match strip(ty) {
                Type::Fn { params, ret, .. } => g.params.len() == params.len() && same_shape(&g.ret, ret),
                // a future not followed runs an async body, whose checkpoints await: its helpers are pool work above
                _ => false,
            })
            .map(|g| g.label.clone()).collect();
        if reaching.is_empty() { return; }
        reaching.sort();
        refusals.push((function.to_string(), line, format!(
            "pool work calls a function value the native lowering cannot follow (read from a field, an element, a payload or an intrinsic's result), and `{}`, which reaches checkpoint(), may be that value; native code cannot make that call observe cancellation: hand the closure to the launched work as a capture or a parameter (D-1611, D-1851)",
            reaching.join("`, `"))));
    };
    for (function, line, ty) in &open_launches { refuse(function, *line, ty, &mut refusals); }
    for f in prog.functions.iter().filter(|f| pool.contains(&f.name)) {
        let Some(body) = &f.body else { continue };
        crate::visit_block(body, &mut |e| {
            if let ExprKind::Call { callee: Callee::Value(v), .. } = &e.kind {
                let s = flow.eval(f, v);
                if s.open && !s.fns.iter().any(|n| cancelling.contains(n)) {
                    let ty = match &v.kind {
                        ExprKind::Place(p, _) if p.proj.is_empty() => &f.locals[p.local as usize].ty,
                        _ => &v.ty,
                    };
                    refuse(&f.name, e.line, ty, &mut refusals);
                }
            }
        });
    }
    // Creating a cold future or taking a function value does not execute its body.
    // Allocation reachability must follow calls and awaits, not the wider pool-reachability graph.
    let executed: HashMap<_, _> = prog.functions.iter().map(|f| {
        let mut called = HashSet::new();
        if let Some(body) = &f.body {
            crate::visit_block(body, &mut |e| {
                match &e.kind {
                    ExprKind::Call { callee: Callee::Func(n), .. } => {
                        if prog.function(n).is_some_and(|g| !g.has("async")) { called.insert(n.clone()); }
                    }
                    ExprKind::Call { callee: Callee::Value(v), .. } => {
                        for n in flow.eval(f, v).fns {
                            if prog.function(&n).is_some_and(|g| !g.has("async")) { called.insert(n); }
                        }
                    }
                    ExprKind::Await(v) => {
                        let mut awaited = BTreeSet::new();
                        flow.launched(f, v, &mut awaited);
                        called.extend(extend(awaited.into_iter().collect(), &edges));
                    }
                    _ => {}
                }
            });
        }
        (f.name.clone(), called)
    }).collect();
    let mut allocating: HashSet<String> = recursive.iter().filter(|n| cancelling.contains(*n)).cloned().collect();
    loop {
        let mut next = allocating.clone();
        for (name, called) in &executed {
            if called.iter().any(|n| allocating.contains(n)) { next.insert(name.clone()); }
        }
        if next == allocating { break; }
        allocating = next;
    }
    let reaches = |s: &Src| s.fns.iter().any(|n| cancelling.contains(n));
    let returns: HashSet<String> = flow.rets.iter().filter(|(_, s)| reaches(s)).map(|(n, _)| n.clone()).collect();
    // every binding, parameter and capture that may hold a cancellable value calls it cancellably
    let holders: HashSet<(String, LocalId)> = flow.locals.iter().filter(|(_, s)| reaches(s)).map(|(k, _)| k.clone()).collect();
    drop(flow);
    for f in &mut prog.functions {
        if returns.contains(&f.name) { mark(&mut f.ret); }
        if allocating.contains(&f.name) { f.modifiers.push(ALLOCATES.into()); }
        if cancelling.contains(&f.name) {
            f.modifiers.push(MARKER.into());
            if recursive.contains(&f.name) { f.modifiers.push(BOXED.into()); }
        }
        for (i, l) in f.locals.iter_mut().enumerate() {
            if holders.contains(&(f.name.clone(), i as LocalId)) { mark(&mut l.ty); }
        }
    }
    fortis_mir::names::map_types(prog, &mut |t| mark_type(t, &identities, &cancelling));
    refusals
}

fn mark_type(t: &mut Type, identities: &HashMap<String, String>, cancelling: &HashSet<String>) {
    match t {
        Type::Fn { identity, modifiers, params, ret, .. } => {
            if identities.get(identity).is_some_and(|n| cancelling.contains(n)) {
                if !modifiers.iter().any(|m| m == MARKER) { modifiers.push(MARKER.into()); modifiers.push("async".into()); }
            }
            for t in params { mark_type(t, identities, cancelling); }
            mark_type(ret, identities, cancelling);
        }
        Type::Named(n) => for t in &mut n.args { mark_type(t, identities, cancelling); },
        Type::Tuple(ts) => for t in ts { mark_type(t, identities, cancelling); },
        Type::Record(ts) => for (_, t) in ts { mark_type(t, identities, cancelling); },
        Type::Optional(t) | Type::Loan { inner: t, .. } => mark_type(t, identities, cancelling),
        _ => {},
    }
}


#[cfg(test)]
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn recursive_helpers_keep_their_existing_allocation_free_convention() {
        let mut p = fixture::build("noalloc func leaf() Int { checkpoint()\n return 7 }\nnoalloc func recursive(n: Int) Int { checkpoint()\n if n > 0 { return recursive(n - 1) }\n return leaf() }\nfunc main() { discard recursive(3) }\n");
        prepare(&mut p);
        assert!(p.functions.iter().all(|f| !f.has(MARKER)));
    }

    #[test]
    fn recursive_pool_helpers_use_cancellable_frames() {
        let mut p = fixture::build("func recursive(n: Int) Int { checkpoint()\n if n > 0 { return recursive(n - 1) }\n return 7 }\nasync func main() { scope tasks { let t = tasks.launchBlocking(fn once() Int => recursive(3))\n discard await t } }\n");
        prepare(&mut p);
        assert!(p.functions.iter().find(|f| f.label == "function recursive").unwrap().has(MARKER));
    }

    #[test]
    fn only_checkpoint_reachable_frames_change_convention() {
        let mut p = fixture::build("func leaf() { checkpoint() }\nfunc helper() { leaf() }\nfunc untouched() Int => 1\nfunc main() { helper() }\n");
        prepare(&mut p);
        for f in &p.functions {
            if f.label == "function untouched" { assert!(!function(f)); }
            if ["function leaf", "function helper", "function main"].contains(&f.label.as_str()) { assert!(f.has(MARKER), "{}", f.name); }
        }
    }
}

#[cfg(test)]
mod lowering_tests {
    use super::*;

    fn opts() -> crate::Options {
        crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false }
    }

    fn marked(p: &Program, label: &str) -> bool {
        p.functions.iter().find(|f| f.label == label).unwrap_or_else(|| panic!("no {label}")).has(MARKER)
    }

    #[test]
    fn captured_and_handed_on_callables_reach_pool_work() {
        // D-1611: a closure the launched work captures, one it hands to a function, one a closure it captures
        // captures, one a generic function calls, one a method made, and one a generic identity passed on
        for source in [
            include_str!("../../../../conformance/programs/task_cancel_captured_closure.ft"),
            include_str!("../../../../conformance/programs/task_cancel_captured_apply.ft"),
            include_str!("../../../../conformance/programs/task_cancel_captured_nested.ft"),
            include_str!("../../../../conformance/programs/task_cancel_captured_generic.ft"),
            include_str!("../../../../conformance/programs/task_cancel_captured_method.ft"),
            include_str!("../../../../conformance/programs/task_cancel_captured_identity.ft"),
        ] {
            let mut p = fixture::build(source);
            assert!(prepare(&mut p).is_empty());
            let recursive = p.functions.iter().find(|f| f.label == "function recursive").unwrap();
            assert!(recursive.has(MARKER) && recursive.has(BOXED));
            let code = crate::lower(&fixture::build(source), &opts()).unwrap().main_rs;
            assert!(!code.contains("checkpoint_sync()"), "{code}");
        }
    }

    #[test]
    fn a_parameter_called_on_the_pool_takes_the_cancellable_convention() {
        let mut p = fixture::build(include_str!("../../../../conformance/programs/task_cancel_captured_apply.ft"));
        prepare(&mut p);
        let apply = p.functions.iter().find(|f| f.label == "function apply").unwrap();
        assert!(apply.has(MARKER));
        assert!(callable(&apply.locals[apply.params[0].local as usize].ty));
    }

    #[test]
    fn a_wrapper_closure_captures_its_cancellable_parameter() {
        // D-1615: `wrap` builds a closure calling its parameter; the closure, its capture and wrap's result follow it
        let mut p = fixture::build(include_str!("../../../../conformance/programs/task_cancel_compose_wrapper.ft"));
        prepare(&mut p);
        let wrap = p.functions.iter().find(|f| f.label == "function wrap").unwrap();
        assert!(callable(&wrap.ret));
        let inner = p.functions.iter().find(|f| f.closure.is_some() && f.module == "main" && f.closure.as_ref().unwrap().captures.iter().any(|c| c.name == "work")).unwrap();
        assert!(inner.has(MARKER));
        assert!(callable(&inner.locals[inner.closure.as_ref().unwrap().captures[0].local as usize].ty));
    }

    #[test]
    fn a_shared_identity_wrapper_makes_its_synchronous_caller_cancellable() {
        // D-1616: `plain` calls what `pick` returned, which may be pool work's closure
        let source = include_str!("../../../../conformance/programs/task_cancel_shared_wrapper.ft");
        let mut p = fixture::build(source);
        prepare(&mut p);
        assert!(marked(&p, "function plain"));
        assert!(crate::lower(&fixture::build(source), &opts()).is_ok());
    }

    #[test]
    fn an_interface_method_calling_a_cancellable_callback_is_refused_by_name() {
        // D-1599: the callback's convention reaches `Spinner.step` through the dispatched call, so X-1146 names it
        let source = include_str!("../../../../conformance/known-defects/d1599_interface_callback_checkpoint.ft");
        let mut p = fixture::build(source);
        prepare(&mut p);
        assert!(marked(&p, "method Spinner.step"));
        let errors = crate::lower(&fixture::build(source), &opts()).err().expect("refused");
        assert!(errors.iter().any(|e| e.function.ends_with("Spinner.step") && e.message.contains("cancellable trait")));
    }

    #[test]
    fn pool_work_calling_a_value_not_followed_is_refused_when_a_checkpoint_may_be_it() {
        // D-1611, D-1851: the closure reaches the call through a class field and a pattern
        let mut p = fixture::build(include_str!("../../../../conformance/known-defects/d1851_pool_closure_from_field.ft"));
        let refusals = prepare(&mut p);
        assert_eq!(refusals.len(), 1);
        assert!(refusals[0].2.contains("D-1611") && refusals[0].2.contains("reaches checkpoint()"));
        // the helper the escaped closure reaches is pool work, so it never keeps the synchronous checkpoint
        assert!(marked(&p, "function recursive"));
    }

    #[test]
    fn a_cooperative_closure_call_keeps_the_synchronous_recursive_helper() {
        let source = "func recursive(n: Int) Int { checkpoint()\n if n > 0 { return recursive(n - 1) }\n return 7 }\nfunc main() { let f = fn() Int => recursive(3)\n discard f() }\n";
        let mut p = fixture::build(source);
        assert!(prepare(&mut p).is_empty());
        assert!(!marked(&p, "function recursive"));
        assert!(crate::lower(&fixture::build(source), &opts()).unwrap().main_rs.contains("checkpoint_sync()"));
    }

    #[test]
    fn futures_returned_from_several_returns_are_one_choice() {
        // D-1617
        for source in [
            include_str!("../../../../conformance/programs/task_returned_branch_future.ft"),
            include_str!("../../../../conformance/programs/task_returned_branch_join.ft"),
        ] {
            let code = crate::lower(&fixture::build(source), &opts()).unwrap().main_rs;
            assert!(code.contains("rt::task::first(") && code.contains("rt::task::rest("), "{code}");
        }
        let single = crate::lower(&fixture::build(include_str!("../../../../conformance/programs/task_returned_future.ft")), &opts()).unwrap().main_rs;
        assert!(!single.contains("rt::task::first("));
    }

    #[test]
    fn a_future_chosen_by_an_expression_of_different_futures_is_one_choice() {
        // D-1852: each branch's future is its place in the nest D-1617 gives the futures of several `return`s
        let lowered = |body: &str| crate::lower(&fixture::build(&format!("import fortis.host {{ Console }}\nasync func a(n: Int) Int => n\nasync func b(n: Int) Int => n\nasync func c(n: Int) Int => n\n{body}\nasync func main(console: Console) {{\n  let n = await pick(1)\n  console.print(\"${{n}}\")\n}}\n")), &opts()).unwrap().main_rs;
        let code = lowered("func pick(n: Int) Future[Int] {\n  return match n {\n    0 => a(1)\n    1 => b(2)\n    _ => c(3)\n  }\n}");
        for place in ["rt::task::first(", "rt::task::rest(rt::task::first(", "rt::task::rest(rt::task::rest("] {
            assert!(code.contains(place), "{place}: {code}");
        }
        // a nested choice is one place of the outer one, and a block's inner `give` of another type is not a future
        let code = lowered("func pick(n: Int) Future[Int] {\n  return if n == 0 {\n    let k = if n == 0 { give 1 } else { give 2 }\n    give a(k)\n  } else {\n    give if n == 1 { give b(2) } else { give c(3) }\n  }\n}");
        assert_eq!((code.matches("rt::task::first(").count(), code.matches("rt::task::rest(").count()), (2, 2), "{code}");
        // one future made by either branch of an `if` has one type, and needs no choice
        let code = lowered("func pick(n: Int) Future[Int] {\n  return if n == 0 { give a(1) } else { give a(2) }\n}");
        assert!(!code.contains("rt::task::first("), "{code}");
    }

    #[test]
    fn a_generic_call_giving_a_closure_that_returns_a_closure_boxes_the_inner_result() {
        // D-1607: `seal[T]` returns `fn once() T` with T a closure, which every other value of that type boxes
        let lowered = crate::lower(&fixture::build(include_str!("../../../../conformance/programs/exec_generic_closure_result.ft")), &opts()).unwrap();
        assert!(lowered.main_rs.contains("::std::boxed::Box::new(__g("));
        assert_eq!(lowered.audit.boxed_closures, 0);
    }

    #[test]
    fn a_tuple_holding_a_loan_into_a_tuple_of_values_is_refused_by_name() {
        // D-1596
        let errors = crate::lower(&fixture::build(include_str!("../../../../conformance/known-defects/d1596_tuple_loan_argument.ft")), &opts()).err().expect("refused");
        assert!(errors.iter().any(|e| e.message.contains("D-1596") && e.message.contains("szs")));
    }

    #[test]
    fn an_aggregate_holding_a_loan_into_an_aggregate_of_values_is_refused_by_name() {
        // D-360: a loan in an optional (`(xs.get(0), 1)`), in a record, in a nested tuple, given to a parameter that is a
        // tuple or a record of values, by a literal or a local, to a function or a method
        let errors = crate::lower(&fixture::build(include_str!("../../../../conformance/known-defects/d360_native_aggregate_loans.ft")), &opts()).err().expect("refused");
        assert!(errors.iter().any(|e| e.message.contains("D-360") && e.message.contains("function show") && e.message.contains("parameter `p` is a tuple of values")), "{errors:?}");
        let head = "import fortis.host { Console }\nclass Token {\n  label: String\n}\n";
        let refused = |body: &str, shape: &str| {
            let errors = crate::lower(&fixture::build(&format!("{head}{body}")), &opts()).err().unwrap_or_else(|| panic!("not refused: {body}"));
            assert!(errors.iter().any(|e| e.message.contains("D-360") && e.message.contains(shape)), "{errors:?}");
        };
        refused("func show(console: Console, p: (Token?, Int)) {\n  console.print(\"${p.1}\")\n}\nfunc main(console: Console) {\n  let mut xs: List[Token] = List.default()\n  xs.push(Token(label: \"a\"))\n  let t = (xs.get(0), 1)\n  show(console, t)\n}\n", "a tuple of values");
        refused("func show(console: Console, p: { item: Token?, n: Int }) {\n  console.print(\"${p.n}\")\n}\nfunc main(console: Console) {\n  let mut xs: List[Token] = List.default()\n  xs.push(Token(label: \"a\"))\n  show(console, { item: xs.get(0), n: 1 })\n}\n", "a record of values");
        refused("func show(console: Console, p: { item: Token, n: Int }) {\n  console.print(\"${p.n}\")\n}\nfunc main(console: Console) {\n  let own = Token(label: \"o\")\n  show(console, { item: alias own, n: 1 })\n}\n", "a record of values");
        refused("func show(console: Console, p: ((Token?, Int), Int)) {\n  console.print(\"${p.1}\")\n}\nfunc main(console: Console) {\n  let mut xs: List[Token] = List.default()\n  xs.push(Token(label: \"a\"))\n  show(console, ((xs.get(0), 1), 2))\n}\n", "a tuple of values");
        refused("class Shower {\n  tag: Int\n  func show(self, console: Console, p: (Token?, Int)) {\n    console.print(\"${p.1} ${self.tag}\")\n  }\n}\nfunc main(console: Console) {\n  let mut xs: List[Token] = List.default()\n  xs.push(Token(label: \"a\"))\n  let s = Shower(tag: 3)\n  s.show(console, (xs.get(0), 1))\n}\n", "method Shower.show");
        // a trivial element is copied, and a generic parameter is instantiated at the call: both build
        let built = |body: &str| { crate::lower(&fixture::build(&format!("{head}{body}")), &opts()).unwrap_or_else(|e| panic!("{e:?}")); };
        built("func show(console: Console, p: (Int?, Int)) {\n  console.print(\"${p.0 ?? 0} ${p.1}\")\n}\nfunc main(console: Console) {\n  let xs = List.of(4, 5)\n  show(console, (xs.get(0), 1))\n}\n");
        built("func count[T](p: (T?, Int)) Int {\n  return if p.0 == null { give 0 } else { give p.1 }\n}\nfunc main(console: Console) {\n  let mut xs: List[Token] = List.default()\n  xs.push(Token(label: \"a\"))\n  console.print(\"${count((xs.get(0), 1))}\")\n}\n");
    }

    #[test]
    fn a_closure_in_a_collection_field_is_refused_with_its_dynamic_form() {
        // D-2305: a class field or an enum payload whose collection or cell holds a closure, directly or through a class
        let errors = crate::lower(&fixture::build(include_str!("../../../../conformance/known-defects/d2305_class_field_function_list_native.ft")), &opts()).err().expect("refused");
        assert!(errors.iter().any(|e| e.message.contains("D-2305") && e.message.contains("field `fs`") && e.message.contains("declare it `List[dynamic fn(Int) Int]`")), "{errors:?}");
        let head = "import fortis.host { Console }\nfunc inc(x: Int) Int => Int.wrappingAdd(x, 1)\n";
        let refused = |body: &str, fix: &str| {
            let errors = crate::lower(&fixture::build(&format!("{head}{body}")), &opts()).err().unwrap_or_else(|| panic!("not refused: {body}"));
            assert!(errors.iter().any(|e| e.message.contains("D-2305") && e.message.contains(fix)), "{errors:?}");
        };
        refused("class Steps {\n  fs: Map[String, fn(Int) Int]\n}\nfunc main(console: Console) {\n  let mut m: Map[String, fn(Int) Int] = Map.default()\n  m.set(\"a\", move inc)\n  let s = Steps(fs: move m)\n  console.print(\"${s.fs.count()}\")\n}\n", "`Map[String, dynamic fn(Int) Int]`");
        refused("class Steps {\n  f: Shared[fn(Int) Int]\n}\nfunc main(console: Console) {\n  let s = Steps(f: Shared.create(move inc))\n  console.print(\"made\")\n}\n", "`Shared[dynamic fn(Int) Int]`");
        refused("enum Plan {\n  Many(fs: List[fn(Int) Int])\n  Idle\n}\nfunc count(p: Plan) Int {\n  return match p {\n    Many(fs) => fs.count()\n    Idle => 0\n  }\n}\nfunc main(console: Console) {\n  console.print(\"${count(Plan.Many(fs: List.of(move inc)))}\")\n}\n", "variant `Many`");
        refused("class Hook {\n  f: fn(Int) Int\n}\nclass Steps {\n  hs: List[Hook]\n}\nfunc main(console: Console) {\n  let s = Steps(hs: List.of(Hook(f: move inc)))\n  console.print(\"${s.hs.count()}\")\n}\n", "make the closure field of the class it holds `dynamic fn`");
        // a declaration nothing uses, a generic class made over a function type, and the dynamic form all build
        let built = |body: &str| { crate::lower(&fixture::build(&format!("{head}{body}")), &opts()).unwrap_or_else(|e| panic!("{e:?}")); };
        built("class Steps {\n  fs: List[fn(Int) Int]\n}\nfunc main(console: Console) {\n  console.print(\"end\")\n}\n");
        built("class Steps[T] {\n  fs: List[T]\n}\nfunc main(console: Console) {\n  let s = Steps[fn(Int) Int](fs: List.of(move inc))\n  console.print(\"${s.fs.count()}\")\n}\n");
        built("class Steps {\n  fs: List[dynamic fn(Int) Int]\n}\nfunc main(console: Console) {\n  let s = Steps(fs: List.of(move inc))\n  console.print(\"${s.fs.count()}\")\n}\n");
    }

    #[test]
    fn a_closure_in_a_payload_is_refused_and_an_unused_declaration_builds() {
        // D-1608
        let errors = crate::lower(&fixture::build(include_str!("../../../../conformance/known-defects/d1608_closure_payload_native.ft")), &opts()).err().expect("refused");
        assert!(errors.iter().any(|e| e.function.ends_with("pick") && e.message.contains("variant `Full`")));
        let code = crate::lower(&fixture::build(include_str!("../../../../conformance/programs/exec_enum_closure_payload_declared.ft")), &opts()).unwrap().main_rs;
        assert!(!code.contains("impl FnOnce() -> i64 }"));
    }
    #[test]
    fn synchronous_helpers_methods_and_values_propagate_cancellation() {
        for source in [
            include_str!("../../../../conformance/programs/task_cancel_sync_blocking.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_callback.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_parallel.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_nested.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_method.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_value.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_abandonable.ft"),
        ] {
            let p = fixture::build(source);
            let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
            let lowered = crate::lower(&p, &opts).unwrap();
            assert!(!lowered.main_rs.contains("checkpoint_sync"));
            assert!(lowered.main_rs.contains("return Err(__cancelled)"));
            assert!(lowered.main_rs.contains("checkpoint().await"));
        }
    }

    #[test]
    fn recursive_pool_noalloc_is_refused_with_the_function_and_reason() {
        let p = fixture::build(include_str!("../../../../conformance/known-defects/d1531_recursive_checkpoint_helper.ft"));
        let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        let errors = crate::lower(&p, &opts).err().expect("boxing cannot satisfy noalloc");
        assert!(errors.iter().any(|e| e.function.ends_with("recursive") && e.message.contains("noalloc") && e.message.contains("boxing")));
    }

    #[test]
    fn recursive_pool_calls_are_boxed_but_cooperative_control_is_not() {
        let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        let pool = fixture::build(include_str!("../../../../conformance/programs/task_cancel_recursive_sync.ft"));
        assert!(crate::lower(&pool, &opts).unwrap().main_rs.contains("Box::pin(recursive("));
        let cooperative = fixture::build(include_str!("../../../../conformance/programs/task_checkpoint_recursive_sync.ft"));
        let code = crate::lower(&cooperative, &opts).unwrap().main_rs;
        assert!(!code.contains("Box::pin(recursive("));
        assert!(code.contains("checkpoint_sync()"));
    }

    #[test]
    fn mutual_recursion_through_bound_values_is_boxed() {
        let p = fixture::build(include_str!("../../../../conformance/programs/task_cancel_recursive_bound.ft"));
        let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        let code = crate::lower(&p, &opts).unwrap().main_rs;
        assert!(code.contains("Box::pin("));
        assert!(!code.contains("checkpoint_sync()"));
    }

    #[test]
    fn noalloc_caller_cannot_hide_boxing_in_an_unclaimed_recursive_helper() {
        let source = "func recursive(n: Int) Int { checkpoint()\n if n > 0 { return recursive(n - 1) }\n return 7 }\nnoalloc func caller() Int => recursive(3)\nasync func main() { scope tasks { let t = tasks.launchBlocking(fn once() Int => caller())\n discard await t } }\n";
        let p = fixture::build(source);
        let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        let errors = crate::lower(&p, &opts).err().expect("noalloc is transitive");
        assert!(errors.iter().any(|e| e.function.ends_with("caller") && e.message.contains("boxing")));
    }

    #[test]
    fn noalloc_cold_factory_does_not_execute_its_recursive_future() {
        let p = fixture::build(include_str!("../../../../conformance/programs/task_recursive_cold_noalloc.ft"));
        let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
        assert!(crate::lower(&p, &opts).is_ok());
    }

    #[test]
    fn intrinsic_futures_keep_their_names_and_cold_state() {
        for source in [
            include_str!("../../../../conformance/programs/task_intrinsic_sleep_nested.ft"),
            include_str!("../../../../conformance/programs/task_intrinsic_lock_bound_join.ft"),
        ] {
            let p = fixture::build(source);
            let opts = crate::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
            let lowered = crate::lower(&p, &opts).unwrap();
            let expected = if source.contains("clock.sleep") { "Clock.sleep" } else { "Mutex.lock" };
            assert!(lowered.main_rs.contains(&format!("FutureValue::new({expected:?}")));
            if expected == "Mutex.lock" { assert!(lowered.main_rs.contains("let __mutex = ") && lowered.main_rs.contains(".lock() }")); }
        }
    }
}
