//! Which pool work runs on a pool's threads natively, and which on the scheduler's thread (Language Reference 12.5,
//! 12.7; D-1526, D-1809, D-1810; X-1252, for review).
//!
//! Pooled work's future is made and polled on one pool thread (`fortis-native` `pool.rs`), so only what crosses to
//! that thread must be `Send + 'static` in Rust: the captures a `launchBlocking` lambda owns, or the arguments a
//! `launchParallel` call owns, and the result. Blocking work qualifies when it is a lambda written at the launch whose
//! captures are all owned (bare, `copy` or `move`; a loan is never `'static`) and whose captures' and result's types
//! are plain data (`plain`): no `Shared`, `Weak` or `Mutex` handle, which tasks running at once would change out of the
//! interpreter's order (D-3048). A `dynamic` value, a function value, a future, a task, a type parameter, a `Random` and
//! the kits' per-request and transaction handles are not plain either. Parallel work qualifies on the same terms for
//! its call's arguments, its receiver included, which hold no host authority but a `Console` (`reaches_the_world`),
//! and when its body suspends only at `checkpoint()` (`parallel`). Work that does not qualify keeps running on the
//! scheduler's thread, and the build says so with the reason (`E-INT-004`), never silently. Every decision errs that
//! way, the review findings of 11 December's rule: work is pooled only when the lowering proves it shares nothing, and
//! anything it cannot follow stays on the scheduler's thread.
//!
//! Pooled work may start, or go on past a checkpoint, before its task's turn; that run is speculative, and dropped when
//! the logical schedule cancels the task or never starts it (`fortis-native` `task.rs`; X-1321). Work whose captures
//! or arguments the program sees consumed when its task never starts (a failure, reported as abandoned; a value with a
//! `cleanup` or an `Abandonable` one, which runs; 12.3, D-1603) is pooled but starts only at its task's turn
//! (`Task::at_turn`), so its captures are consumed as on the other backends and never by a speculative start
//! (`consumed_observably`; X-1321, D-2094). Work that does not provably unwind silently never goes on past a checkpoint
//! before its turn (`unwinds_silently`, `Task::no_ahead`; D-3096).

use std::collections::HashSet;

use fortis_mir::model::*;
use fortis_types::types::Type;

use crate::types::{args_of, callable_slots, name_of, user_type};

/// The operations of the scheduler's own executor: a future that reaches one suspends on that executor, so it is
/// never polled on a worker thread (12.5; D-1810).
const SCHEDULER_OPERATIONS: &[&str] = &["Clock.sleep", "Mutex.lock", "join", "Task.abandon", "Scope.launch", "Scope.launchParallel", "Scope.launchBlocking", "Scope.detach"];

/// How pooled work may run ahead of its task's turn (12.4, 12.5): `at_turn`, it starts only at its turn (what it owns,
/// its captures, arguments or result, is consumed observably if the task never starts); `ahead`, it may go on past a
/// checkpoint before its turn, which only work that unwinds silently may (`unwinds_silently`), since a cancellation
/// there drops that run (review findings of 11 December; D-3096).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub at_turn: bool,
    pub ahead: bool,
}

/// The runtime call that holds pooled work to its placement (`fortis-native` task.rs `Task::at_turn`, `Task::no_ahead`).
pub fn turn_call(placement: Placement) -> &'static str {
    if placement.at_turn {
        ".at_turn()"
    } else if !placement.ahead {
        ".no_ahead()"
    } else {
        ""
    }
}

/// Where native code runs the future a `launchParallel` launches (temporaries removed): `Ok(placement)` on the CPU
/// worker pool, or `Err(reason)` on the scheduler's thread (Language Reference 12.5; D-1810).
///
/// The future is made on a worker thread from the arguments its call owns (`fortis-native` `pool.rs`), so it is a
/// call of a declared `async` function written at the launch, and its arguments and its result may cross
/// (`sendable`). Its body, with every `async` function it awaits, suspends only at `checkpoint()` and at awaits of
/// declared `async` functions: a sleep, `await m.lock()`, a `scope`, a `join`, or an await of a future the lowering
/// cannot follow to its function suspends on the scheduler's own executor.
pub fn parallel(prog: &Program, fut: &Expr) -> Result<Placement, String> {
    let mut fut = fut;
    while let ExprKind::Temp { value, .. } = &fut.kind {
        fut = value;
    }
    let not_a_call = || Err("its future is not a call of an `async` function written at the launch".to_string());
    let ExprKind::Call { callee: Callee::Func(name), args } = &fut.kind else { return not_a_call() };
    let Some(f) = prog.function(name).filter(|f| f.has("async") && f.body.is_some()) else { return not_a_call() };
    // a type parameter anywhere in a parameter's type (`T?`, `List[T]`) makes it generic: its native code names `T`,
    // which the made future cannot (deep review of 11 December, P1-1; D-3162)
    if !f.bounds.is_empty() || f.params.iter().any(|p| crate::gen::mentions_type_param(&f.locals[p.local as usize].ty)) {
        return Err(format!("`{}` is generic", crate::gen::source_name(f)));
    }
    let mut at_turn = false;
    for p in &f.params {
        let ty = args.iter().find(|a| a.param == p.name).map_or_else(|| f.locals[p.local as usize].ty.clone(), |a| a.value.ty.clone());
        if let Some(why) = crossing(prog, &ty) {
            return Err(format!("its argument `{}` {why}", p.name));
        }
        // a host authority's effects (a file written, a request sent, a message queued, the time read) are the
        // interpreter's only in its order: CPU work that holds one stays on the scheduler's thread (review findings of
        // 11 December; D-3048)
        if reaches_the_world(prog, &ty, &mut Vec::new()) {
            return Err(format!("its argument `{}` {AUTHORITY}", p.name));
        }
        at_turn |= consumed_observably(prog, &ty, &mut Vec::new());
    }
    let Some(result) = args_of(&fut.ty).first().cloned() else { return not_a_call() };
    if let Some(why) = crossing(prog, &result) {
        return Err(format!("its result {why}"));
    }
    // a result whose consumption runs code (an `Abandonable` value, a `cleanup`) is never made by a run the logical
    // schedule then drops; a failure it makes is dropped with that run, as the interpreter never makes it (D-3095)
    at_turn |= consumed_by_code(prog, &result, &mut Vec::new());
    // an `@observe` frame's record and telemetry come from no run the logical schedule drops (D-3161)
    at_turn |= observed(prog, &[name.clone()]);
    match scheduler_bound(prog, name) {
        Some(why) => Err(why),
        None => Ok(Placement { at_turn, ahead: !at_turn && unwinds_silently(prog, &[name.clone()]) }),
    }
}

