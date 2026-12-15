//! The intrinsics of the core library as Rust: each trusted member maps to a Rust expression over its arguments,
//! already converted to their parameter modes. The runtime (fortis-native) implements the ones Rust lacks.

use fortis_mir::model::*;
use fortis_types::types::Type;

use crate::gen::{FnGen, Want};
use crate::types::{ident, trivial, rust_ty};

/// A temporary argument: a value, not a place, or a `copy` of one (X-251); a present injection is its payload's.
fn temporary(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Present(x) => temporary(x),
        ExprKind::Place(_, u) => *u == Use::Copy,
        _ => true,
    }
}

/// The future of a launched call bound inside an owning `async move` block, or None when the launch needs none (a
/// cooperative launch whose call lends no temporary). The arguments are evaluated in source order, then the omitted
/// parameters' defaults, each into its own slot, and passed in parameter order. A slot the future owns holds the value
/// (lent to the call in the parameter's form: `&v`, or `Option<&T>` for an optional read parameter, D-2); with
/// `own_all` (a pool launch, a detached task) every argument is owned, otherwise only the temporaries (X-251), and
/// the rest are bound in their ordinary argument form. A closure callee is lent, or moved for `move f(…)`. The values
/// the future lends from its own slots are held in one tuple, newest first, which the task drops when its body has
/// run, or with the future when it never runs: a task's temporaries go in reverse creation order, as a statement's do
/// (7.9, 12.3; D-150.3).
pub(crate) fn owning_launch(g: &mut FnGen, callee: &Callee, fargs: &[Arg], own_all: bool, line: u32) -> Option<String> {
    owning_launch_as(g, callee, fargs, own_all, line, false)
}

/// `owning_launch`, as a `move ||` closure that makes the future (`make`) where it runs: a pool's worker thread, to
/// which only the arguments it owns cross (12.5; D-1810).
pub(crate) fn owning_launch_as(g: &mut FnGen, callee: &Callee, fargs: &[Arg], own_all: bool, line: u32, make: bool) -> Option<String> {
    let lends_temp = fargs.iter().any(|a| a.mode == Mode::Read && !trivial(&a.value.ty, g.prog) && temporary(&a.value));
    let owns_argument = fargs.iter().any(|a| a.mode == Mode::Owned);
    let owns_closure = matches!(callee, Callee::Value(f) if matches!(f.kind, ExprKind::Place(_, Use::Move)));
    if !own_all && !lends_temp && !owns_argument && !owns_closure {
        return None;
    }
    // the callee: its parameters (name, mode, type, default) and the code that calls it
    let (params, head, call): (Vec<(String, Mode, Type, Option<Expr>)>, String, String) = match callee {
        Callee::Func(f) => {
            let fd = g.prog.function(f)?.clone();
            // A synchronous factory already returns a future value, with its own environment and
            // function identity. It runs now; moving its call into this async block would defer it.
            if !fd.has("async") { return None; }
            let rust = g.fn_names.get(f).cloned().unwrap_or_else(|| ident(f));
            let ps = fd.params.iter().map(|p| (p.name.clone(), p.mode, fd.locals[p.local as usize].ty.clone(), p.default.clone())).collect();
            (ps, String::new(), rust)
        }
        Callee::Value(fv) => {
            let tys = match fortis_types::types::strip(&fv.ty) {
                Type::Fn { params, modifiers, .. } if params.len() == fargs.len() && modifiers.iter().any(|m| m == "async") => params.clone(),
                _ => return None,
            };
            let ps = fargs.iter().zip(tys).map(|(a, t)| (a.param.clone(), a.mode, t, None)).collect();
            let fc = g.expr(fv, Want::Any);
            let head = match fv.kind {
                ExprKind::Place(_, Use::Move) => format!("#[allow(unused_mut)] let mut __f = {fc};"),
                ExprKind::Place(_, Use::Editable) => format!("let __f = &mut {fc};"),
                _ => format!("let __f = &{fc};"),
            };
            (ps, head, "__f".to_string())
        }
        _ => return None,
    };
    let mut binds = vec![head];
    let mut slots: Vec<(String, String)> = Vec::new();
    let mut held: Vec<(usize, String, Type)> = Vec::new();
    let bind = |g: &mut FnGen, k: usize, a: &Arg, mode: Mode, pty: &Type, binds: &mut Vec<String>, held: &mut Vec<(usize, String, Type)>| -> String {
        let owned_here = own_all || (mode == Mode::Read && !trivial(&a.value.ty, g.prog) && temporary(&a.value));
        if mode == Mode::Editable && !matches!(a.value.kind, ExprKind::Place(..)) {
            // an exclusive loan a call returns: its result is the loan, kept in the slot as it is
            let v = g.expr(&a.value, Want::Value);
            binds.push(format!("let __p{k} = {v};"));
            return format!("__p{k}");
        }
        if !owned_here {
            let a2 = Arg { param: a.param.clone(), mode, value: a.value.clone() };
            let v = g.arg(&a2, Some(pty));
            binds.push(format!("let __p{k} = {v};"));
            return format!("__p{k}");
        }
        let v = g.expr(&a.value, Want::Value);
        let opt = if mode == Mode::Read { crate::types::opt_read_inner(pty, g.prog) } else { None };
        // a closure call's arguments are not coerced: a present value for an optional parameter is wrapped here
        let uncoerced = !matches!(fortis_types::types::strip(&a.value.ty), Type::Optional(_)) && !matches!(a.value.kind, ExprKind::Const(Const::Null)) && fortis_types::types::known(&a.value.ty);
        let v = if opt.is_some() && uncoerced { format!("Some({v})") } else { v };
        if mode == Mode::Read && !trivial(&a.value.ty, g.prog) {
            let ty = if opt.is_some() { pty.clone() } else { a.value.ty.clone() };
            held.push((k, a.param.clone(), ty));
        }
        match opt {
            Some(inner) => {
                // the owned optional the future holds, typed (a `null` argument names no type)
                binds.push(format!("let __p{k}: Option<{}> = {v};", crate::types::rust_ty(&inner, g.prog)));
                if crate::types::is_string(&inner, g.prog) { format!("__p{k}.as_deref()") } else { format!("__p{k}.as_ref()") }
            }
            None => {
                binds.push(format!("let __p{k} = {v};"));
                // a `Shared` handle passed as a receiver its method reads through (`w.retain().run()`): the method takes
                // the value the handle shares (7.8; re-check of 11 December; D-3168)
                let shared = |t: &Type| crate::types::name_of(t) == Some("Shared");
                if mode == Mode::Read && shared(&a.value.ty) && !shared(pty) {
                    format!("__p{k}.read()")
                } else if mode == Mode::Read && !trivial(&a.value.ty, g.prog) { format!("&__p{k}") } else { format!("__p{k}") }
            }
        }
    };
    // source order, except that exclusive loans are taken last: taking one has no effect, and a later argument may
    // still read the place it lends (5.7's reservations)
    let delayed = |a: &Arg| a.mode == Mode::Editable && matches!(a.value.kind, ExprKind::Place(..));
    let order: Vec<usize> = (0..fargs.len()).filter(|k| !delayed(&fargs[*k])).chain((0..fargs.len()).filter(|k| delayed(&fargs[*k]))).collect();
    for k in order {
        let a = &fargs[k];
        let (mode, pty) = params.iter().find(|p| p.0 == a.param).map(|p| (p.1, p.2.clone())).unwrap_or((a.mode, a.value.ty.clone()));
        let passed = bind(g, k, a, mode, &pty, &mut binds, &mut held);
        slots.push((a.param.clone(), passed));
    }
    let mut k = fargs.len();
    for (pname, mode, pty, default) in &params {
        if slots.iter().any(|(n, _)| n == pname) {
            continue;
        }
        let Some(d) = default else {
            g.err_pub(line, format!("missing argument `{pname}`"));
            return None;
        };
        let a = Arg { param: pname.clone(), mode: *mode, value: d.clone() };
        let passed = bind(g, k, &a, *mode, pty, &mut binds, &mut held);
        slots.push((pname.clone(), passed));
        k += 1;
    }
    // two or more lent slots: one tuple, newest first, moved into the body and lent from there (D-150.3)
    let mut prelude = String::new();
    let owned: Vec<_> = params.iter().filter(|p| p.1 == Mode::Owned).filter_map(|p| {
        let slot = slots.iter().find(|(name, _)| *name == p.0)?.1.clone();
        let ty = fargs.iter().find(|a| a.param == p.0).map(|a| a.value.ty.clone()).unwrap_or_else(|| p.2.clone());
        Some((slot, ty))
    }).collect();
    if !owned.is_empty() && !held.is_empty() {
        // owned arguments and lent temporaries both: everything the task took or made is one environment, newest
        // first (reverse parameter order, the receiver last), which a task cancelled before it starts consumes in
        // that order; the lent temporaries left in it go newest first once the body has run (7.9, 12.3; X-1152,
        // D-1605)
        let mut items: Vec<(String, Type, bool)> = Vec::new();
        for p in params.iter().rev() {
            if p.1 == Mode::Owned {
                if let Some(slot) = slots.iter().find(|(name, _)| *name == p.0) {
                    let ty = fargs.iter().find(|a| a.param == p.0).map(|a| a.value.ty.clone()).unwrap_or_else(|| p.2.clone());
                    items.push((slot.1.clone(), ty, false));
                }
            } else if let Some((k, _, ty)) = held.iter().find(|(_, name, _)| *name == p.0) {
                items.push((format!("__p{k}"), ty.clone(), true));
            }
        }
        let names = items.iter().map(|(name, _, _)| name.clone()).collect::<Vec<_>>().join(", ");
        let consume: String = items.iter().map(|(name, ty, _)| g.completed_value(ty, name, "__reported_by")).collect();
        binds.push(format!("let __cold = rt::task::OwnedEnvironment::new(({names},), move |__values, __reported_by| {{ let ({names},) = __values; {consume} }});"));
        prelude.push_str("let __all = __cold.take(); ");
        for (i, (name, _, lent)) in items.iter().enumerate() {
            prelude.push_str(&if *lent { format!("let {name} = &__all.{i}; ") } else { format!("let {name} = __all.{i}; ") });
        }
        for (_, passed) in slots.iter_mut() {
            if let Some(rest) = passed.strip_prefix('&') {
                if held.iter().any(|(k, _, _)| rest == format!("__p{k}")) {
                    *passed = rest.to_string();
                }
            }
        }
    } else {
        if !owned.is_empty() {
            let names = owned.iter().rev().map(|(name, _)| name.clone()).collect::<Vec<_>>().join(", ");
            let consume: String = owned.iter().rev().map(|(name, ty)| g.completed_value(ty, name, "__reported_by")).collect();
            binds.push(format!("let __cold = rt::task::OwnedEnvironment::new(({names},), move |__values, __reported_by| {{ let ({names},) = __values; {consume} }});"));
            prelude.push_str(&format!("let ({names},) = __cold.take(); "));
        }
        if held.len() > 1 {
            let names: Vec<String> = held.iter().rev().map(|(k, _, _)| format!("__p{k}")).collect();
            binds.push(format!("let __held = ({},);", names.join(", ")));
            prelude.push_str("let __held = __held; ");
            for (i, (k, _, _)) in held.iter().rev().enumerate() {
                prelude.push_str(&format!("let __p{k} = &__held.{i}; "));
            }
            for (_, passed) in slots.iter_mut() {
                if let Some(rest) = passed.strip_prefix('&') {
                    if held.iter().any(|(k, _, _)| rest == format!("__p{k}")) {
                        *passed = rest.to_string();
                    }
                }
            }
        }
    }
    let mut pass: Vec<String> = params.iter().filter_map(|p| slots.iter().find(|(n, _)| *n == p.0).map(|(_, v)| v.clone())).collect();
    if let Callee::Func(name) = callee { if let Some(f) = g.prog.function(name) { pass.extend(g.completed_arguments(f, fargs, None)); } }
    let maker = if make { "move || " } else { "" };
    Some(format!("{{ {} {maker}async move {{ {prelude}{call}({}).await }} }}", binds.join(" "), pass.join(", ")))
}

