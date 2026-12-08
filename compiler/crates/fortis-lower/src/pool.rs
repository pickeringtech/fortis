//! Which `launchBlocking` work runs on the blocking pool's threads natively (Language Reference 12.5, 12.7; D-1526;
//! X-1252, for review).
//!
//! The work's future is made and polled on one pool thread (`fortis-native` `pool.rs`), so only what crosses to that
//! thread must be `Send + 'static` in Rust: the captures the closure owns and its result. The work qualifies when it
//! is a lambda written at the launch whose captures are all owned (bare, `copy` or `move`; a loan is never
//! `'static`) and whose captures' and result's types lower to plain data. `Shared`, `Weak` and `Mutex` (reference
//! counted natively), a `dynamic` value, a function value, a future, a task, a type parameter and the HTTP kit's
//! per-request handles do not, so work holding one keeps running on the scheduler's thread. The decision errs that
//! way: `rustc`'s `Send` bound on `launch_blocking_pooled` would refuse a wrong choice loudly (`E-INT-002`).
//!
//! Pooled work may start, or go on past a checkpoint, before its task's turn; that run is speculative, and dropped when
//! the logical schedule cancels the task or never starts it (`fortis-native` `task.rs`; X-1321). Work whose captures
//! the program sees consumed when its task never starts (a failure, reported as abandoned; a value with a `cleanup`
//! or an `Abandonable` one, which runs; 12.3, D-1603) runs on the scheduler's thread instead, so its captures are
//! consumed as on the other backends and never by a speculative run (`consumed_observably`; X-1321, D-2094).

use fortis_mir::model::*;
use fortis_types::types::Type;

use crate::types::{args_of, callable_slots, name_of, user_type};

/// Whether `work`, the operand of `launchBlocking` (temporaries removed), runs on the pool; `result` is the result
/// type of its function type.
pub fn pooled(prog: &Program, work: &Expr, result: &Type) -> bool {
    let ExprKind::Closure { func, captures } = &work.kind else { return false };
    let Some(lambda) = prog.function(func) else { return false };
    let owned = lambda.closure.as_ref().map_or(true, |c| {
        c.captures.iter().all(|capture| matches!(capture.mode, CaptureMode::Value | CaptureMode::Copy | CaptureMode::Move))
    });
    let mut seen = Vec::new();
    owned
        && captures.iter().all(|c| plain(prog, &c.ty, &mut seen) && !consumed_observably(prog, &c.ty, &mut Vec::new()))
        && plain(prog, result, &mut seen)
}

/// Whether the program sees a value of `ty` consumed when the work that owns it never runs (12.3, 12.5; D-1603): it
/// holds a failure, which the scope reports as abandoned, or a value of a declared type with a `cleanup`, an
/// `Abandonable` one or an error, whose consumption runs or reports (the completed-value consumer, `gen.rs`
/// `completed_value_body`). A standard type is judged by its name and its type arguments.
pub fn consumed_observably(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    match ty {
        Type::Optional(inner) => consumed_observably(prog, inner, seen),
        Type::Tuple(items) => items.iter().any(|t| consumed_observably(prog, t, seen)),
        Type::Record(fields) => fields.iter().any(|(_, t)| consumed_observably(prog, t, seen)),
        Type::Named(_) | Type::Refined { .. } => {
            let Some(name) = name_of(ty) else { return false };
            if matches!(name, "Outcome" | "Failure") {
                return true;
            }
            let args = args_of(ty);
            if args.iter().any(|t| consumed_observably(prog, t, seen)) {
                return true;
            }
            let standard = match ty {
                Type::Named(n) => fortis_types::decls::is_standard(&n.package),
                Type::Refined { base, .. } => fortis_types::decls::is_standard(&base.package),
                _ => false,
            };
            let Some(def) = prog.type_def(name).filter(|_| !standard) else { return false };
            if def.cleanup.is_some() || def.implements.iter().any(|i| i == "Abandonable") || matches!(def.kind, TypeKind::Error { .. }) {
                return true;
            }
            if seen.contains(&def.name) {
                return false;
            }
            seen.push(def.name.clone());
            let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
            let field = |t: &Type, seen: &mut Vec<String>| consumed_observably(prog, &crate::subst_tparams(t, &subst), seen);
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

/// Whether a value of `ty` lowers to a Rust type that is `Send + 'static` and holds nothing thread-bound.
pub fn plain(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    match ty {
        Type::Loan { .. } | Type::Fn { .. } | Type::Dynamic(_) | Type::TypeParam(_) | Type::Unknown(_) => false,
        Type::Optional(inner) => plain(prog, inner, seen),
        Type::Tuple(items) => items.iter().all(|t| plain(prog, t, seen)),
        Type::Record(fields) => fields.iter().all(|(_, t)| plain(prog, t, seen)),
        Type::Named(_) | Type::Refined { .. } => named(prog, ty, seen),
    }
}

fn named(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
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
                TypeKind::Newtype { repr } => return plain(prog, repr, seen),
                TypeKind::Error { .. } => return true,
                _ => {}
            }
            if user_type(name, prog) {
                return user(prog, def, &args, seen);
            }
        }
    }
    let all = |seen: &mut Vec<String>| args.iter().all(|t| plain(prog, t, seen));
    match name {
        "Int" | "Int64" | "Int32" | "Int16" | "Int8" | "UInt" | "UInt64" | "UInt32" | "UInt16" | "UInt8" | "Byte"
        | "Bool" | "Float" | "Float32" | "Decimal" | "Duration" | "Timestamp" | "String" | "StringView" | "Scalar"
        | "Bytes" | "BytesView" | "Void" | "Never" | "Failure" | "Report" | "AtomicInt" | "AtomicBool" | "Builder" => true,
        // a literal's or an interpolation's text is a `String` (types.rs)
        n if n.starts_with('$') && (n.contains("str") || n.contains("interp")) => true,
        // the capabilities and the kits' plain values (fortis-native host.rs, http.rs; data.rs's Database is an `Arc`)
        "Console" | "Clock" | "Network" | "Process" | "Environment" | "Supervisor" | "SecretAccess" | "RawSql"
        | "FileSystem" | "Path" | "File" | "Client" | "Response" | "Header" | "Session" | "CsrfToken" | "Database" => true,
        "List" | "ListView" | "Array" | "FixedList" | "Map" | "OrderedMap" | "FixedMap" | "Set" | "Outcome" | "Secret"
        | "VariantMap" => all(seen),
        // reference counted or thread-bound natively, or not data: `Shared`, `Weak`, `Mutex`, `MutexGuard`, `Random`
        // (its seed is a `Cell`), `Db`, `Tx`, the request's handles, futures, tasks and cursors
        _ => false,
    }
}