/// Why `launchParallel` work holding a host authority stays on the scheduler's thread: the words the checkers' record
/// uses (fortis-types typer/pool_placement.rs, checker/pool_placement.py).
pub const AUTHORITY: &str = "holds a host authority other than a `Console` (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an `Outbox` and the like), whose effects tasks running at once would make out of the interpreter's order";

/// The standard host authorities whose operations act outside the program: CPU work holding one is not pooled.
const WORLD: &[&str] = &["FileSystem", "File", "Network", "Client", "Database", "Mailer", "Outbox", "Process", "RawSql", "Clock", "Environment", "Supervisor", "SecretAccess", "Session"];

/// Why a value of `ty` cannot cross to a worker thread natively, or `None`: the words the checkers' record uses
/// (fortis-types typer/pool_placement.rs, checker/pool_placement.py). A `Shared`, `Weak` or `Mutex` handle is `Arc`
/// natively and could cross, but pooled tasks run at once with their siblings and ahead of their turns, so a shared
/// value one of them changes, or a lock one of them holds, would not be met in the interpreter's order: work holding
/// one stays on the scheduler's thread (review findings of 11 December; D-3048).
fn crossing(prog: &Program, ty: &Type) -> Option<&'static str> {
    if !sendable(prog, ty, &mut Vec::new(), true) {
        return Some("natively holds a value bound to the program's thread (a function value, a `dynamic` value, a type parameter's value, a `Random`, or a kit's per-request or transaction handle)");
    }
    (!plain(prog, ty, &mut Vec::new())).then_some(
        "holds a `Shared`, `Weak` or `Mutex` handle, whose shared value pooled tasks running at once would not meet in the interpreter's order",
    )
}

/// Every function the work's code reaches from `roots`, through every call, function reference and lambda of every
/// expression of every body, or `None` when it reaches code the lowering cannot account for: a call of a function
/// value, a function it cannot find or a function of the program's own with no body.
fn reached<'p>(prog: &'p Program, roots: &[String]) -> Option<Vec<&'p Function>> {
    let mut seen = HashSet::new();
    let mut pending: Vec<String> = roots.to_vec();
    let mut out = Vec::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let f = prog.function(&name)?;
        out.push(f);
        // a library operation the runtime implements runs no code of the program's
        let Some(body) = &f.body else {
            if is_user_module(&f.module) {
                return None;
            }
            continue;
        };
        let mut open = false;
        crate::visit_block_with(
            body,
            &mut |e| match &e.kind {
                ExprKind::Call { callee: Callee::Value(_), .. } => open = true,
                ExprKind::Call { callee: Callee::Func(n), .. } | ExprKind::FuncRef(n) | ExprKind::Closure { func: n, .. } => pending.push(n.clone()),
                ExprKind::Call { callee: Callee::Virtual { method }, .. } => {
                    for t in &prog.types {
                        for (m, imp) in &t.methods {
                            if m == method {
                                pending.push(imp.clone());
                            }
                        }
                    }
                }
                _ => {}
            },
            &mut |_| {},
        );
        if open {
            return None;
        }
    }
    Some(out)
}

/// Whether the work's code, from `roots` and every function it calls or awaits, provably unwinds silently: it registers
/// no `defer`, is no `@observe` function's (whose frame its unwinding writes), holds no value the program may see
/// consumed (a `cleanup`, an `Abandonable` value, a failure, or a `dynamic` value, a type parameter's value or a
/// function value, which may be one) and reaches no code the lowering cannot account for (`reached`). Only such work
/// may go on past a checkpoint before its task's turn: when the logical schedule then cancels it at that checkpoint
/// the run is dropped, and with it what unwinding there would have written or committed (12.4; review findings of 11
/// December; D-3096, D-3161).
pub fn unwinds_silently(prog: &Program, roots: &[String]) -> bool {
    let Some(functions) = reached(prog, roots) else { return false };
    functions.iter().all(|f| {
        f.observe.is_none()
            && !f.locals.iter().any(|l| consumed_observably(prog, &l.ty, &mut Vec::new()))
            && f.body.as_ref().is_none_or(|body| {
                let mut deferred = !body.defers.is_empty();
                crate::visit_block_with(body, &mut |_| {}, &mut |st| deferred |= matches!(st.kind, StmtKind::Defer(_)));
                !deferred
            })
    })
}