/// The module of fortis-native's `numeric` and its function that compute a sized integer type's family operation
/// (6.4; X-1377): `Int32.add` is `rt::numeric::int32::add`, `UInt8.shiftLeft` `rt::numeric::uint8::shift_left`.
/// `Int`'s own families are lowered inline above; its integer functions (X-1378) are `rt::numeric::int`'s.
fn integer_family(name: &str) -> Option<(&'static str, &'static str)> {
    let (ty, op) = name.split_once('.')?;
    let module = match ty {
        "Int" if matches!(op, "abs" | "min" | "max" | "clamp" | "pow") => "int",
        "Int8" => "int8",
        "Int16" => "int16",
        "Int32" => "int32",
        "Int64" => "int64",
        "UInt8" => "uint8",
        "UInt16" => "uint16",
        "UInt32" => "uint32",
        "UInt64" => "uint64",
        "UInt" => "uint",
        _ => return None,
    };
    let function = match op {
        "add" => "add",
        "sub" => "sub",
        "mul" => "mul",
        "div" => "div",
        "rem" => "rem",
        "shiftLeft" => "shift_left",
        "shiftRight" => "shift_right",
        "wrappingAdd" => "wrapping_add",
        "wrappingSub" => "wrapping_sub",
        "wrappingMul" => "wrapping_mul",
        "saturatingAdd" => "saturating_add",
        "saturatingSub" => "saturating_sub",
        "saturatingMul" => "saturating_mul",
        "abs" => "abs",
        "min" => "min",
        "max" => "max",
        "clamp" => "clamp",
        "pow" => "pow",
        _ => return None,
    };
    Some((module, function))
}

/// The Rust integer type of a built-in integer type name (6.2).
fn rust_int(name: &str) -> &'static str {
    match name {
        "Int32" => "i32",
        "Int16" => "i16",
        "Int8" => "i8",
        "UInt" | "UInt64" => "u64",
        "UInt32" => "u32",
        "UInt16" => "u16",
        "UInt8" | "Byte" => "u8",
        _ => "i64",
    }
}

