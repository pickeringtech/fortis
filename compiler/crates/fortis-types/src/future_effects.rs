//! Value-carried future effects, separate from nominal identity (LR 11.3, X-764).
use std::collections::BTreeMap;
use crate::effects::{Deferred, Summary};
use crate::types::Type;

pub fn is_future(t: &Type) -> bool {
    matches!(t, Type::Named(n) if n.package.is_empty() && matches!(n.name.as_str(), "Future" | "Task"))
}

/// A constructor's local cleanup proof does not constrain an opaque boundary.
pub fn has_local_cleanup(t: &Type) -> bool {
    match t {
        Type::Named(n) => (!is_future(t) && n.deferred.is_some()) || n.args.iter().any(has_local_cleanup),
        Type::Optional(inner) | Type::Loan { inner, .. } => has_local_cleanup(inner),
        Type::Tuple(items) => items.iter().any(has_local_cleanup),
        Type::Record(fields) => fields.iter().any(|(_, t)| has_local_cleanup(t)),
        _ => false,
    }
}

pub fn forget_local_cleanup(t: &Type) -> Type {
    match t {
        Type::Named(n) => { let mut out = n.clone(); out.args = n.args.iter().map(forget_local_cleanup).collect(); if !is_future(t) { out.deferred = Default::default(); } Type::Named(out) }
        Type::Optional(inner) => Type::Optional(Box::new(forget_local_cleanup(inner))),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(forget_local_cleanup(inner)), mode: mode.clone(), origin: origin.clone() },
        Type::Tuple(items) => Type::Tuple(items.iter().map(forget_local_cleanup).collect()),
        Type::Record(fields) => Type::Record(fields.iter().map(|(k, t)| (k.clone(), forget_local_cleanup(t))).collect()),
        other => other.clone(),
    }
}

pub fn flat(summary: &Summary) -> Summary {
    let mut result = summary.clone();
    result.returned = None;
    result
}

pub fn join(a: &Option<Box<Deferred>>, b: &Option<Box<Deferred>>) -> Option<Box<Deferred>> {
    let (Some(a), Some(b)) = (a, b) else { return a.clone().or_else(|| b.clone()) };
    fn merge(a: &Summary, b: &Summary) -> Summary {
        let mut out = flat(a);
        out.imports(b, None, &[]);
        out.footprint.extend(b.footprint.iter().cloned());
        for ((parameter, operation), claims) in &b.terms { out.term(parameter, operation, claims); }
        out
    }
    Some(Box::new(Deferred { pool_params: a.pool_params.union(&b.pool_params).cloned().collect(), pool_safe: a.pool_safe && b.pool_safe, poll: merge(&a.poll, &b.poll), destroy: merge(&a.destroy, &b.destroy) }))
}

/// Visit owned value positions, never a callable's parameter or result signature.
pub fn map_values(t: Type, path: &str, visit: &mut impl FnMut(Type, &str) -> Type) -> Type {
    match t {
        Type::Named(mut n) => {
            n.args = n.args.into_iter().enumerate().map(|(i, a)| map_values(a, &format!("{path}.{i}"), visit)).collect();
            let value = Type::Named(n);
            if is_future(&value) { visit(value, path) } else { value }
        }
        Type::Optional(inner) => Type::Optional(Box::new(map_values(*inner, &format!("{path}.inner"), visit))),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(map_values(*inner, &format!("{path}.inner"), visit)), mode, origin },
        Type::Tuple(items) => Type::Tuple(items.into_iter().enumerate().map(|(i, a)| map_values(a, &format!("{path}.{i}"), visit)).collect()),
        Type::Record(fields) => Type::Record(fields.into_iter().map(|(k, a)| { let value = map_values(a, &format!("{path}.{k}"), visit); (k, value) }).collect()),
        value @ Type::Fn { .. } => visit(value, path),
        other => other,
    }
}