/// Whether the work's code reaches an `@observe` function, whose frame is written as a record and to telemetry when it
/// ends, or code the lowering cannot account for: such work starts only at its task's turn, so no run the logical
/// schedule drops, or never runs, writes a frame (deep review of 11 December, P0-5; D-3161).
pub fn observed(prog: &Program, roots: &[String]) -> bool {
    reached(prog, roots).is_none_or(|functions| functions.iter().any(|f| f.observe.is_some()))
}

/// The first operation of the scheduler's own executor that the `async` function `root` reaches, through the `async`
/// functions it awaits, as the reason its future is not polled on a worker thread; `None` when it reaches none.
/// Synchronous code reaches none: it suspends only at `checkpoint()`, which pool work observes on its own thread.
fn scheduler_bound(prog: &Program, root: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let mut pending = vec![root.to_string()];
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(f) = prog.function(&name) else { continue };
        let Some(body) = &f.body else { continue };
        let who = crate::gen::source_name(f);
        let mut why: Option<String> = None;
        let mut scoped = false;
        let mut awaited = Vec::new();
        crate::visit_block_with(
            body,
            &mut |e| {
                if why.is_some() {
                    return;
                }
                match &e.kind {
                    ExprKind::Call { callee: Callee::Intrinsic(n), .. } if SCHEDULER_OPERATIONS.contains(&n.as_str()) => {
                        why = Some(format!("`{who}` reaches `{n}`, which suspends on the scheduler's executor"));
                    }
                    ExprKind::Await(v) => {
                        let mut v = &**v;
                        while let ExprKind::Temp { value, .. } = &v.kind {
                            v = value;
                        }
                        match &v.kind {
                            ExprKind::Call { callee: Callee::Func(g), .. } if prog.function(g).is_some_and(|g| g.has("async") && g.body.is_some()) => awaited.push(g.clone()),
                            ExprKind::Call { callee: Callee::Intrinsic(n), .. } => why = Some(format!("`{who}` awaits `{n}`, which suspends on the scheduler's executor")),
                            _ => why = Some(format!("`{who}` awaits a future the build does not follow to a declared `async` function, which may suspend on the scheduler's executor")),
                        }
                    }
                    _ => {}
                }
            },
            &mut |st| scoped |= matches!(st.kind, StmtKind::Scope { .. }),
        );
        if scoped {
            return Some(format!("`{who}` opens a `scope`, whose tasks run on the scheduler's executor"));
        }
        if why.is_some() {
            return why;
        }
        pending.extend(awaited);
    }
    None
}

/// Where native code runs `work`, the operand of `launchBlocking` (temporaries removed), whose function type's result is
/// `result`: `Ok(placement)` on the blocking pool, or `Err(reason)` on the scheduler's thread (Language Reference 12.5;
/// D-1526, D-1809).
pub fn blocking(prog: &Program, work: &Expr, result: &Type) -> Result<Placement, String> {
    let ExprKind::Closure { func, captures } = &work.kind else {
        return Err("its work is not a lambda written at the launch".to_string());
    };
    let Some(lambda) = prog.function(func) else { return Err("its work is not a lambda written at the launch".to_string()) };
    let defs = lambda.closure.as_ref().map(|c| c.captures.clone()).unwrap_or_default();
    let mut at_turn = false;
    for (i, c) in captures.iter().enumerate() {
        let name = defs.get(i).map_or("a capture", |d| d.name.as_str());
        if defs.get(i).is_some_and(|d| !matches!(d.mode, CaptureMode::Value | CaptureMode::Copy | CaptureMode::Move)) {
            return Err(format!("it captures `{name}` as a loan, which never leaves its owner's thread"));
        }
        if let Some(why) = crossing(prog, &c.ty) {
            return Err(format!("its capture `{name}` {why}"));
        }
        at_turn |= consumed_observably(prog, &c.ty, &mut Vec::new());
    }
    if defs.len() > captures.len() && defs[captures.len()..].iter().any(|d| !matches!(d.mode, CaptureMode::Value | CaptureMode::Copy | CaptureMode::Move)) {
        return Err("it captures a loan, which never leaves its owner's thread".to_string());
    }
    if let Some(why) = crossing(prog, result) {
        return Err(format!("its result {why}"));
    }
    at_turn |= consumed_by_code(prog, result, &mut Vec::new()) || observed(prog, &[func.clone()]);
    Ok(Placement { at_turn, ahead: !at_turn && unwinds_silently(prog, &[func.clone()]) })
}

/// Whether the program sees a value of `ty` consumed when the work that owns it never runs (12.3, 12.5; D-1603): it
/// holds a failure, which the scope reports as abandoned, or a value of a declared type with a `cleanup`, an
/// `Abandonable` one or an error, whose consumption runs or reports (the completed-value consumer, `gen.rs`
/// `completed_value_body`). A standard type is judged by its name and its type arguments.
pub fn consumed_observably(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    consumed(prog, ty, seen, true)
}

