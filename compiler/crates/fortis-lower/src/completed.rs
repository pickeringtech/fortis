//! Hidden typed consumers keep generic completed results owned without adding source bounds.
use std::collections::{BTreeMap, BTreeSet};
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

const MARKER: &str = "$completed_result";
pub fn parameters(f: &Function) -> Vec<String> {
    f.bounds.iter().filter(|(_, bound, _)| bound == MARKER).map(|(name, _, _)| name.clone()).collect()
}
pub fn parameter(name: &str) -> String { format!("__consume_{}", crate::types::ident(name)) }

fn bind(formal: &Type, actual: &Type, out: &mut BTreeMap<String, Type>) {
    match (strip(formal), strip(actual)) {
        (Type::TypeParam(name), actual) => { out.insert(name.clone(), actual.clone()); }
        (Type::Loan { inner, .. }, actual) => bind(inner, actual, out),
        (formal, Type::Loan { inner, .. }) => bind(formal, inner, out),
        (Type::Optional(formal), Type::Optional(actual)) => bind(formal, actual, out),
        (Type::Named(formal), Type::Named(actual)) => for (f, a) in formal.args.iter().zip(&actual.args) { bind(f, a, out); },
        (Type::Tuple(formal), Type::Tuple(actual)) => for (f, a) in formal.iter().zip(actual) { bind(f, a, out); },
        (Type::Record(formal), Type::Record(actual)) => for (name, f) in formal { if let Some((_, a)) = actual.iter().find(|(n, _)| n == name) { bind(f, a, out); } },
        (Type::Fn { params: fp, ret: fr, .. }, Type::Fn { params: ap, ret: ar, .. }) => { for (f, a) in fp.iter().zip(ap) { bind(f, a, out); } bind(fr, ar, out); }
        _ => {}
    }
}

pub fn arguments(f: &Function, args: &[Arg], result: Option<&Type>) -> BTreeMap<String, Type> {
    let mut out = BTreeMap::new();
    for p in &f.params {
        if let Some(a) = args.iter().find(|a| a.param == p.name) { bind(&f.locals[p.local as usize].ty, &a.value.ty, &mut out); }
    }
    if let Some(mut result) = result {
        if f.has("async") { if let Type::Named(n) = strip(result) { result = n.args.first().unwrap_or(result); } }
        if f.is_try() { if let Type::Named(n) = strip(result) { result = n.args.first().unwrap_or(result); } }
        bind(&f.ret, result, &mut out);
    }
    out
}

pub fn prepare(prog: &mut Program) {
    let mut needed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in &prog.functions {
        let mut params = BTreeSet::new();
        // Every opaque environment carries a typed consumer, including one made in a generic body.
        if let Some(closure) = &f.closure {
            for capture in &closure.captures {
                if !matches!(capture.mode, CaptureMode::Alias | CaptureMode::Editable | CaptureMode::Implicit) {
                    crate::type_params_in(&f.locals[capture.local as usize].ty, &mut params);
                }
            }
        }
        if let Some(body) = &f.body { crate::visit_block(body, &mut |e| {
            if let ExprKind::Closure { captures, .. } = &e.kind {
                for capture in captures { crate::type_params_in(&capture.ty, &mut params); }
            }
            if let ExprKind::Call { args, .. } = &e.kind {
                if crate::types::name_of(&e.ty) == Some("Future") {
                    for arg in args { if arg.mode == Mode::Owned { crate::type_params_in(&arg.value.ty, &mut params); } }
                }
            }
            if let ExprKind::Call { callee: Callee::Intrinsic(name), .. } = &e.kind {
                if matches!(name.as_str(), "join" | "Scope.launch" | "Scope.launchParallel" | "Scope.launchBlocking") { crate::type_params_in(&e.ty, &mut params); }
            }
        }); }
        needed.insert(f.name.clone(), params);
    }
    loop {
        let mut next = needed.clone();
        for f in &prog.functions {
            if let Some(body) = &f.body { crate::visit_block(body, &mut |e| {
                if let ExprKind::Call { callee: Callee::Func(name), args } = &e.kind {
                    if let Some(callee) = prog.function(name) {
                        let mapping = arguments(callee, args, Some(&e.ty));
                        for param in &needed[name] {
                            if let Some(actual) = mapping.get(param) { crate::type_params_in(actual, next.get_mut(&f.name).unwrap()); }
                        }
                    }
                }
            }); }
        }
        if next == needed { break; }
        needed = next;
    }
    for f in &mut prog.functions {
        for param in &needed[&f.name] { f.bounds.push((param.clone(), MARKER.into(), vec![])); }
    }
}