/// `x as T` (6.13, X-475): a row of the built-in conversion table, named `as:<kind>:<source>:<target>`, over one
/// read argument. A widening, a canonical text and a `Bytes` are plain Rust; the rows that can fail call the
/// runtime (fortis-native `convert`) and give an `Outcome`.
fn conversion(g: &mut FnGen, row: &str, args: &[Arg]) -> String {
    let mut parts = row.splitn(3, ':');
    let (kind, source, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let origin = format!("{:?}", crate::gen::source_name(g.f));
    let bounds = |name: &str| fortis_types::types::int_types(name).map(|(lo, hi)| format!("{lo}, {hi}")).unwrap_or_else(|| "0, 0".into());
    let Some(a) = args.first() else { return "()".into() };
    let value = |g: &mut FnGen| g.expr(&a.value, Want::Value);
    let any = |g: &mut FnGen| g.expr(&a.value, Want::Any);
    match kind {
        "newtype_unwrap" => value(g),
        "newtype_copy" => {
            g.audit.clone_at(&g.f.name, a.value.line, "copy");
            let value = g.expr(&a.value, Want::Ref);
            if crate::types::is_string(&a.value.ty, g.prog) {
                format!("({value}).to_string() /* legacy validate copy */")
            } else {
                format!("({value}).clone() /* legacy validate copy */")
            }
        },
        "int_widen" => format!("({} as {})", value(g), rust_int(target)),
        "int_narrow" => format!("rt::convert::narrow::<{}>({} as i128, {}, {origin})", rust_int(target), value(g), bounds(target)),
        "int_to_decimal" => format!("rt::convert::int_to_decimal({} as i128)", value(g)),
        "decimal_to_int" => format!("rt::convert::decimal_to_int::<{}>(&{}, {}, {origin})", rust_int(target), any(g), bounds(target)),
        "int_to_float" if matches!(source, "Int" | "Int64" | "UInt" | "UInt64") => format!("rt::convert::int_to_float({} as i128, {origin})", value(g)),
        "int_to_float" => format!("({} as f64)", value(g)),
        // a sized integer shows as its 64-bit kin; every other source has its own `Show`
        "to_string" if fortis_types::types::is_int_type(source) && source.starts_with('U') => format!("rt::Show::show(&({} as u64))", value(g)),
        "to_string" if fortis_types::types::is_int_type(source) => format!("rt::Show::show(&({} as i64))", value(g)),
        "to_string" | "view_to_string" => format!("rt::Show::show(&{})", any(g)),
        "parse_refined" => {
            let mut parts = target.split(':');
            let base = parts.next().unwrap_or("");
            let bound = |s: Option<&str>| s.and_then(|s| s.parse::<i128>().ok()).map(|n| format!("Some({n})")).unwrap_or_else(|| "None".into());
            let lo = bound(parts.next());
            let hi = bound(parts.next());
            format!("rt::convert::parse_refined::<{}>(rt::show::s(&{}), {}, {lo}, {hi}, {origin})", rust_int(base), any(g), bounds(base))
        },
        "parse_int" => format!("rt::convert::parse_int::<{}>(rt::show::s(&{}), {}, {origin})", rust_int(target), any(g), bounds(target)),
        "parse_decimal" => format!("rt::convert::parse_decimal(rt::show::s(&{}), {origin})", any(g)),
        "parse_bool" => format!("rt::convert::parse_bool(rt::show::s(&{}), {origin})", any(g)),
        "bytes_to_string" => format!("rt::convert::bytes_to_string(&{}, {origin})", any(g)),
        "string_to_bytes" => format!("rt::show::s(&{}).as_bytes().to_vec()", any(g)),
        "scalar_to_int" => format!("({} as i64)", value(g)),
        "int_to_scalar" => format!("rt::convert::int_to_scalar({} as i128, {origin})", value(g)),
        _ => {
            g.err_pub(0, format!("unknown conversion `{row}`"));
            "()".into()
        }
    }
}

fn atomic_order(g: &mut FnGen, args: &[Arg], index: usize, variants: &[&str]) -> String {
    let Some(arg) = args.get(index) else { return "std::sync::atomic::Ordering::SeqCst".into() };
    let owner = crate::types::rust_ty(&arg.value.ty, g.prog);
    let value = g.expr(&arg.value, Want::Value);
    let arms = variants.iter().map(|v| format!("{owner}::{} => std::sync::atomic::Ordering::{v}", ident(v))).collect::<Vec<_>>().join(", ");
    format!("match {value} {{ {arms} }}")
}

/// What a test's `runJobs()` or `advance(by:)` ran, from the runtime's reports to the kit's `JobRun` values (X-1410).
fn job_runs(g: &FnGen, call: &str) -> String {
    let named = |n: &str| g.prog.types.iter().find(|t| t.name == n).map_or(ident(n), |t| ident(&t.name));
    let (run, outcome) = (named("JobRun"), named("JobOutcome"));
    let v = |n: &str| format!("{outcome}::{}", ident(n));
    let (succeeded, retrying, failed, skipped) = (v("Succeeded"), v("Retrying"), v("Failed"), v("Skipped"));
    format!(
        "{call}.map(|__rs| __rs.into_iter().map(|__r| {run} {{ job: __r.name, attempt: __r.attempt as i64, outcome: match __r.outcome {{ \"succeeded\" => {succeeded}, \"retrying\" => {retrying}, \"failed\" => {failed}, _ => {skipped} }}, code: __r.code }}).collect::<Vec<_>>())"
    )
}

pub fn call(g: &mut FnGen, name: &str, args: &[Arg], ty: &Type, line: u32) -> String {
    if let Some(target) = name.strip_prefix("enum_parse:") {
        let names: Vec<String> = match g.prog.type_def(target).map(|d| &d.kind) {
            Some(TypeKind::Enum { variants }) => variants.iter().map(|v| v.name.clone()).collect(),
            _ => { g.err_pub(line, "enum parse target missing"); return "()".into(); }
        };
        let value = g.expr(&args[0].value, Want::Str);
        let origin = format!("{:?}", crate::gen::source_name(g.f));
        let mut code = format!("Err(rt::Failure::new(\"conversion.parse\", {origin}).with(\"text\", rt::Dyn::Str(__text.to_string())).with(\"variants\", rt::Dyn::Str({:?}.to_string())))", names.join(", "));
        for variant in names.iter().rev() {
            code = format!("if __text.eq_ignore_ascii_case({variant:?}) {{ Ok({}::{}) }} else {{ {code} }}", ident(target), ident(variant));
        }
        return format!("{{ let __text: &str = {value}; {code} }}");
    }
    // `x as T` (6.13, X-475): a row of the built-in conversion table
    if let Some(row) = name.strip_prefix("as:") {
        return conversion(g, row, args);
    }
    if matches!(name, "LocalPath.parse" | "SafeUrl.parse" | "Page.html" | "Page.redirect" | "Shown.blank" | "Shown.text" | "Shown.error" | "Shown.input" | "Upload.size" | "Upload.detectedType" | "FormPart.text" | "FormPart.file" | "Download.of") { return crate::web::intrinsic(g, name, args, ty, line); }
    // the mail kit (Platform 4.7; X-1419)
    if crate::mail::handles(name) { return crate::mail::intrinsic(g, name, args, ty, line); }
    // `fortis.security.issuers` and `fortis.security.testing` (X-1417)
    if crate::security::is_security(name) { return crate::security::intrinsic(g, name, args, ty, line); }
    // the configuration class, loaded from its layers (Platform 10.1, X-905)
    if name == "Config.load" {
        return crate::config::lower(g, args, ty, line);
    }
    // variadic `List.of(items...)`
    if name == "List.of" {
        let items: Vec<String> = args.iter().map(|a| g.expr(&a.value, Want::Value)).collect();
        return format!("vec![{}]", items.join(", "));
    }
    // variadic `Map.of(entries...)` and `OrderedMap.of(entries...)`: each entry a `(key, value)` tuple (6.7; X-1160)
    if name == "Map.of" || name == "OrderedMap.of" || name == "Set.of" {
        let items: Vec<String> = args.iter().map(|a| g.expr(&a.value, Want::Value)).collect();
        let map = match name { "Map.of" => "rt::OrderedMap", "Set.of" => "rt::OrderedSet", _ => "rt::SortedMap" };
        return format!("{map}::of(vec![{}])", items.join(", "));
    }
    // a `Header` built by its fields (D-2376): its owned `String`s move into the runtime's value, which then allocates
    // nothing, as the checkers judge a class built from moved values and a `noalloc` caller requires (D-3088)
    if name == "kit:fortis.http.client:Header" && args.len() == 2 && args.iter().all(|x| x.mode == Mode::Owned) {
        let (n, v) = (g.expr(&args[0].value, Want::Value), g.expr(&args[1].value, Want::Value));
        return format!("rt::http::Header {{ name: {n}, value: {v} }}");
    }
    // a member of `T` called on a `Shared[T]` receiver reads through the handle (7.8): `console.print(…)` where
    // `console: Shared[Console]` (X-137)
    let through_shared = !name.starts_with("Shared.") && !name.starts_with("Weak.") && args.first().map_or(false, |x| fortis_types::types::strip(&x.value.ty).show().starts_with("Shared["));
    let mut a: Vec<String> = args.iter().map(|x| g.arg(x, None)).collect();
    if through_shared {
        a[0] = format!("&*{}.read()", g.expr(&args[0].value, Want::Any));
    }
    let arg = |i: usize| a.get(i).cloned().unwrap_or_else(|| "()".into());
    let value = |g: &mut FnGen, i: usize| match args.get(i) {
        Some(x) if i == 0 && through_shared => format!("(*{}.read())", g.expr(&x.value, Want::Any)),
        Some(x) => g.expr(&x.value, Want::Value),
        None => "()".into(),
    };
    let any = |g: &mut FnGen, i: usize| match args.get(i) {
        Some(x) if i == 0 && through_shared => format!("(*{}.read())", g.expr(&x.value, Want::Any)),
        Some(x) => g.expr(&x.value, Want::Any),
        None => "()".into(),
    };
    let ns = |unit: &str| -> &'static str {
        match unit {
            "days" => "86_400_000_000_000",
            "hours" => "3_600_000_000_000",
            "minutes" => "60_000_000_000",
            "seconds" => "1_000_000_000",
            _ => "1_000_000",
        }
    };
    let s = match name {
        // ---- host
        "Host.capabilities" => "rt::host::capabilities()".to_string(),
        "Console.print" => format!("{}.print(&{})", any(g, 0), any(g, 1)),
        "Console.printed" => format!("{}.printed()", any(g, 0)),
        // a log statement (13, LANG-13-04): the diagnostic plane, named by the function that wrote it; its named
        // fields (Q8, X-889), in source order, each as its canonical text (6.10), a string as its own text
        "log.info" | "log.warn" | "log.error" if args.len() > 1 => {
            let message = any(g, 0);
            let fields = log_fields(g, &args[1..]);
            format!("rt::records::log_fields({:?}, &{message}, {:?}, vec![{}])", &name[4..], crate::gen::source_name(g.f), fields.join(", "))
        }
        // a request's logger (R11, MM-RID; X-923): the same record, carrying the request's ID and route
        "Logger.info" | "Logger.warn" | "Logger.error" => {
            let logger = any(g, 0);
            let message = any(g, 1);
            let fields = log_fields(g, args.get(2..).unwrap_or(&[]));
            format!("rt::http::log(&{logger}, {:?}, &{message}, {:?}, vec![{}])", &name[7..], crate::gen::source_name(g.f), fields.join(", "))
        }
        // `fortis.runtime`'s host (Platform 2.3): (network, clock, port, tls, authenticate, state, shutdownDeadline,
        // address); where it listens is the network's and the address's (X-950)
        "serve" => {
            let origin = format!("{:?}", crate::gen::source_name(g.f));
            let at = format!("rt::http::bind_address(&{}, &{})", any(g, 0), any(g, 9));
            // the items of the application whose `run` or `start` makes the call (D-2401)
            let sfx = crate::http::suffix(crate::http::served_by(g.prog, &g.f.name, args));
            let limits = format!("match &{} {{ Some(l) => rt::http::Limits {{ body_bytes: Some(l.bodyBytes as usize), timeout_ns: l.timeout.map(|d| d.0.max(0) as u64), rate: l.rate.as_ref().map(|r| rt::http::Rate {{ requests: r.requests as u32, per_ns: r.per.0.max(0) as u64 }}), file_bytes: l.fileBytes.map(|n| n as usize) }}, None => rt::http::Limits::default() }}", any(g,7));
            format!("__http_serve{sfx}({at}, {}, {}, {}, {}, {}, {}, {limits}, &{}, {origin})", value(g, 2), value(g, 3), value(g, 4), value(g, 1), value(g, 5), value(g, 6), any(g,8))
        }
        // a test's server (R13; X-941): it serves on loopback while the program's thread goes on, answering its
        // handlers whenever it waits on a server
        "start" => {
            let origin = format!("{:?}", crate::gen::source_name(g.f));
            let at = format!("rt::http::bind_address(&{}, &{})", any(g, 0), any(g, 9));
            // the items of the application whose `run` or `start` makes the call (D-2401)
            let sfx = crate::http::suffix(crate::http::served_by(g.prog, &g.f.name, args));
            let limits = format!("match &{} {{ Some(l) => rt::http::Limits {{ body_bytes: Some(l.bodyBytes as usize), timeout_ns: l.timeout.map(|d| d.0.max(0) as u64), rate: l.rate.as_ref().map(|r| rt::http::Rate {{ requests: r.requests as u32, per_ns: r.per.0.max(0) as u64 }}), file_bytes: l.fileBytes.map(|n| n as usize) }}, None => rt::http::Limits::default() }}", any(g,7));
            format!("__http_start{sfx}({at}, {}, {}, {}, {}, {}, {}, {limits}, &{}, {origin})", value(g, 2), value(g, 3), value(g, 4), value(g, 1), value(g, 5), value(g, 6), any(g,8))
        }
        // what an HTTPS listener presents (X-942), the kit class's one associated function, named by its class
        "kit:fortis.runtime:Tls" | "Tls.load" => format!("rt::http::Tls::load(&{}, &{}, &{})", any(g, 0), any(g, 1), any(g, 2)),
        "RunningServer.port" => format!("{}.port()", any(g, 0)),
        // jobs and schedules (`fortis.jobs`; Platform 5.5, X-1410): a queue writes its payload's wire text into its
        // job's queue; a test's server runs what is due, each step as the kit's `JobRun`
        "Queue.enqueue" => format!("{}.enqueue({}, {:?})", any(g, 0), value(g, 1), crate::gen::source_name(g.f)),
        "RunningServer.runJobs" => {
            let call = format!("{}.run_jobs({:?})", any(g, 0), crate::gen::source_name(g.f));
            job_runs(g, &call)
        }
        "RunningServer.advance" => {
            let call = format!("{}.advance({}, {:?})", any(g, 0), value(g, 1), crate::gen::source_name(g.f));
            job_runs(g, &call)
        }
        // `fortis.http.client` (Platform 4.6; v0.3 R6, R13; X-932, X-940): fortis-runtime's client through
        // rt::http, which only the HTTP runtime has; the kit's one associated function of a class is named by it
        "RunningServer.client" => format!("{}.client()", any(g, 0)),
        "kit:fortis.http.client:Client" | "Client.create" => format!("rt::http::Client::create(&{})", any(g, 0)),
        "Client.withTimeout" => format!("{}.with_timeout({})", any(g, 0), value(g, 1)),
        "Client.withMaxBody" => format!("{}.with_max_body({})", any(g, 0), value(g, 1)),
        "Client.withMaxRedirects" => format!("{}.with_max_redirects({})", any(g, 0), value(g, 1)),
        // the connections a client keeps (Platform 4.6.1; X-1420)
        "Client.withIdleTimeout" => format!("{}.with_idle_timeout({})", any(g, 0), value(g, 1)),
        "Client.withMaxConnections" => format!("{}.with_max_connections({})", any(g, 0), value(g, 1)),
        "Client.trusting" => format!("{}.trusting(rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Client.send" => format!("{}.send(rt::show::s(&{}), rt::show::s(&{}), &({})[..], rt::show::s(&{}))", any(g, 0), any(g, 1), any(g, 2), any(g, 3), any(g, 4)),
        "Client.get" | "Client.delete" => format!("{}.call({:?}, rt::show::s(&{}), None)", any(g, 0), name[7..].to_ascii_uppercase(), any(g, 1)),
        // POST with a multipart form body of the kit's `FormPart`s (Platform 4.6; X-1408)
        "Client.postForm" => format!("{}.post_form(rt::show::s(&{}), ({})[..].iter().map(|__p| (__p.name.clone(), __p.fileName.clone(), __p.mediaType.clone(), __p.bytes.clone())).collect())", any(g, 0), any(g, 1), any(g, 2)),
        "Client.post" | "Client.put" | "Client.patch" => {
            format!("{}.call({:?}, rt::show::s(&{}), Some(rt::show::s(&{})))", any(g, 0), name[7..].to_ascii_uppercase(), any(g, 1), any(g, 2))
        }
        "Header.of" | "kit:fortis.http.client:Header" => format!("rt::http::Header::of(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Response.text" => format!("{}.text()", any(g, 0)),
        "Response.header" => format!("{}.header(rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "log.info" | "log.warn" | "log.error" => format!("rt::records::log({:?}, &{}, {:?})", &name[4..], any(g, 0), crate::gen::source_name(g.f)),
        "Clock.now" => format!("{}.now()", any(g, 0)),
        "Clock.frozen" => format!("{}.frozen({})", any(g, 0), arg(1)),
        "Clock.elapsedSince" => format!("{}.elapsed_since({})", any(g, 0), arg(1)),
        "Random.below" => format!("{}.below({})", any(g, 0), arg(1)),
        "Random.seeded" => format!("{}.seeded({})", any(g, 0), arg(1)),
        "Network.resolve" => format!("{}.resolve({})", any(g, 0), arg(1)),
        "Network.allowHosts" => format!("{}.allow_hosts(&({})[..])", any(g, 0), any(g, 1)),
        "Process.run" => format!("{}.run({}, &{})", any(g, 0), arg(1), args.get(2).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "Vec::<String>::new()".into())),
        "RawSql.execute" => format!("{}.execute({})", any(g, 0), arg(1)),
        "Environment.get" => format!("{}.get({})", any(g, 0), arg(1)),
        "reveal" if g.f.label.contains("intrinsic reveal.") => format!("rt::host::reveal_indirect(&{}, {})", any(g, 0), value(g, 1)),
        "reveal" => format!("rt::host::reveal(&{}, {}, {:?}, {line})", any(g, 0), value(g, 1), format!("{}::{}", g.f.lexical_module(), g.f.label)),
        // the token verifiers of `fortis.security` (v0.3 R19; X-926): fortis-runtime's auth core through rt::tokens,
        // which only the HTTP runtime has
        "Tokens.checkKey" => format!("rt::tokens::check_key(rt::show::s(&{}), &({}).clone())", any(g, 0), any(g, 1)),
        "Tokens.verify" => format!(
            "rt::tokens::verify(rt::show::s(&{}), rt::show::s(&{}), &({}).clone(), &({}).clone(), &({}).clone(), {})",
            any(g, 0), any(g, 1), any(g, 2), any(g, 3), any(g, 4), value(g, 5)
        ),
        "Tokens.claimText" => format!("rt::tokens::claim_text(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Tokens.claimInteger" => format!("rt::tokens::claim_integer(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Tokens.claimFlag" => format!("rt::tokens::claim_flag(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Tokens.bearer" => format!("rt::tokens::bearer(rt::show::s(&{}))", any(g, 0)),
        "Tokens.sameKey" => format!("rt::tokens::same_key(rt::show::s(&{}), &({}).clone())", any(g, 0), any(g, 1)),
        // an array claim's strings, a token's scopes, and a token checked against an issuer's key set (X-1417)
        "Tokens.claimTexts" => format!("rt::tokens::claim_texts(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Tokens.claimScopes" => format!("rt::tokens::claim_scopes(rt::show::s(&{}))", any(g, 0)),
        "Tokens.verifyIssued" => format!(
            "rt::tokens::verify_issued(rt::show::s(&{}), rt::show::s(&{}), rt::show::s(&{}), &({})[..], {})",
            any(g, 0), any(g, 1), any(g, 2), any(g, 3), value(g, 4)
        ),
        "Tokens.refreshIssued" => format!("rt::tokens::refresh_issued(rt::show::s(&{}), rt::show::s(&{}))", any(g, 0), any(g, 1)),
        "Path.parse" => format!("rt::host::Path::parse(&{})", any(g, 0)),
        "Sqlite.open" | "kit:fortis.data.sqlite:Sqlite" => format!("rt::data::open(&{}, &{})", any(g, 0), any(g, 1)),
        "Database.migrate" => format!("{}.migrate(&{}, &{})", any(g, 0), any(g, 1), any(g, 2)),
        "Database.connect" => format!("{}.connect()", any(g, 0)),
        "Database.reachable" => format!("{}.reachable()", any(g, 0)),
        "Db.transaction" => format!("{}.transaction()", any(g, 0)),
        "Tx.commit" => format!("{}.commit()", any(g, 0)),
        "Tx.rollback" => format!("{}.rollback()", any(g, 0)),
        "Tx.abandon" => format!("{}.abandon()", any(g, 0)),
        // one statement per engine (X-1407), or the one text of a kit that passes one
        "fortis.data.execute" | "fortis.data.query" if args.len() == 4 => format!("rt::data::{}_for({}, &{}, &{}, &{})", name.rsplit('.').next().unwrap(), g.expr(&args[0].value, Want::Ref), any(g, 1), any(g, 2), any(g, 3)),
        "fortis.data.execute" | "fortis.data.query" => format!("rt::data::{}({}, &{}, &{})", name.rsplit('.').next().unwrap(), g.expr(&args[0].value, Want::Ref), any(g, 1), any(g, 2)),
        "Postgres.open" => format!("rt::data::open_postgres(&{}, &{}, {} as i64, &{})", any(g, 0), any(g, 1), value(g, 2), any(g, 3)),
        "FileSystem.readText" => format!("{}.read_text(&{})", any(g, 0), any(g, 1)),
        "FileSystem.writeAll" => format!("{}.write_all(&{}, &{})", any(g, 0), any(g, 1), any(g, 2)),
        "FileSystem.readAll" => format!("{}.read_all(&{})", any(g, 0), any(g, 1)),
        "FileSystem.open" => format!("{}.open(&{})", any(g, 0), any(g, 1)),
        "FileSystem.create" => format!("{}.create(&{})", any(g, 0), any(g, 1)),
        "FileSystem.subtree" => format!("{}.subtree(&{})", any(g, 0), any(g, 1)),
        "File.readAll" => format!("{}.read_all()", any(g, 0)),
        "File.writeAll" => format!("{}.write_all(&{})", any(g, 0), any(g, 1)),
        "File.close" => format!("{}.close()", any(g, 0)),
        // ---- Int (6.4)
        "Int.add" | "Int.sub" | "Int.mul" | "Int.div" | "Int.rem" => format!("rt::numeric::int_{}({}, {})", &name[4..], arg(0), arg(1)),
        "Int.shiftLeft" => format!("rt::numeric::int_shift_left({}, {})", arg(0), arg(1)),
        "Int.shiftRight" => format!("rt::numeric::int_shift_right({}, {})", arg(0), arg(1)),
        "Int.wrappingAdd" => format!("{}.wrapping_add({})", arg(0), arg(1)),
        "Int.wrappingSub" => format!("{}.wrapping_sub({})", arg(0), arg(1)),
        "Int.wrappingMul" => format!("{}.wrapping_mul({})", arg(0), arg(1)),
        "Int.saturatingAdd" => format!("{}.saturating_add({})", arg(0), arg(1)),
        "Int.saturatingSub" => format!("{}.saturating_sub({})", arg(0), arg(1)),
        "Int.saturatingMul" => format!("{}.saturating_mul({})", arg(0), arg(1)),
        "Int.validate" => format!("rt::Outcome::Ok({})", arg(0)),
        // ---- the sized integer types (6.4; X-1377): each type's own module of fortis-native's `numeric`
        _ if integer_family(name).is_some() => {
            let (module, function) = integer_family(name).unwrap();
            let passed: Vec<String> = (0..args.len()).map(|i| arg(i)).collect();
            format!("rt::numeric::{module}::{function}({})", passed.join(", "))
        }
        // ---- floats (6.5)
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "exp" | "ln" | "log2" | "log10" | "cbrt" => format!("rt::float::math({name:?}, {}, 0.0)", arg(0)),
        "atan2" | "pow" | "hypot" => format!("rt::float::math({name:?}, {}, {})", arg(0), arg(1)),
        "Float.sqrt" => format!("rt::float::sqrt({})", arg(0)),
        "Float.isNaN" | "Float32.isNaN" => format!("{}.is_nan()", arg(0)),
        "Float.totalOrder" => format!("rt::float::total_order({})", arg(0)),
        "Float.bitsEqual" => format!("({}.to_bits() == {}.to_bits())", arg(0), arg(1)),
        "Float32.sqrt" => format!("rt::float::canon32(({} as f64).sqrt() as f32)", arg(0)),
        // ---- Decimal
        "Decimal.add" | "Decimal.sub" | "Decimal.mul" | "Decimal.div" | "Decimal.rem" => format!("rt::numeric::dec({}.{}(&{}), \"decimal\")", arg(0), &name[8..], arg(1)),
        "Decimal.round" => format!("rt::numeric::dec({}.round({} as i128, rt::numeric::rounding(&rt::Show::show(&{}))), \"round\")", arg(0), arg(1), any(g, 2)),
        "Decimal.fromFloat" => format!("rt::numeric::dec(rt::Decimal::from_float({}, {} as i128, rt::numeric::rounding(&rt::Show::show(&{}))), \"fromFloat\")", arg(0), arg(1), any(g, 2)),
        "Decimal.scale" => format!("({}.scale as i64)", arg(0)),
        // ---- text (6.6)
        "String.from" => format!("rt::Show::show(&{})", any(g, 0)),
        "String.scalarCount" | "StringView.scalarCount" => format!("rt::text::scalar_count({})", arg(0)),
        "String.byteCount" | "StringView.byteCount" => format!("rt::text::byte_count({})", arg(0)),
        // a slice is a view of its text (`StringView from self`): borrowed when the result is a loan, the outcome of a
        // `try` slice's included, so a slice bound to a local or passed on is the view its type says (the reviews of
        // 10 December: `let v = s.slice(0, 2) or fail` was an owned copy where `&str` was wanted)
        "String.slice" | "StringView.slice" if matches!(ty, Type::Loan { .. }) || matches!(ty, Type::Named(n) if n.name == "Outcome" && matches!(n.args.first(), Some(Type::Loan { .. }))) => format!("rt::text::slice_view({}, {}, {})", arg(0), arg(1), arg(2)),
        "String.slice" | "StringView.slice" => format!("rt::text::slice({}, {}, {})", arg(0), arg(1), arg(2)),
        "String.scalarAt" | "StringView.scalarAt" => format!("rt::text::scalar_at({}, {})", arg(0), arg(1)),
        "Scalar.digitValue" => format!("rt::text::digit_value({})", arg(0)),
        "Scalar.hexValue" => format!("rt::text::hex_value({})", arg(0)),
        "Builder.create" => "rt::text::Builder::create()".to_string(),
        "Builder.append" | "Builder.appendScalar" => format!("{}.append(&{})", any(g, 0), any(g, 1)),
        "Builder.appendLine" => format!("{}.append_line(&{})", any(g, 0), any(g, 1)),
        "Builder.finish" => format!("{}.finish()", any(g, 0)),
        "Text.words" => format!("rt::text::words({})", arg(0)),
        // `fortis.regex` (16.2; X-1405): fortis-runtime's engine, which the VM runs too
        "Regex.search" => format!("rt::regex::search({}, {}, {}, {})", arg(0), arg(1), arg(2), arg(3)),
        "Regex.searchAll" => format!("rt::regex::search_all({}, {}, {})", arg(0), arg(1), arg(2)),
        "Regex.splitText" => format!("rt::regex::split_text({}, {}, {})", arg(0), arg(1), arg(2)),
        "Regex.replaceText" => format!("rt::regex::replace_text({}, {}, {}, {})", arg(0), arg(1), arg(2), arg(3)),
        "Regex.fortisGroup" => format!("rt::regex::group({}, {}, {})", arg(0), arg(1), arg(2)),
        "Regex.fortisOptionalGroup" => format!("rt::regex::optional_group({}, {}, {})", arg(0), arg(1), arg(2)),
        "Regex.fortisOffset" => format!("rt::regex::offset({}, {})", arg(0), arg(1)),
        // a digit group's number, as the field's integer type, which Rust infers from the field: the checker proved the type
        // admits every number the digits spell
        "Regex.fortisDigits" => format!("rt::regex::digits({}, {}, {})", arg(0), arg(1), arg(2)),
        "Regex.fortisOptionalDigits" => format!("rt::regex::optional_digits({}, {}, {})", arg(0), arg(1), arg(2)),
        // the everyday text operations (6.6, X-479): the runtime's own functions, the VM's as well
        "String.trim" | "StringView.trim" if matches!(ty, Type::Loan { .. }) => format!("rt::text::trim({})", arg(0)),
        "String.trim" | "StringView.trim" => format!("rt::text::trim({}).to_string()", arg(0)),
        "String.trimStart" | "StringView.trimStart" if matches!(ty, Type::Loan { .. }) => format!("rt::text::trim_start({})", arg(0)),
        "String.trimStart" | "StringView.trimStart" => format!("rt::text::trim_start({}).to_string()", arg(0)),
        "String.trimEnd" | "StringView.trimEnd" if matches!(ty, Type::Loan { .. }) => format!("rt::text::trim_end({})", arg(0)),
        "String.trimEnd" | "StringView.trimEnd" => format!("rt::text::trim_end({}).to_string()", arg(0)),
        "String.find" | "StringView.find" => format!("rt::text::find({}, {})", arg(0), arg(1)),
        "String.startsWith" | "StringView.startsWith" => format!("rt::text::starts_with({}, {})", arg(0), arg(1)),
        "String.endsWith" | "StringView.endsWith" => format!("rt::text::ends_with({}, {})", arg(0), arg(1)),
        "String.split" | "StringView.split" => format!("rt::text::split({}, {})", arg(0), arg(1)),
        "String.splitOnce" | "StringView.splitOnce" => format!("rt::text::split_once({}, {})", arg(0), arg(1)),
        "String.lines" | "StringView.lines" => format!("rt::text::lines({})", arg(0)),
        "String.replace" | "StringView.replace" => format!("rt::text::replace({}, {}, {})", arg(0), arg(1), arg(2)),
        "String.asciiUpper" | "StringView.asciiUpper" => format!("rt::text::ascii_upper({})", arg(0)),
        "String.asciiLower" | "StringView.asciiLower" => format!("rt::text::ascii_lower({})", arg(0)),
        // ---- time
        // saturating at the largest `Duration` (15; the owner's decision of 10 December 2026, review Q8; D-1684)
        "Duration.days" | "Duration.hours" | "Duration.minutes" | "Duration.seconds" | "Duration.milliseconds" => format!("rt::Duration::saturating({}, {})", arg(0), ns(&name[9..])),
        "Duration.add" | "Duration.sub" | "Duration.multiply" => format!("rt::Duration::{}({}, {})", &name[9..], arg(0), arg(1)),
        "Duration.nanoseconds" => format!("{}.nanoseconds()", any(g, 0)),
        "Timestamp.epoch" => "rt::Timestamp(0)".to_string(),
        "Timestamp.add" => format!("rt::Timestamp::add({}, {})", arg(0), arg(1)),
        "Timestamp.after" => format!("({} > {})", arg(0), arg(1)),
        "Timestamp.before" => format!("({} < {})", arg(0), arg(1)),
        // ---- collections (6.7)
        // ---- structured concurrency (12.5; fortis-native task.rs)
        "Scope.launch" | "Scope.launchParallel" => {
            let fut_expr = args.get(1).map(|a| &a.value);
            // the function whose future is launched: a direct call, or a local future one made (D-27)
            let made_by = match fut_expr.map(|e| &e.kind) {
                Some(ExprKind::Call { callee: Callee::Func(f), .. }) => Some(f.clone()),
                Some(ExprKind::Place(p, _)) if p.proj.is_empty() => g.future_fns.get(&p.local).cloned(),
                _ => None,
            };
            let fname = match made_by.as_ref().and_then(|f| g.prog.function(f)) {
                Some(fd) => crate::gen::source_name(fd),
                None if matches!(fut_expr.map(|e| &e.kind), Some(ExprKind::Call { callee: Callee::Value(_), .. })) => "lambda".to_string(),
                None => "work".to_string(),
            };
            let is_try = fut_expr.is_some_and(|e| crate::types::args_of(&e.ty).first().is_some_and(|t| crate::types::name_of(t) == Some("Outcome")));
            let scope = any(g, 0);
            let result = crate::types::args_of(&args[1].value.ty)[0].clone();
            // a parallel future whose arguments and result own plain data and whose body suspends only at
            // `checkpoint()` runs on the CPU worker pool, made there from the arguments it owns; any other runs on the
            // scheduler's thread, which the build reports (E-INT-004; 12.5, D-1810)
            if let Some(mut e) = fut_expr.filter(|_| name == "Scope.launchParallel") {
                while let ExprKind::Temp { value, .. } = &e.kind {
                    e = value;
                }
                match crate::pool::parallel(g.prog, e) {
                    Err(why) => {
                        let reason = format!("`launchParallel` runs this future on the scheduler's thread natively, not on the CPU worker pool: {why}");
                        g.audit.scheduled.push((g.f.name.clone(), line, "parallel", reason));
                    }
                    Ok(placement) => {
                        if let ExprKind::Call { callee, args: fargs } = &e.kind {
                            if let Some(code) = owning_launch_as(g, callee, fargs, true, line, true) {
                                let method = if is_try { "launch_parallel_pooled_try" } else { "launch_parallel_pooled" };
                                let turn = crate::pool::turn_call(placement);
                                let consume = g.completed_value(&result, "__value", "__reported_by");
                                return format!("{{ let __make = {code}; {scope}.{method}({fname:?}, __make){turn}.consume_with(move |__value, __reported_by| {{ {consume} }}) }}");
                            }
                        }
                    }
                }
            }
            // a future launched on a pool or detached owns what it holds: its arguments are bound inside an owning
            // `async move` block, so a temporary copy (`copy data`) lives as long as the future (C.2)
            let owning = name == "Scope.launchParallel" || g.launch_detachable;
            // a future launched directly owns its call's temporaries (12.3, X-251); one launched on a pool or detached
            // owns everything it holds (C.2): such a call's arguments are bound inside an owning `async move` block
            let fut = match fut_expr.map(|e| &e.kind) {
                Some(ExprKind::Call { callee, args: fargs }) => match owning_launch(g, callee, fargs, owning, line) {
                    Some(code) => format!("rt::task::FutureValue::new({fname:?}, {code})"),
                    None => value(g, 1),
                },
                _ => value(g, 1),
            };
            let method = if name == "Scope.launchParallel" {
                if is_try { "launch_parallel_try" } else { "launch_parallel" }
            } else if g.launch_detachable {
                if is_try { "launch_detachable_try" } else { "launch_detachable" }
            } else if is_try {
                "launch_try"
            } else {
                "launch"
            };
            let consume = g.completed_value(&result, "__value", "__reported_by");
            format!("{{ let __future = {fut}; {scope}.{method}(__future.name, __future.future).consume_with(move |__value, __reported_by| {{ {consume} }}) }}")
        }
        "Scope.launchBlocking" => {
            let scope = any(g, 0);
            let mut operand = &args[1].value;
            while let ExprKind::Temp { value, .. } = &operand.kind { operand = value; }
            let direct = matches!(operand.kind, ExprKind::Closure { .. });
            let result = match fortis_types::types::strip(&args[1].value.ty) {
                Type::Fn { ret, .. } => ret.as_ref(),
                _ => unreachable!("launchBlocking takes a function"),
            };
            // work whose captures and result may cross runs on the blocking pool's threads, its future made there, and
            // from its turn when a task that never starts would consume its captures; any other runs on the scheduler's
            // thread, which the build reports (E-INT-004; D-1526, D-1809; pool.rs)
            let decision = crate::pool::blocking(g.prog, operand, result);
            if let Err(why) = &decision {
                let reason = format!("`launchBlocking` runs this work on the scheduler's thread natively, not on the blocking pool: {why}");
                g.audit.scheduled.push((g.f.name.clone(), line, "blocking", reason));
            }
            let pooled = direct && decision.is_ok();
            let turn = decision.as_ref().map_or("", |p| crate::pool::turn_call(*p));
            g.closure_as_future = direct;
            g.closure_as_constructor = pooled;
            let work = value(g, 1);
            g.closure_as_future = false;
            g.closure_as_constructor = false;
            let work = if direct { work } else if crate::cancellation::value(g.prog, g.f, operand) {
                format!("{{ let __work = {work}; async move {{ __work().await }} }}")
            } else {
                format!("{{ let __work = {work}; async move {{ Ok(__work()) }} }}")
            };
            let method = if pooled { "launch_blocking_pooled" } else if g.launch_detachable { "launch_blocking_detachable" } else { "launch_blocking_future" };
            let consume = g.completed_value(result, "__value", "__reported_by");
            let result_ty = crate::types::rust_ty(result, g.prog);
            let annotation = if result_ty.contains("impl ") { String::new() } else { format!(": {result_ty}") };
            let turn = if pooled { turn } else { "" };
            format!("{scope}.{method}({work}){turn}.consume_with(move |__value{annotation}, __reported_by| {{ {consume} }})")
        }
        "Scope.detach" => {
            // a launch written as `detach`'s task is detached, as a `let` one initialised is (12.5; X-956): its future
            // owns what it holds, so it is launched `'static`
            let mut task = args.get(1).map(|a| &a.value);
            while let Some(ExprKind::Temp { value, .. }) = task.map(|e| &e.kind) {
                task = Some(value);
            }
            let inline = matches!(task.map(|e| &e.kind), Some(ExprKind::Call { callee: Callee::Intrinsic(n), .. }) if matches!(n.as_str(), "Scope.launch" | "Scope.launchBlocking"));
            let scope = any(g, 0);
            let saved = g.launch_detachable;
            g.launch_detachable = g.launch_detachable || inline;
            let task = value(g, 1);
            g.launch_detachable = saved;
            format!("{scope}.detach({task})")
        }
        "Task.abandon" => format!("{{ let _ = {}.abandon().await; }}", value(g, 0)),
        // a cancellation point for pool work: a cancelled task leaves here, unwinding the open blocks (12.4). In a
        // synchronous function it is the runtime's synchronous check, which needs no `await` (D-1010, X-933)
        "checkpoint" if !g.is_async => "rt::task::checkpoint_sync()".to_string(),
        "checkpoint" => {
            let ab = g.exit_code(0, true);
            format!("(match rt::task::checkpoint().await {{ Ok(()) => (), Err(__c) => {{ {ab} return Err(__c); }} }})")
        }
        "join" => g.joined_future(args),
        "Clock.sleep" | "Mutex.lock" => g.intrinsic_future(name, args),
        "injectDefect" => format!("rt::defect(&{})", any(g, 0)),
        "List.default" => "Vec::new()".to_string(),
        "List.count" | "Array.count" => format!("rt::collections::count(&{})", any(g, 0)), // D-160: checked
        // a view reads the array's own elements (X-578)
        "Array.asView" => format!("({} as &dyn rt::fixed::Sequence<_>)", arg(0)),
        "List.get" | "Array.get" => {
            // `(alias T from self)?`: a loan of the item, or the item itself when it is trivial
            // A stored optional is still the item: absence of the lookup is a separate layer (X-800).
            let lookup = format!("rt::collections::list_get_ref({}, {})", arg(0), arg(1));
            if trivial(ty, g.prog) || matches!(ty, Type::Optional(i) if crate::types::trivial(i, g.prog)) {
                format!("{lookup}.copied()")
            } else {
                lookup
            }
        }
        "Scalar.of" => format!("rt::text::scalar_of({})", arg(0)),
        "List.at" => format!("rt::collections::list_at({}, {})", arg(0), arg(1)),
        "List.push" => {
            // an item narrowed from an optional (`if e != null { push(move e) }`) is unwrapped
            let elem = args.first().and_then(|a| crate::types::args_of(&a.value.ty).first().cloned());
            let item = match (elem, args.get(1)) {
                (Some(t), Some(x)) => g.narrowed(&x.value, &t),
                _ => None,
            };
            format!("{}.push({})", any(g, 0), item.unwrap_or_else(|| value(g, 1)))
        }
        "List.pop" => format!("{}.pop()", any(g, 0)),
        "List.set" => format!("rt::collections::list_set({}, {}, {})", arg(0), arg(1), value(g, 2)),
        "List.clear" => format!("{}.clear()", any(g, 0)),
        // a checked index, as the interpreter's and the VM's: an index the checkers proved wrongly stops with the
        // dynamic check, never a Rust panic (D-1880)
        "Array.set" => format!("{{ let __i = {}; {}[rt::collections::Slot(__i)] = {}; }}", arg(1), any(g, 0), value(g, 2)),
        "List.iterate" => format!("rt::collections::Cursor::new({})", arg(0)),
        // `Deque.iterate` (X-576): the library class keeps `front`, the first item last, and `back`, the last item last
        "Deque.iterate" => {
            let recv = arg(0);
            format!("rt::collections::Cursor::joined(&{recv}.front, &{recv}.back)")
        }
        "ListCursor.next" => {
            // `(alias T from self)?`: a loan of the item, or the item itself when it is trivial, as `List.get`
            if trivial(ty, g.prog) || matches!(ty, Type::Optional(i) if crate::types::trivial(i, g.prog)) {
                format!("{}.next().copied()", any(g, 0))
            } else {
                format!("{}.next()", any(g, 0))
            }
        }
        "List.consumeEach" => format!("{{ let mut __f = {}; for __x in {} {{ (__f)(__x); }} }}", value(g, 1), value(g, 0)),
        "Array.filled" => {
            let v = value(g, 0);
            format!("vec![{v}; {} as usize]", arg(1))
        }
        // Fixed collections, beside Array.filled (X-1176).
        "FixedList.default" => format!("{}::new()", rust_ty(ty, g.prog).replace('<', "::<")),
        "FixedMap.default" => format!("{}::new()", rust_ty(ty, g.prog).replace('<', "::<")),
        "FixedList.count" | "FixedMap.count" => format!("{}.count()", any(g, 0)),
        "ListView.count" => format!("({}.len() as i64)", any(g, 0)),
        "FixedList.asView" => format!("({} as &dyn rt::fixed::Sequence<_>)", arg(0)),
        "FixedList.get" | "FixedList.at" | "ListView.get" => {
            let call = if name == "ListView.get" { format!("if {} < 0 {{ None }} else {{ {}.get({} as usize) }}", arg(1), any(g, 0), arg(1)) }
                else { format!("{}.{}({})", any(g, 0), if name == "FixedList.at" { "at" } else { "get" }, arg(1)) };
            let item = crate::types::args_of(&args[0].value.ty).first().cloned();
            if item.as_ref().is_some_and(|t| trivial(t, g.prog)) { format!("({call}).copied()") } else { format!("({call})") }
        }
        "FixedList.push" => format!("{}.push({})", any(g, 0), value(g, 1)),
        "FixedList.pop" => format!("{}.pop()", any(g, 0)),
        "FixedList.set" => format!("{}.set({}, {})", any(g, 0), arg(1), value(g, 2)),
        "FixedMap.get" => {
            let k = key(g, args, 1);
            let call = format!("{}.get({k})", any(g, 0));
            if trivial(ty, g.prog) || matches!(ty, Type::Optional(i) if trivial(i, g.prog)) { format!("{call}.copied()") } else { call }
        }
        "FixedMap.set" => format!("{}.set({}, {})", any(g, 0), value(g, 1), value(g, 2)),
        "FixedMap.containsKey" | "FixedMap.remove" => {
            let k = key(g, args, 1);
            format!("{}.{}({k})", any(g, 0), if name == "FixedMap.remove" { "remove" } else { "contains_key" })
        }
        "FixedMap.keys" | "FixedMap.values" => {
            let field = if name == "FixedMap.keys" { 0 } else { 1 };
            format!("{{ let mut __out: {} = rt::fixed::FixedList::new(); for __entry in {}.iter() {{ rt::value(__out.push(__entry.{field}.clone())); }} __out }}", rust_ty(ty, g.prog), any(g, 0))
        }
        "Map.default" => "rt::OrderedMap::new()".to_string(),
        "Map.get" => {
            // `(alias V from self)?`: a loan of the value, or the value itself when it is trivial, as `List.get`. A
            // copy would be a second owner, and its drop would run the value's `cleanup` again (12.2; D-338)
            let k = key(g, args, 1);
            if trivial(ty, g.prog) || matches!(ty, Type::Optional(i) if crate::types::trivial(i, g.prog)) {
                format!("{}.get({k}).copied()", any(g, 0))
            } else {
                format!("{}.get({k})", any(g, 0))
            }
        }
        "Map.set" => format!("{}.set({}, {})", any(g, 0), value(g, 1), value(g, 2)),
        // a map's `add` (6.7; X-1160): a key already present fails `collection.duplicate_key`, the value abandoned when it
        // is linear and Abandonable, else destroyed, and the key dropped; the map is unchanged
        "Map.add" | "OrderedMap.add" => {
            let value_ty = args.get(2).map(|a| a.value.ty.clone());
            let value_name = value_ty.as_ref().and_then(|t| name_of_pub(t)).map(str::to_string);
            let abandonable = value_name.as_deref().filter(|n| *n != "Task").and_then(|n| g.prog.type_def(n)).is_some_and(|d| d.implements.iter().any(|i| i == "Abandonable"));
            let dispose = match value_name.as_deref() {
                Some("Task") => "let _ = __v.abandon().await;".to_string(),
                Some("Tx") if value_ty.as_ref().is_some_and(|t| rust_ty(t, g.prog) == "rt::data::Tx") => "rt::trace::event(\"abandon Tx\"); rt::data::Tx::abandon(__v);".to_string(),
                Some(n) if abandonable => format!("rt::trace::event(\"abandon {n}\"); {}::abandon(__v);", ident(n)),
                _ => "drop(__v);".to_string(),
            };
            // an outcome's failure is handed on as the failure's cause, and a success's value destroyed (10.6, 10.7)
            let outcome = value_name.as_deref() == Some("Outcome");
            let (dispose, cause) = if outcome {
                ("let __cause = match __v { Err(__f) => Some(Box::new(__f)), Ok(__x) => { drop(__x); None } };".to_string(), "__duplicate.cause = __cause; ")
            } else {
                (dispose, "")
            };
            let (m, k, v) = (any(g, 0), value(g, 1), value(g, 2));
            format!("{{ let __k = {k}; let __v = {v}; if {m}.contains_key(&__k) {{ {dispose} drop(__k); #[allow(unused_mut)] let mut __duplicate = rt::Failure::new(\"collection.duplicate_key\", {:?}); {cause}Err(__duplicate) }} else {{ {m}.set(__k, __v); Ok(()) }} }}", crate::gen::source_name(g.f))
        }
        // the replaced value, now the caller's, or null (6.7; X-1160)
        "Map.replace" | "OrderedMap.replace" => format!("{}.replace({}, {})", any(g, 0), value(g, 1), value(g, 2)),
        "Map.containsKey" => {
            let k = key(g, args, 1);
            format!("{}.contains_key({k})", any(g, 0))
        }
        "Map.remove" | "Set.remove" => {
            let k = key(g, args, 1);
            format!("{}.remove({k})", any(g, 0))
        }
        // the member taken out, now the caller's, or null (6.7; X-1160)
        "Set.take" => {
            let k = key(g, args, 1);
            format!("{}.take({k})", any(g, 0))
        }
        "Map.count" | "Set.count" => format!("{}.count()", any(g, 0)),
        // ---- ordered and variant maps (LR 6.7, 6.9; stream O, X-1173, X-1174)
        // `OrderedMap`: `rt::SortedMap`, which finds a key by `compare` (`PartialOrd`) and keeps key order
        "OrderedMap.default" => "rt::SortedMap::new()".to_string(),
        "OrderedMap.get" => {
            // `(alias V from self)?`: a loan of the value, or the value itself when it is trivial, as `Map.get`
            let k = key(g, args, 1);
            if trivial(ty, g.prog) || matches!(ty, Type::Optional(i) if crate::types::trivial(i, g.prog)) {
                format!("{}.get({k}).copied()", any(g, 0))
            } else {
                format!("{}.get({k})", any(g, 0))
            }
        }
        "OrderedMap.set" => format!("{}.set({}, {})", any(g, 0), value(g, 1), value(g, 2)),
        "OrderedMap.containsKey" => {
            let k = key(g, args, 1);
            format!("{}.contains_key({k})", any(g, 0))
        }
        "OrderedMap.remove" => {
            let k = key(g, args, 1);
            format!("{}.remove({k})", any(g, 0))
        }
        "OrderedMap.count" => format!("{}.count()", any(g, 0)),
        // `VariantMap.get`: the entry for a variant, by its name; the literal has one for every variant (X-1173, D-1643)
        "VariantMap.get" => {
            let en = args.get(1).and_then(|a| name_of_pub(&a.value.ty)).map(str::to_string);
            let variants = en.as_deref().and_then(|n| g.prog.type_def(n)).and_then(|d| match &d.kind {
                TypeKind::Enum { variants } => Some(variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>()),
                _ => None,
            });
            let (Some(en), Some(variants)) = (en, variants) else {
                g.err_pub(line, "VariantMap.get: the key type is not an enum");
                return "()".into();
            };
            let arms: Vec<String> = variants.iter().map(|v| format!("{}::{} {{ .. }} => {v:?}", ident(&en), ident(v))).collect();
            let found = format!(
                "{{ let __variant: &str = match {} {{ {}, #[allow(unreachable_patterns)] _ => unreachable!() }}; {}{}.iter().find(|__e| __e.0 == __variant).expect(\"VariantMap.get: the checker proved an entry for every variant\").1 }}",
                key(g, args, 1),
                arms.join(", "),
                if trivial(ty, g.prog) { "" } else { "&" },
                any(g, 0)
            );
            found
        }
        "Set.default" => "rt::OrderedSet::new()".to_string(),
        "Set.add" => format!("{}.add({})", any(g, 0), value(g, 1)),
        // the equal member replaced, now the caller's, or null (6.7; X-1160)
        "Set.replace" => format!("{}.replace({})", any(g, 0), value(g, 1)),
        "Set.contains" => {
            let k = key(g, args, 1);
            format!("{}.contains({k})", any(g, 0))
        }
        // ---- outcomes (10)
        "Must.create" | "Must.discharge" => "()".to_string(),
        // A success used directly as a match/or-recover operand has no Err value from which Rust can infer
        // its error parameter. Fortis outcomes always carry Failure, even when success was proved (X-553).
        "Outcome.success" => format!("rt::Outcome::Ok({})", value(g, 0)),
        "Outcome.failure" => format!("Err({})", value(g, 0)),
        "annotate" => format!("{}.annotate({})", value(g, 0), value(g, 1)),
        // ---- shared ownership (7.8, 12.7)
        "Shared.create" => format!("rt::Shared::create({})", value(g, 0)),
        "Shared.retain" => {
            g.audit.refcount_at(&g.f.name.clone(), line, "retain");
            format!("{}.retain() /* retain */", any(g, 0))
        }
        "Shared.downgrade" => format!("{}.downgrade()", any(g, 0)),
        "Weak.upgrade" => {
            g.audit.refcount_at(&g.f.name.clone(), line, "upgrade");
            format!("{}.upgrade() /* upgrade */", any(g, 0))
        }
        "Weak.retain" => format!("{}.retain()", any(g, 0)),
        "Mutex.create" => format!("rt::Mutex::create({})", value(g, 0)),
        "Mutex.lockBlocking" => format!("{}.lock_blocking()", any(g, 0)),
        "MutexGuard.get" => format!("{}.get()", any(g, 0)),
        "MutexGuard.set" => format!("{}.set({})", any(g, 0), value(g, 1)),
        "MutexGuard.replace" => format!("{}.replace({})", any(g, 0), value(g, 1)),
        "AtomicInt.create" => format!("rt::AtomicInt::create({})", arg(0)),
        "AtomicBool.create" => format!("rt::AtomicBool::create({})", arg(0)),
        "AtomicInt.load" | "AtomicBool.load" => format!("{}.load_ordered({})", any(g, 0), atomic_order(g, args, 1, &["SeqCst", "Acquire"])),
        "AtomicInt.store" | "AtomicBool.store" => format!("{}.store_ordered({}, {})", any(g, 0), arg(1), atomic_order(g, args, 2, &["SeqCst", "Release"])),
        "AtomicInt.fetchAdd" => format!("{}.fetch_add_ordered({}, {})", any(g, 0), arg(1), atomic_order(g, args, 2, &["SeqCst", "Acquire", "Release"])),
        "AtomicInt.compareExchange" | "AtomicBool.compareExchange" => format!("{}.compare_exchange({}, {}, {})", any(g, 0), arg(1), arg(2), atomic_order(g, args, 3, &["SeqCst", "Acquire", "Release"])) ,
        "Outcome.collect" => format!("rt::collections::collect({})", value(g, 0)),
        "Failures.aggregate" => format!("rt::failure::aggregate({}, {:?})", value(g, 0), crate::gen::source_name(g.f)),
        "graphemes" => format!("rt::text::graphemes({})", arg(0)),
        // Unicode 15.1 case mapping and normalisation (6.6; v0.8 R2 to R4): the runtime's tables, as the VM's
        "Text.upper" => format!("rt::text::upper({})", arg(0)),
        "Text.lower" => format!("rt::text::lower({})", arg(0)),
        "Text.nfc" => format!("rt::text::nfc({})", arg(0)),
        "Text.nfd" => format!("rt::text::nfd({})", arg(0)),
        // `Text.trim`, a coercion (8.5, X-1413): a view of its text where the result is a loan, as the method's
        "Text.trim" if matches!(ty, Type::Loan { .. }) => format!("rt::text::trim({})", arg(0)),
        "Text.trim" => format!("rt::text::trim({}).to_string()", arg(0)),
        "BytesView.count" | "Bytes.count" | "BytesView.byteCount" | "Bytes.byteCount" => format!("({}.len() as i64)", any(g, 0)),
        "BytesView.get" | "Bytes.get" => format!("rt::collections::list_get({}, {})", arg(0), arg(1)),
        "Money.multiply" | "Money.divide" => {
            // a trusted intrinsic of fortis.money: the amount times (or over) an integer, the currency kept
            let op = if name == "Money.multiply" { "mul" } else { "div" };
            let m = any(g, 0);
            let money = crate::types::rust_ty(fortis_types::types::strip(&args[0].value.ty), g.prog);
            format!("(|| -> rt::Outcome<{money}> {{ let __a = rt::numeric::dec({m}.amount.{op}(&rt::Decimal::from_int({} as i128).unwrap()), \"decimal\")?; Ok({money} {{ currency: {m}.currency, amount: __a }}) }})()", arg(1))
        }
        // a derived or core type's `equals`/`compare` that its declaration does not provide a body for: Rust's `==`
        // (the `PartialEq` the derivation or the hand-written `equals` gives) and `<`/`>` producing the `Ordering`
        // (the `PartialOrd` the derivation or the hand-written `compare` gives) (X-516; D-84, D-85). Text compares as
        // the ordering operators do, through `rt::show::s`, so a `String` and a literal meet (X-516).
        // `display` of a core Displayable type, or a derived one's: the text interpolation shows (`rt::Show`), written
        // into the builder (6.10; D-930)
        _ if name.ends_with(".display") && args.len() == 2 => format!("({}).append(&{})", any(g, 1), any(g, 0)),
        _ if name.ends_with(".equals") => {
            if crate::types::is_string(&args[0].value.ty, g.prog) || args.get(1).map_or(false, |x| crate::types::is_string(&x.value.ty, g.prog)) {
                format!("(rt::show::s(&{}) == rt::show::s(&{}))", any(g, 0), any(g, 1))
            } else {
                format!("({} == {})", arg(0), arg(1))
            }
        }
        _ if name.ends_with(".compare") => {
            let ord = crate::types::rust_ty(ty, g.prog);
            let (x, y) = if crate::types::is_string(&args[0].value.ty, g.prog) || args.get(1).map_or(false, |a| crate::types::is_string(&a.value.ty, g.prog)) {
                (format!("rt::show::s(&{})", any(g, 0)), format!("rt::show::s(&{})", any(g, 1)))
            } else {
                (arg(0), arg(1))
            };
            let (less, equal, greater) = (ident("Less"), ident("Equal"), ident("Greater"));
            format!("({{ let __a = {x}; let __b = {y}; if __a < __b {{ {ord}::{less} }} else if __a > __b {{ {ord}::{greater} }} else {{ {ord}::{equal} }} }})")
        }
        "CsrfToken.markup" => format!("{}.markup()", any(g, 0)),
        "Session.start" => format!("{}.start(&{})", any(g, 0), any(g, 1)),
        "Session.end" => format!("{}.end()", any(g, 0)),
        "Sessions.createTable" => format!("{}.create_sessions()", any(g, 0)),
        "Sessions.cookie" => format!("{{ let result: {} = {} {{ session: Some(rt::http::cookie_sessions(&{}, &{}, {}, &{}.value)), token: None, identify: None, keys: Vec::new(), issuer: None }}; result }}", crate::types::rust_ty(ty,g.prog), ident("Authenticator"), any(g,0), any(g,1), any(g,2), any(g,3)),
        "Authenticators.requireApi" => format!("if {}.session.is_some() || {}.session.is_some() {{ rt::dynamic_t::<()>(\"a session authenticator cannot be combined\"); }}", any(g,0), any(g,1)),
        "Passwords.hash" => format!("{} {{ value: rt::passwords::hash({}) }}", crate::types::rust_ty(ty, g.prog), arg(0)),
        "Passwords.dummyMatch" => format!("rt::passwords::dummy_match({})", arg(0)),
        "PasswordHash.matches" => format!("rt::passwords::matches(&{}.value, {})", any(g, 0), arg(1)),
        "SafeUrl.parse" | "Page.html" | "Page.redirect"
        | "Shown.blank" | "Shown.text" | "Shown.error" | "Shown.input"
        => {
            let (owner, _) = name.split_once('.').unwrap();
            let module = match owner {
                "Passwords" | "PasswordHash" => "fortis.security",
                "Database" => "fortis.data",
                "LocalPath" | "Session" | "CsrfToken" => "fortis.http.server",
                "Shown" => "fortis.web.forms",
                "Sessions" => "fortis.security.sessions",
                _ => "fortis.web.ssr",
            };
            let t = crate::types::rust_ty(ty, g.prog);
            format!("rt::dynamic_t::<{t}>(\"kit not available: `{owner}` comes from {module}, which this kernel does not implement\")")
        }
        _ if name.starts_with("kit:") => {
            let rest = &name["kit:".len()..];
            let (module, tname) = rest.split_once(':').unwrap_or((rest, ""));
            // Seed values have ordinary declarations; older unavailable kits retain their placeholder result.
            let declared = module == "fortis.data" || matches!(module, "fortis.web.ssr" | "fortis.web.forms" | "fortis.security.sessions")
                || module == "fortis.http.server" && matches!(tname, "LocalPath" | "Session");
            let t = if declared { crate::types::rust_ty(ty, g.prog) }
                else if crate::types::name_of(ty) == Some("Outcome") { "rt::Outcome<()>".into() } else { "()".into() };
            format!("rt::dynamic_t::<{t}>(\"kit not available: `{tname}` comes from {module}, which this kernel does not implement\")")
        }
        _ => {
            let _ = ty;
            return g.err_pub(line, format!("intrinsic `{name}` has no native lowering yet"));
        }
    };
    // a runtime operation that can fail behind an infallible signature: a defect if the proof was wrong. Named one by
    // one: `Decimal.compare`, `equals`, `hash` and `display` come from the core interfaces and cannot fail (D-1881).
    let fallible = matches!(name, "Duration.add" | "Duration.sub" | "Duration.multiply" | "Timestamp.add") || matches!(name, "Decimal.add" | "Decimal.sub" | "Decimal.mul" | "Decimal.div" | "Decimal.rem" | "Decimal.round" | "Decimal.fromFloat") || matches!(name, "Int.add" | "Int.sub" | "Int.mul" | "Int.div" | "Int.rem" | "Int.shiftLeft" | "Int.shiftRight" | "List.at" | "List.set" | "String.slice" | "StringView.slice" | "String.scalarAt" | "StringView.scalarAt" | "Clock.elapsedSince")
        || integer_family(name).is_some_and(|(_, f)| matches!(f, "add" | "sub" | "mul" | "div" | "rem" | "shift_left" | "shift_right" | "abs" | "pow"));
    if fallible && name_of_pub(ty) != Some("Outcome") {
        return format!("rt::value({s})");
    }
    s
}

/// A log statement's named fields (13, Q8; X-889), in source order, each as its canonical text (6.10), a string as
/// its own text. A field is read, never moved: a view is encoded as an owned copy of what it views (`ListView[T]` as
/// `List[T]`), an optional, which may hold a loan (an optional read parameter, D-2), as an owned copy, and any other
/// value through a reference to it.
fn log_fields(g: &mut FnGen, args: &[Arg]) -> Vec<String> {
    let mut fields = Vec::new();
    for x in args {
        let ty = &x.value.ty;
        let text = if crate::types::is_string(ty, g.prog) {
            let v = g.expr(&x.value, Want::Any);
            format!("rt::show::s(&{v}).to_string()")
        } else if matches!(crate::types::name_of(ty), Some("Bytes") | Some("BytesView")) {
            let v = g.expr(&x.value, Want::Any);
            format!("rt::records::field_text(rt::codec::bytes_to_text(&{v}))")
        } else {
            // a field holding a `Bytes` below a list, an optional, a map or a tuple writes it by its shape (D-2001); a
            // `ListView` is encoded as the `List` it views
            let shape = crate::codec::shape(ty, g.prog);
            let to_text = |v: String| match &shape {
                Some(s) => format!("rt::codec::to_text_as::<{s}, _>({v})"),
                None => format!("rt::codec::to_text({v})"),
            };
            if crate::types::name_of(ty) == Some("ListView") {
                let v = g.expr(&x.value, Want::Ref);
                format!("rt::records::field_text({})", to_text(format!("&({v}).to_vec()")))
            } else if matches!(fortis_types::types::strip(ty), Type::Optional(_)) {
                let v = g.expr(&x.value, Want::Any);
                format!("rt::records::field_text({})", to_text(format!("&({v}).clone().map(|__x| __x.to_owned())")))
            } else {
                let v = g.expr(&x.value, Want::Ref);
                format!("rt::records::field_text({})", to_text(v))
            }
        };
        fields.push(format!("({:?}, {text})", x.param));
    }
    fields
}

fn name_of_pub(t: &Type) -> Option<&str> {
    crate::types::name_of(t)
}

/// A lookup key as a reference: `&str` for text, `&value` otherwise.
fn key(g: &mut FnGen, args: &[Arg], i: usize) -> String {
    match args.get(i) {
        Some(a) if crate::types::is_string(&a.value.ty, g.prog) => g.expr(&a.value, Want::Str),
        Some(a) => {
            let v = g.expr(&a.value, Want::Ref);
            v
        }
        None => "()".into(),
    }
}