/// Whether consuming a value of `ty` runs the program's code: it holds a value of a declared type with a `cleanup` or
/// an `Abandonable` one (`consumed_observably` without failures).
pub fn consumed_by_code(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    consumed(prog, ty, seen, false)
}

fn consumed(prog: &Program, ty: &Type, seen: &mut Vec<String>, failures: bool) -> bool {
    match ty {
        // a `dynamic` value, a type parameter's value or a function value (its captures) may hold any value: counted
        // as consumed observably, since nothing proves otherwise (review findings of 11 December; D-3096)
        Type::Dynamic(_) | Type::TypeParam(_) | Type::Fn { .. } | Type::Unknown(_) => true,
        Type::Optional(inner) => consumed(prog, inner, seen, failures),
        Type::Tuple(items) => items.iter().any(|t| consumed(prog, t, seen, failures)),
        Type::Record(fields) => fields.iter().any(|(_, t)| consumed(prog, t, seen, failures)),
        Type::Named(_) | Type::Refined { .. } => {
            let Some(name) = name_of(ty) else { return false };
            if failures && matches!(name, "Outcome" | "Failure") {
                return true;
            }
            let args = args_of(ty);
            if args.iter().any(|t| consumed(prog, t, seen, failures)) {
                return true;
            }
            let standard = match ty {
                Type::Named(n) => fortis_types::decls::is_standard(&n.package),
                Type::Refined { base, .. } => fortis_types::decls::is_standard(&base.package),
                _ => false,
            };
            // the standard library's declared types are judged as the program's are (a library value with a `cleanup`
            // or an `Abandonable` one is consumed observably too), but the runtime's own types by their names alone
            let Some(def) = prog.type_def(name).filter(|_| !standard || !crate::BUILTIN_TYPES.contains(&name)) else { return false };
            if def.cleanup.is_some() || def.implements.iter().any(|i| i == "Abandonable") || (failures && matches!(def.kind, TypeKind::Error { .. })) {
                return true;
            }
            if seen.contains(&def.name) {
                return false;
            }
            seen.push(def.name.clone());
            let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
            let field = |t: &Type, seen: &mut Vec<String>| consumed(prog, &crate::subst_tparams(t, &subst), seen, failures);
            let held = match &def.kind {
                TypeKind::Newtype { repr } => field(repr, seen),
                TypeKind::Class { fields } => fields.iter().any(|f| field(&f.ty, seen)),
                TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, t)| field(t, seen))),
                _ => false,
            };
            seen.pop();
            held
        }
        _ => false,
    }
}

/// Whether a value of `ty` holds a host authority whose operations act outside the program (a file, a request, a
/// process, a database, a message queued, the time): `launchParallel` work holding one stays on the scheduler's thread.
pub fn reaches_the_world(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    match ty {
        Type::Optional(inner) => reaches_the_world(prog, inner, seen),
        Type::Tuple(items) => items.iter().any(|t| reaches_the_world(prog, t, seen)),
        Type::Record(fields) => fields.iter().any(|(_, t)| reaches_the_world(prog, t, seen)),
        Type::Named(_) | Type::Refined { .. } => {
            let Some(name) = name_of(ty) else { return false };
            let args = args_of(ty);
            if args.iter().any(|t| reaches_the_world(prog, t, seen)) {
                return true;
            }
            // judged as `sendable` judges a name: the program's own types by their fields, the library's by their names,
            // or by their fields when the lowering makes them from their declarations (`library_data`)
            let library = prog.type_def(name).is_none_or(|d| !is_user_module(&d.module));
            if library && WORLD.contains(&name) {
                return true;
            }
            let declared = |d: &&TypeDef| if library { !crate::BUILTIN_TYPES.contains(&name) && library_data(prog, ty, d) } else { user_type(name, prog) || matches!(d.kind, TypeKind::Newtype { .. }) };
            let Some(def) = prog.type_def(name).filter(declared) else {
                return WORLD.contains(&name);
            };
            if seen.contains(&def.name) {
                return false;
            }
            seen.push(def.name.clone());
            let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
            let field = |t: &Type, seen: &mut Vec<String>| reaches_the_world(prog, &crate::subst_tparams(t, &subst), seen);
            let held = match &def.kind {
                TypeKind::Newtype { repr } => field(repr, seen),
                TypeKind::Class { fields } => fields.iter().any(|f| field(&f.ty, seen)),
                TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, t)| field(t, seen))),
                _ => false,
            };
            seen.pop();
            held
        }
        _ => false,
    }
}

/// Whether a value of `ty` lowers to a Rust type that is `Send + 'static` and holds nothing thread-bound, and holds no
/// `Shared`, `Weak` or `Mutex` handle.
pub fn plain(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    sendable(prog, ty, seen, false)
}