/// A class or enum the program declares: its fields hold plain data, it stores no loan, and it holds no callable.
fn user(prog: &Program, def: &TypeDef, args: &[Type], seen: &mut Vec<String>) -> bool {
    if !def.lifetimes.is_empty() || !callable_slots(def, prog).is_empty() || !args.iter().all(|t| plain(prog, t, seen)) {
        return false;
    }
    // a recursive type is judged by its other fields
    if seen.contains(&def.name) {
        return true;
    }
    seen.push(def.name.clone());
    let subst = def.type_params.iter().cloned().zip(args.iter().cloned()).collect();
    let field = |t: &Type, seen: &mut Vec<String>| plain(prog, &crate::subst_tparams(t, &subst), seen);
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

    fn judged(work: &str) -> bool {
        let source = format!("import fortis.host {{ Console }}\nerror Bad {{\n  code: \"probe.bad\"\n}}\nclass Pair {{\n  label: String\n  count: Int\n}}\nclass Res {{\n  label: String\n  cleanup(editable self) {{ log.info(self.label) }}\n}}\nclass Holder {{\n  inner: Res\n}}\nasync func run(items: owned List[Int], text: String, pair: owned Pair, shared: owned Shared[AtomicInt], res: owned Res, holder: owned Holder) Int {{\n  scope tasks {{\n    let t = tasks.launchBlocking({work})\n    return await t\n  }}\n}}\nfunc main() {{}}\n");
        let prog = fixture::build(&source);
        let (operand, result) = launch(&prog);
        pooled(&prog, &operand, &result)
    }

    /// Work that returns an `Outcome[Int]`, after `before` (which may make a failure to capture).
    fn judged_failing(before: &str, work: &str) -> bool {
        let source = format!("error Bad {{\n  code: \"probe.bad\"\n}}\ntry func failer() Int {{ fail Bad() }}\nasync func run() Outcome[Int] {{\n  {before}\n  scope tasks {{\n    let t = tasks.launchBlocking({work})\n    return await t\n  }}\n}}\nfunc main() {{}}\n");
        let prog = fixture::build(&source);
        let (operand, result) = launch(&prog);
        pooled(&prog, &operand, &result)
    }

    #[test]
    fn owned_plain_captures_and_results_run_on_the_pool() {
        assert!(judged("fn once() Int => 3"));
        assert!(judged("fn once[move items]() Int => items.count()"));
        assert!(judged("fn once[copy text]() Int => text.scalarCount()"));
        assert!(judged("fn once[move pair]() Int => pair.count"));
    }

    #[test]
    fn reference_counted_captures_stay_on_the_scheduler() {
        assert!(!judged("fn once[move shared]() Int => shared.load()"));
    }

    #[test]
    fn captures_consumed_observably_stay_on_the_scheduler() {
        // a task that never starts consumes them, reporting the failure or running the cleanup, which a speculative
        // start on the pool would take from it (X-1321; D-2094)
        assert!(!judged_failing("let r = failer()", "fn once[move r]() Outcome[Int] => move r"));
        assert!(!judged("fn once[move res]() Int => res.label.scalarCount()"));
        assert!(!judged("fn once[move holder]() Int => holder.inner.label.scalarCount()"));
        // a failure the work makes is its result, which a dropped run drops: it stays pooled
        assert!(judged_failing("", "fn once() Outcome[Int] => \"x\" as Int"));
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
            named_args("List", vec![named_args("Weak", vec![named("Int")])]), named("Random"),
            Type::TypeParam("T".into()), Type::Optional(Box::new(named_args("Task", vec![named("Int")])))] {
            assert!(!plain(&prog, &held, &mut seen), "{held:?}");
        }
    }
}