pub fn visit_values<'a>(t: &'a Type, path: &str, visit: &mut impl FnMut(&'a Type, &str)) {
    match t {
        Type::Named(n) => {
            if is_future(t) { visit(t, path); }
            for (i, a) in n.args.iter().enumerate() { visit_values(a, &format!("{path}.{i}"), visit); }
        }
        Type::Optional(inner) | Type::Loan { inner, .. } => visit_values(inner, &format!("{path}.inner"), visit),
        Type::Tuple(items) => for (i, a) in items.iter().enumerate() { visit_values(a, &format!("{path}.{i}"), visit); },
        Type::Record(fields) => for (k, a) in fields { visit_values(a, &format!("{path}.{k}"), visit); },
        Type::Fn { .. } => visit(t, path),
        _ => (),
    }
}

pub fn facts(t: Option<&Type>) -> BTreeMap<String, &Deferred> {
    let mut out = BTreeMap::new();
    if let Some(t) = t { visit_values(t, "", &mut |n, path| { if let Some(info) = n.deferred() { out.insert(path.into(), info); } }); }
    out
}

pub fn same_returned(a: Option<&Type>, b: Option<&Type>) -> bool {
    let (a, b) = (facts(a), facts(b));
    a.len() == b.len() && a.iter().all(|(path, x)| b.get(path).is_some_and(|y| x.pool_safe == y.pool_safe && x.pool_params == y.pool_params && x.poll.same_facts(&y.poll) && x.destroy.same_facts(&y.destroy)))
}

pub fn parameter_type(t: &Type, parameter: &str) -> Type {
    map_values(t.clone(), "", &mut |mut n, path| {
        let (mut poll, mut destroy) = (Summary::default(), Summary::default());
        let prefix = if matches!(n, Type::Fn { .. }) { "$callable:" } else { "$future:" };
        let key = format!("{prefix}{parameter}{path}");
        if is_future(&n) { poll.term(&key, "poll", &BTreeMap::new()); } else { poll.cancel_params.insert(key.clone()); }
        destroy.term(&key, "destroy", &BTreeMap::new());
        // a parameter's value is as pool-safe as the argument the call binds to it (12.5; D-1612)
        n.set_deferred(Some(Box::new(Deferred { pool_params: [key].into_iter().collect(), pool_safe: true, poll, destroy }))); n
    })
}

pub fn bind_parameters(t: &Type, parameter: &str, mapping: &mut BTreeMap<String, Type>) {
    visit_values(t, "", &mut |n, path| { let prefix = if matches!(n, Type::Fn { .. }) { "$callable:" } else { "$future:" }; mapping.insert(format!("{prefix}{parameter}{path}"), n.clone()); });
}

pub fn contains_future(t: &Type) -> bool {
    let mut found = false;
    visit_values(t, "", &mut |_, _| found = true);
    found
}


pub fn returned_text(value: Option<&Type>) -> String {
    fn describe(summary: &Summary) -> String {
        let authorities = summary.authorities.iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
        format!("{} authorities [{authorities}] needs_auth {}", summary.show(), if summary.needs_auth { "True" } else { "False" })
    }
    let rows = facts(value).into_iter().map(|(path, info)| format!("result{path}: poll {} destroy {}", describe(&info.poll), describe(&info.destroy))).collect::<Vec<_>>();
    if rows.is_empty() { String::new() } else { format!(" returns [{}]", rows.join("; ")) }
}


pub fn declared_terms(signature: &crate::decls::Sig<'_>, summary: &mut Summary) {
    for (parameter, value, mode) in &signature.params {
        if mode.trim_start_matches('.') != "owned" { continue; }
        visit_values(value, "", &mut |t, path| {
            let prefix = if matches!(t, Type::Fn { .. }) { "$callable:" } else { "$future:" };
            let key = format!("{prefix}{parameter}{path}");
            if is_future(t) { summary.term(&key, "poll", &BTreeMap::new()); }
            summary.term(&key, "destroy", &BTreeMap::new());
        });
    }
}