/// Whether a value of `ty` lowers to a Rust type that is `Send + 'static` and holds nothing thread-bound; `handles`:
/// a `Shared`, a `Weak` or a `Mutex` of such a value is (`Arc` natively; Appendix C.1, D-1809).
pub fn sendable(prog: &Program, ty: &Type, seen: &mut Vec<String>, handles: bool) -> bool {
    match ty {
        Type::Loan { .. } | Type::Fn { .. } | Type::Dynamic(_) | Type::TypeParam(_) | Type::Unknown(_) => false,
        Type::Optional(inner) => sendable(prog, inner, seen, handles),
        Type::Tuple(items) => items.iter().all(|t| sendable(prog, t, seen, handles)),
        Type::Record(fields) => fields.iter().all(|(_, t)| sendable(prog, t, seen, handles)),
        Type::Named(_) | Type::Refined { .. } => named(prog, ty, seen, handles),
    }
}

fn named(prog: &Program, ty: &Type, seen: &mut Vec<String>, handles: bool) -> bool {
    let Some(name) = name_of(ty) else { return false };
    let args = args_of(ty);
    let standard = match ty {
        Type::Named(n) => fortis_types::decls::is_standard(&n.package),
        Type::Refined { base, .. } => fortis_types::decls::is_standard(&base.package),
        _ => false,
    };
    if !standard {
        if let Some(def) = prog.type_def(name) {
            match &def.kind {
                // a generic newtype's representation, its type parameters given the arguments (deep review of 11
                // December, M4; D-3164)
                TypeKind::Newtype { repr } => {
                    let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
                    return sendable(prog, &crate::subst_tparams(repr, &subst), seen, handles);
                }
                TypeKind::Error { .. } => return true,
                _ => {}
            }
            if user_type(name, prog) {
                return user(prog, def, &args, seen, handles);
            }
        }
    }
    let all = |seen: &mut Vec<String>| args.iter().all(|t| sendable(prog, t, seen, handles));
    match name {
        "Int" | "Int64" | "Int32" | "Int16" | "Int8" | "UInt" | "UInt64" | "UInt32" | "UInt16" | "UInt8" | "Byte"
        | "Bool" | "Float" | "Float32" | "Decimal" | "Duration" | "Timestamp" | "String" | "StringView" | "Scalar"
        | "Bytes" | "BytesView" | "Void" | "Never" | "Failure" | "Report" | "AtomicInt" | "AtomicBool" | "Builder" => true,
        // a literal's or an interpolation's text is a `String` (types.rs)
        n if n.starts_with('$') && (n.contains("str") || n.contains("interp")) => true,
        // the capabilities and the kits' plain values (fortis-native host.rs, http.rs; data.rs's Database is an `Arc`)
        "Console" | "Clock" | "Network" | "Process" | "Environment" | "Supervisor" | "SecretAccess" | "RawSql"
        | "FileSystem" | "Path" | "File" | "Client" | "Response" | "Header" | "Session" | "CsrfToken" | "Database" | "Mailer" | "Outbox" => true,
        "List" | "ListView" | "Array" | "FixedList" | "Map" | "OrderedMap" | "FixedMap" | "Set" | "Outcome" | "Secret"
        | "VariantMap" => all(seen),
        // `Arc` natively, `Send` and `Sync` when what they hold is (Appendix C.1; D-1809)
        "Shared" | "Weak" | "Mutex" if handles => all(seen),
        // reference counted or thread-bound natively, or not data: `Shared`, `Weak`, `Mutex`, `MutexGuard`, `Random`
        // (its seed is a `Cell`), `Db`, `Tx`, the request's handles, futures, tasks and cursors
        // a class or enum of the standard library that the runtime does not represent (`BUILTIN_TYPES`) is lowered
        // from its declaration as the program's own are, so it is judged by its fields too: a `Message`, an `Address`,
        // a `Money` (deep review of 11 December, P1-6.1; D-3163)
        _ if !crate::BUILTIN_TYPES.contains(&name) => prog
            .type_def(name)
            .filter(|d| !is_user_module(&d.module) && library_data(prog, ty, d))
            .is_some_and(|def| user(prog, def, &args, seen, handles)),
        _ => false,
    }
}

/// Whether `def`, a standard library type, is data the lowering makes from its declaration, as it makes the
/// program's own: a class or enum whose Rust type is not one of the runtime's (`types::rust_ty`, never `rt::…`) and
/// which is no handle to the runtime's state (a `handle` field of a type other than `Void`, such as an OpenID provider's
/// or an issuer's, whose operations read the request their thread serves). Only such a type is judged by its fields (a
/// kit's private `handle: Void` holds nothing); every other library type by its name (deep review of 11 December,
/// P1-6.1; D-3163).
fn library_data(prog: &Program, ty: &Type, def: &TypeDef) -> bool {
    let handle = matches!(&def.kind, TypeKind::Class { fields } if fields.iter().any(|f| f.name == "handle" && name_of(&f.ty) != Some("Void")));
    matches!(def.kind, TypeKind::Class { .. } | TypeKind::Enum { .. }) && !handle && !crate::types::rust_ty(ty, prog).starts_with("rt::")
}

/// A class or enum the program declares: its fields hold plain data, it stores no loan, and it holds no callable.
fn user(prog: &Program, def: &TypeDef, args: &[Type], seen: &mut Vec<String>, handles: bool) -> bool {
    if !def.lifetimes.is_empty() || !callable_slots(def, prog).is_empty() || !args.iter().all(|t| sendable(prog, t, seen, handles)) {
        return false;
    }
    // a recursive type is judged by its other fields
    if seen.contains(&def.name) {
        return true;
    }
    seen.push(def.name.clone());
    let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
    let field = |t: &Type, seen: &mut Vec<String>| sendable(prog, &crate::subst_tparams(t, &subst), seen, handles);
    let ok = match &def.kind {
        TypeKind::Class { fields } => fields.iter().all(|f| field(&f.ty, seen)),
        TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, t)| field(t, seen))),
        _ => false,
    };
    seen.pop();
    ok
}

#[cfg(test)]
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::{named, named_args};

    /// The operand and result type of the program's one `launchBlocking`.
    fn launch(prog: &Program) -> (Expr, Type) {
        let mut found = None;
        for f in &prog.functions {
            if let Some(body) = &f.body {
                crate::visit_block(body, &mut |e| {
                    if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                        if n == "Scope.launchBlocking" {
                            let mut work = args[1].value.clone();
                            while let ExprKind::Temp { value, .. } = work.kind { work = *value; }
                            let Type::Fn { ret, .. } = fortis_types::types::strip(&args[1].value.ty).clone() else { unreachable!() };
                            found = Some((work, *ret));
                        }
                    }
                });
            }
        }
        found.expect("a launchBlocking")
    }

    const EARLY: Placement = Placement { at_turn: false, ahead: true };
    const TURN: Placement = Placement { at_turn: true, ahead: false };
    const HANDLE: &str = "holds a `Shared`, `Weak` or `Mutex` handle";

    fn judged(work: &str) -> Result<Placement, String> {
        let source = format!("import fortis.host {{ Console }}\nerror Bad {{\n  code: \"probe.bad\"\n}}\nclass Pair {{\n  label: String\n  count: Int\n}}\nclass Res {{\n  label: String\n  cleanup(editable self) {{ log.info(self.label) }}\n}}\nclass Holder {{\n  inner: Res\n}}\nasync func run(items: owned List[Int], text: String, pair: owned Pair, shared: owned Shared[AtomicInt], res: owned Res, holder: owned Holder) Int {{\n  scope tasks {{\n    let t = tasks.launchBlocking({work})\n    return await t\n  }}\n}}\nfunc main() {{}}\n");
        let prog = fixture::build(&source);
        let (operand, result) = launch(&prog);
        blocking(&prog, &operand, &result)
    }

    /// Work that returns an `Outcome[Int]`, after `before` (which may make a failure to capture).
    fn judged_failing(before: &str, work: &str) -> Result<Placement, String> {
        let source = format!("error Bad {{\n  code: \"probe.bad\"\n}}\ntry func failer() Int {{ fail Bad() }}\nasync func run() Outcome[Int] {{\n  {before}\n  scope tasks {{\n    let t = tasks.launchBlocking({work})\n    return await t\n  }}\n}}\nfunc main() {{}}\n");
        let prog = fixture::build(&source);
        let (operand, result) = launch(&prog);
        blocking(&prog, &operand, &result)
    }

    /// The reason `launchParallel` of the program's one parallel launch stays on the scheduler's thread.
    fn launched_parallel(source: &str) -> Result<Placement, String> {
        let prog = fixture::build(source);
        let mut found = None;
        for f in &prog.functions {
            if let Some(body) = &f.body {
                crate::visit_block(body, &mut |e| {
                    if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                        if n == "Scope.launchParallel" {
                            found = Some(parallel(&prog, &args[1].value));
                        }
                    }
                });
            }
        }
        found.expect("a launchParallel")
    }

    fn launching(helper: &str, call: &str) -> String {
        format!("import fortis.host {{ Clock }}\n{helper}\nasync func main(clock: Clock) {{\n  let counter = Shared.create(AtomicInt.create(0))\n  let lock = Shared.create(Mutex.create(0))\n  scope tasks {{\n    let t = tasks.launchParallel({call})\n    discard await t\n  }}\n}}\n")
    }

    #[test]
    fn parallel_work_that_suspends_only_at_checkpoints_runs_on_the_cpu_pool() {
        // D-1810: plain arguments and awaits of declared async functions
        assert_eq!(launched_parallel(&launching("async func step(n: Int) Int {\n  checkpoint()\n  return n\n}\nasync func work(n: Int, items: owned List[Int]) Int {\n  return await step(Int.wrappingAdd(n, items.count()))\n}", "work(1, List.of(2, 3))")), Ok(EARLY));
    }

    #[test]
    fn parallel_work_holding_a_shared_handle_stays_on_the_scheduler() {
        // review findings of 11 December (D-3048): pooled tasks running at once would change a shared value, or hold a
        // lock, out of the interpreter's order
        for (helper, call) in [
            ("async func work(counter: owned Shared[AtomicInt]) Int {\n  discard counter.fetchAdd(1)\n  return counter.load()\n}", "work(counter.retain())"),
            ("async func work(lock: owned Shared[Mutex[Int]]) Int {\n  discard lock\n  return 1\n}", "work(lock.retain())"),
        ] {
            let why = launched_parallel(&launching(helper, call)).unwrap_err();
            assert!(why.contains(HANDLE), "{why}");
        }
    }

    #[test]
    fn parallel_work_holding_a_host_authority_stays_on_the_scheduler() {
        // its effects outside the program are the interpreter's only in its order (review findings of 11 December;
        // D-3048)
        let source = "import fortis.host { FileSystem }\nasync func work(fs: owned FileSystem, n: Int) Int {\n  discard fs\n  return n\n}\nasync func main(fs: FileSystem) {\n  scope tasks {\n    let t = tasks.launchParallel(work(move fs, 1))\n    discard await t\n  }\n}\n";
        assert_eq!(launched_parallel(source), Err(format!("its argument `fs` {AUTHORITY}")));
        let clocked = launched_parallel(&launching("async func work(clock: owned Clock, n: Int) Int {\n  discard clock\n  return n\n}", "work(move clock, 1)")).unwrap_err();
        assert!(clocked.contains("host authority"), "{clocked}");
    }

    #[test]
    fn every_position_and_every_value_that_may_hold_a_cleanup_is_accounted_for() {
        // review findings of 11 December (agy, High; D-3096): a callee in a match guard or a range bound, a `dynamic`
        // local and a generic helper's value may each unwind with a record
        const HELD: Placement = Placement { at_turn: false, ahead: false };
        let tidy = "func tidy(n: Int) Bool {\n  defer {\n    log.info(\"left\")\n  }\n  checkpoint()\n  return n > 0\n}\n";
        let guarded = launched_parallel(&launching(&format!("{tidy}async func work(n: Int) Int {{\n  match n {{\n    x when tidy(x) => {{ return x }}\n    otherwise => {{ return 0 }}\n  }}\n}}"), "work(1)"));
        assert_eq!(guarded, Ok(HELD));
        let bound = "func upper(n: Int) Int {\n  defer {\n    log.info(\"left\")\n  }\n  checkpoint()\n  return n\n}\n";
        let ranged = launched_parallel(&launching(&format!("{bound}async func work(n: Int) Int {{\n  let mut t = 0\n  for i in 0..upper(n) {{\n    t = Int.wrappingAdd(t, i)\n  }}\n  return t\n}}"), "work(3)"));
        assert_eq!(ranged, Ok(HELD));
        let res = "interface Empty {}\nclass Res implements Empty {\n  n: Int\n  cleanup(editable self) {\n    log.info(\"gone\")\n  }\n}\n";
        let dynamic = launched_parallel(&launching(&format!("{res}async func work(n: Int) Int {{\n  let d: dynamic Empty = Res(n: n)\n  checkpoint()\n  discard d\n  return n\n}}"), "work(1)"));
        assert_eq!(dynamic, Ok(HELD));
        let generic = launched_parallel(&launching(&format!("{res}func hold[T](x: owned T, n: Int) Int {{\n  checkpoint()\n  discard x\n  return n\n}}\nasync func work(n: Int) Int => hold(Res(n: n), n)"), "work(1)"));
        assert_eq!(generic, Ok(HELD));
        // work that provably unwinds silently still goes ahead
        assert_eq!(launched_parallel(&launching("func step(n: Int) Int {\n  checkpoint()\n  return Int.wrappingAdd(n, 1)\n}\nasync func work(n: Int) Int {\n  match n {\n    x when step(x) > 0 => { return x }\n    otherwise => { return 0 }\n  }\n}", "work(1)")), Ok(EARLY));
    }

    #[test]
    fn a_type_parameter_anywhere_makes_the_work_generic() {
        // deep review of 11 December (P1-1; D-3162): `T?` named `T` in the made future's native code, which rustc refused
        let why = launched_parallel(&launching("async func genOpt[T](x: T?) Int {\n  checkpoint()\n  return if x != null { give 1 } else { give 0 }\n}", "genOpt(1)")).unwrap_err();
        assert!(why.contains("`genOpt` is generic"), "{why}");
    }

    #[test]
    fn a_codec_s_operand_and_an_observed_function_are_followed() {
        // deep review of 11 December (P0-4, P0-5; D-3160, D-3161)
        let scope = launched_parallel(&launching("async func one() Int {\n  checkpoint()\n  return 1\n}\nasync func opensScope() Int {\n  scope inner {\n    let t = inner.launch(one())\n    return await t\n  }\n}\nasync func work() String => (await opensScope()).toText()", "work()")).unwrap_err();
        assert!(scope.contains("`opensScope` opens a `scope`"), "{scope}");
        let codec = launched_parallel(&launching("func tidy(n: Int) Int {\n  defer {\n    log.info(\"left\")\n  }\n  checkpoint()\n  return n\n}\nasync func work(n: Int) String => tidy(n).toText()", "work(1)"));
        assert_eq!(codec, Ok(Placement { at_turn: false, ahead: false }));
        let observed = launched_parallel(&launching("observation Step {\n  step: Int                          required: all\n}\n@observe(Step)\nasync func work(n: Int) Int {\n  capture step = n\n  checkpoint()\n  return n\n}", "work(1)"));
        assert_eq!(observed, Ok(TURN));
    }

    #[test]
    fn work_that_does_not_unwind_silently_never_goes_ahead_of_its_turn() {
        // review findings of 11 December (D-3096): a cancellation at a checkpoint unwinds it there, as on the interpreter
        let deferring = launched_parallel(&launching("async func work(n: Int) Int {\n  defer {\n    log.info(\"left\")\n  }\n  checkpoint()\n  return n\n}", "work(1)"));
        assert_eq!(deferring, Ok(Placement { at_turn: false, ahead: false }));
        let calling = launched_parallel(&launching("func tidy(n: Int) Int {\n  defer {\n    log.info(\"left\")\n  }\n  checkpoint()\n  return n\n}\nasync func work(n: Int) Int => tidy(n)", "work(1)"));
        assert_eq!(calling, Ok(Placement { at_turn: false, ahead: false }));
    }

    #[test]
    fn parallel_work_that_suspends_on_the_scheduler_stays_there_with_its_reason() {
        let sleeping = launched_parallel(&launching("async func nap(clock: owned Clock) Int {\n  await clock.sleep(1ms)\n  return 1\n}\nasync func work(clock: owned Clock) Int => await nap(move clock)", "work(move clock)")).unwrap_err();
        // a sleep needs a `Clock`, a host authority, which keeps the work there first (D-3048)
        assert!(sleeping.contains("its argument `clock` holds a host authority"), "{sleeping}");
        let locking = launched_parallel(&launching("async func work(lock: owned Shared[Mutex[Int]]) Int {\n  let g = await lock.lock() catch e {\n    report e\n    return 0\n  }\n  return g.get()\n}", "work(lock.retain())")).unwrap_err();
        assert!(locking.contains(HANDLE), "{locking}");
        let scoped = launched_parallel(&launching("async func one() Int => 1\nasync func work() Int {\n  scope inner {\n    let t = inner.launch(one())\n    return await t\n  }\n}", "work()")).unwrap_err();
        assert!(scoped.contains("`work` opens a `scope`"), "{scoped}");
        let bound = launched_parallel(&launching("async func one() Int => 1\nasync func work() Int {\n  let f = one()\n  return await f\n}", "work()")).unwrap_err();
        assert!(bound.contains("does not follow"), "{bound}");
    }

    #[test]
    fn owned_plain_captures_and_results_run_on_the_pool() {
        assert_eq!(judged("fn once() Int => 3"), Ok(EARLY));
        assert_eq!(judged("fn once[move items]() Int => items.count()"), Ok(EARLY));
        assert_eq!(judged("fn once[copy text]() Int => text.scalarCount()"), Ok(EARLY));
        assert_eq!(judged("fn once[move pair]() Int => pair.count"), Ok(EARLY));
    }

    #[test]
    fn shared_captures_stay_on_the_scheduler() {
        // `Arc` natively (Appendix C.1; D-1809), but pooled work changing it would not meet the interpreter's order
        // (review findings of 11 December; D-3048)
        assert!(judged("fn once[move shared]() Int => shared.load()").unwrap_err().contains(HANDLE));
    }

    #[test]
    fn captures_consumed_observably_run_on_the_pool_from_their_turn() {
        // a task that never starts consumes them, reporting the failure or running the cleanup, which a speculative
        // start on the pool would take from it: they start at their turn, never earlier (X-1321; D-2094, D-1809)
        assert_eq!(judged_failing("let r = failer()", "fn once[move r]() Outcome[Int] => move r"), Ok(TURN));
        assert_eq!(judged("fn once[move res]() Int => res.label.scalarCount()"), Ok(TURN));
        assert_eq!(judged("fn once[move holder]() Int => holder.inner.label.scalarCount()"), Ok(TURN));
        // a failure the work makes is its result, which a dropped run drops: it may start early
        assert_eq!(judged_failing("", "fn once() Outcome[Int] => \"x\" as Int"), Ok(EARLY));
        let prog = Program::default();
        assert!(consumed_observably(&prog, &named_args("List", vec![named_args("Outcome", vec![named("Int")])]), &mut Vec::new()));
        assert!(consumed_observably(&prog, &Type::Tuple(vec![named("Int"), named("Failure")]), &mut Vec::new()));
        assert!(!consumed_observably(&prog, &named_args("List", vec![named("String")]), &mut Vec::new()));
        assert!(!consumed_observably(&prog, &Type::Optional(Box::new(named("Client"))), &mut Vec::new()));
    }

    #[test]
    fn the_rule_follows_types_through_their_parts() {
        let prog = Program::default();
        let mut seen = Vec::new();
        for plain_type in [named("Int"), named("String"), named_args("List", vec![named("String")]),
            named_args("Outcome", vec![named("Response")]), Type::Optional(Box::new(named("Client"))),
            Type::Tuple(vec![named("Int"), named("Database")])] {
            assert!(plain(&prog, &plain_type, &mut seen), "{plain_type:?}");
        }
        for held in [named_args("Shared", vec![named("Int")]), named_args("Mutex", vec![named("Int")]),
            named_args("List", vec![named_args("Weak", vec![named("Int")])])] {
            assert!(!plain(&prog, &held, &mut seen), "{held:?}");
            assert!(sendable(&prog, &held, &mut seen, true), "{held:?}");
        }
        for held in [named("Random"), Type::TypeParam("T".into()), Type::Optional(Box::new(named_args("Task", vec![named("Int")]))),
            named_args("Shared", vec![named("Random")])] {
            assert!(!sendable(&prog, &held, &mut seen, true), "{held:?}");
        }
    }
}
