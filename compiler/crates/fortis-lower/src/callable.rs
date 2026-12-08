//! One Rust calling form for each Fortis function type (LR Appendix C.1; X-1254).
//!
//! A function type's Rust signature is fixed by the type as written where the value is made: a parameter read at a
//! type parameter is a reference (`fn(T) Int` is `Fn(&T) -> i64`), whatever the instantiation, while the same
//! parameter at a type passed by value is the value (`fn(Int) Int` is `Fn(i64) -> i64`). A value made under one
//! form and used under the other crosses a generic boundary: a generic function's result (`make[T]() fn(T) Int`),
//! an argument for a generic callback (`apply[T](callback: fn(T?) Int, …)`), a field of a generic class
//! (`Box[T] { f: fn(T) T }`). There, and only there, the lowering wraps the value in an adapter closure that
//! converts each argument from the form the caller passes to the form the value takes. The adapter owns the value,
//! is a concrete environment like any closure, and allocates nothing unless a conversion does (text passed as
//! `&str` to a value made over `T = String`, which owns a copy for the call). A generic function is instantiated at
//! such a call instead (`specialise`), so the copy is made only for a generic class's field or method, and never
//! where `noalloc` holds: in a `noalloc` function or for a function type that promises it (X-1323).

use std::collections::BTreeMap;

use fortis_mir::model::*;
use fortis_types::types::{strip, Type};

use crate::types::*;

/// A substitution of a declaration's type parameters, by name.
pub type Subst = BTreeMap<String, Type>;

/// Bind the type parameters `decl` names to the parts of `actual` at the same places. A place where the shapes
/// differ binds nothing.
pub fn bind(decl: &Type, actual: &Type, out: &mut Subst) {
    match (decl, strip(actual)) {
        (Type::TypeParam(p), a) => {
            out.entry(p.clone()).or_insert_with(|| a.clone());
        }
        (Type::Named(d), Type::Named(a)) if d.name == a.name => d.args.iter().zip(&a.args).for_each(|(x, y)| bind(x, y, out)),
        (Type::Refined { base, .. }, Type::Named(a)) if base.name == a.name => base.args.iter().zip(&a.args).for_each(|(x, y)| bind(x, y, out)),
        (Type::Dynamic(d), Type::Dynamic(a)) if d.name == a.name => d.args.iter().zip(&a.args).for_each(|(x, y)| bind(x, y, out)),
        (Type::Optional(d), Type::Optional(a)) => bind(d, a, out),
        (Type::Loan { inner: d, .. }, Type::Loan { inner: a, .. }) => bind(d, a, out),
        (Type::Loan { inner: d, .. }, a) => bind(d, a, out),
        (Type::Tuple(d), Type::Tuple(a)) if d.len() == a.len() => d.iter().zip(a).for_each(|(x, y)| bind(x, y, out)),
        (Type::Record(d), Type::Record(a)) => {
            for (n, x) in d {
                if let Some((_, y)) = a.iter().find(|(m, _)| m == n) {
                    bind(x, y, out);
                }
            }
        }
        (Type::Fn { params: dp, ret: dr, .. }, Type::Fn { params: ap, ret: ar, .. }) if dp.len() == ap.len() => {
            dp.iter().zip(ap).for_each(|(x, y)| bind(x, y, out));
            bind(dr, ar, out);
        }
        _ => {}
    }
}

/// Every type parameter `t` names.
pub(crate) fn params_in(t: &Type, out: &mut Vec<String>) {
    match t {
        Type::TypeParam(p) => {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        Type::Named(n) | Type::Dynamic(n) => n.args.iter().for_each(|a| params_in(a, out)),
        Type::Refined { base, .. } => base.args.iter().for_each(|a| params_in(a, out)),
        Type::Optional(i) | Type::Loan { inner: i, .. } => params_in(i, out),
        Type::Tuple(ts) => ts.iter().for_each(|a| params_in(a, out)),
        Type::Record(fs) => fs.iter().for_each(|(_, a)| params_in(a, out)),
        Type::Fn { params, ret, .. } => {
            params.iter().for_each(|a| params_in(a, out));
            params_in(ret, out);
        }
        Type::Unknown(_) => {}
    }
}

/// Put `with` for each whole Rust identifier `ident(p)` in `code`.
fn replace_ident(code: &str, name: &str, with: &str) -> String {
    let word = |c: Option<char>| c.map_or(false, |c| c.is_alphanumeric() || c == '_');
    let mut out = String::new();
    let mut at = 0;
    while let Some(i) = code[at..].find(name).map(|i| at + i) {
        let end = i + name.len();
        out.push_str(&code[at..i]);
        if !word(code[..i].chars().last()) && !word(code[end..].chars().next()) {
            out.push_str(with);
        } else {
            out.push_str(name);
        }
        at = end;
    }
    out.push_str(&code[at..]);
    out
}

/// A substituted type parameter whose Rust form a declaration's signature cannot take: a function type (an
/// `impl Fn` cannot be named inside another signature) or one still unknown.
fn substitutable(s: &Subst) -> bool {
    s.values().all(|t| !matches!(strip(t), Type::Fn { .. } | Type::Unknown(_)) && fortis_types::types::known(t))
}

/// `code`, the Rust form of `t` as its declaration writes it, with the substitution `s` put in for the type
/// parameters `t` names, all at once (a parameter substituted by another's name is not substituted again).
pub fn subst_form(code: &str, t: &Type, s: &Subst, prog: &Program) -> String {
    let mut names = Vec::new();
    params_in(t, &mut names);
    names.retain(|n| s.contains_key(n));
    let marked = names.iter().enumerate().fold(code.to_string(), |acc, (i, n)| replace_ident(&acc, &ident(n), &format!("__ft_subst_{i}_end")));
    names.iter().enumerate().fold(marked, |acc, (i, n)| replace_ident(&acc, &format!("__ft_subst_{i}_end"), &rust_ty(&s[n], prog)))
}

/// The Rust form of one parameter of a function type, as the signature the value was made under takes it, with the
/// substitution `s` put in for that signature's type parameters: `T` read is `&T`, so `&i64` at `T = Int`.
pub fn param_form(t: &Type, mode: Mode, s: &Subst, prog: &Program) -> String {
    subst_form(&param_ty_in_fn(t, mode, prog), t, s, prog)
}

/// The Rust form of a function type's result, with the substitution put in.
fn result_form(ret: &Type, modifiers: &[String], s: &Subst, prog: &Program) -> String {
    subst_form(&callable_result(ret, modifiers, prog), ret, s, prog)
}

/// Convert an argument `arg` of the form `from` (what the caller passes) to the form `to` (what the value takes),
/// for a parameter of a non-function type. `None` when no conversion exists without an allocation that `alloc`
/// forbids, or at all.
fn convert(arg: &str, from: &str, to: &str, alloc: bool) -> Option<String> {
    if from == to {
        return Some(arg.to_string());
    }
    if let Some(inner) = to.strip_prefix('&').filter(|x| !x.starts_with("mut ")) {
        // a value passed where the value takes a loan of it (`i64` for `&i64`)
        if inner == from {
            return Some(format!("&{arg}"));
        }
        // text: `&str` where `&String` is taken owns a copy for the call
        if inner == "String" && from == "&str" && alloc {
            return Some(format!("&::std::string::String::from({arg})"));
        }
        // a lent `dynamic I` where the value takes a lent box cannot be made without one
        if let Some(d) = inner.strip_prefix("::std::boxed::Box<").and_then(|x| x.strip_suffix('>')) {
            if from == format!("&{d}") {
                return None;
            }
        }
    }
    if let Some(inner) = from.strip_prefix('&').filter(|x| !x.starts_with("mut ")) {
        // a loan of a value passed by value (`&i64` for `i64`): the type is `Copy`
        if inner == to {
            return Some(format!("*{arg}"));
        }
        if inner == "String" && to == "&str" {
            return Some(format!("{arg}.as_str()"));
        }
        // a lent box where the trait object is taken
        if let Some(d) = inner.strip_prefix("::std::boxed::Box<").and_then(|x| x.strip_suffix('>')) {
            if to == format!("&{d}") {
                return Some(format!("&**{arg}"));
            }
        }
    }
    let opt = |s: &str| s.strip_prefix("Option<").and_then(|x| x.strip_suffix('>')).map(str::to_string);
    if let (Some(f), Some(t)) = (opt(from), opt(to)) {
        if t.strip_prefix('&') == Some(f.as_str()) {
            return Some(format!("{arg}.as_ref()"));
        }
        if f.strip_prefix('&') == Some(t.as_str()) {
            return Some(format!("{arg}.copied()"));
        }
        if f == "&str" && t == "&String" && alloc {
            return Some(format!("{arg}.map(::std::string::String::from).as_ref()"));
        }
        if f == "&String" && t == "&str" {
            return Some(format!("{arg}.map(|__s| __s.as_str())"));
        }
    }
    None
}

/// Whether a value of function type `have` (made under the substitution `hs` of its declaration's type
/// parameters) takes its arguments in other forms than `want` (under `ws`) passes them.
pub fn differs(have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program) -> bool {
    let (Type::Fn { params: hp, param_modes: hm, ret: hr, modifiers: hmods, .. }, Type::Fn { params: wp, param_modes: wm, ret: wr, modifiers: wmods, .. }) = (strip(have), strip(want)) else { return false };
    hp.len() == wp.len()
        && (hp.iter().enumerate().any(|(i, p)| param_form(p, fn_param_mode(hm, i), hs, prog) != param_form(&wp[i], fn_param_mode(wm, i), ws, prog))
            || result_form(hr, hmods, hs, prog) != result_form(wr, wmods, ws, prog))
}

/// Whether a function type promises `noalloc`: a call through it may sit in a `noalloc` body, so whatever runs for
/// that call, an adapter included, allocates nothing (LR C.1, C.3; X-1323).
pub fn promises_noalloc(t: &Type) -> bool {
    matches!(strip(t), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "noalloc"))
}

/// Whether the adapter from `have` (under `hs`) to `want` (under `ws`) exists only with its one allocating conversion,
/// text passed as `&str` to a value made over `T = String`: the adapter is made with an allocation allowed and not
/// without (X-1323). The lowering then instantiates a generic function at the call instead, or refuses the program
/// where `noalloc` must hold.
pub fn copies_text(have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program) -> bool {
    make("__probe", have, hs, want, ws, prog, Some(false), 0).is_none() && make("__probe", have, hs, want, ws, prog, None, 0).is_some()
}

/// An adapter for a function value `code` whose Rust form is `have`'s (under `hs`), used where `want`'s form (under
/// `ws`) is expected: a closure of `want`'s form that converts each argument and calls the value. `None` when the
/// forms agree, or when no adapter exists (an async callable, a result in another form, an argument with no
/// conversion); the caller then keeps the value as it is. `depth` keeps nested adapters' names apart. `alloc` is
/// whether the function making the adapter may allocate; a `want` that promises `noalloc` forbids it too, since the
/// adapter runs where the value is called (X-1323).
pub fn adapter(code: &str, have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program, alloc: bool, depth: usize) -> Option<String> {
    make(code, have, hs, want, ws, prog, Some(alloc), depth)
}

/// `adapter`, with `alloc` `None` for a probe that allows the copy of text whatever `noalloc` says (`copies_text`).
fn make(code: &str, have: &Type, hs: &Subst, want: &Type, ws: &Subst, prog: &Program, alloc: Option<bool>, depth: usize) -> Option<String> {
    let (Type::Fn { params: hp, param_modes: hm, ret: hr, modifiers: hmods, kind: hk, dynamic: false, .. }, Type::Fn { params: wp, param_modes: wm, ret: wr, modifiers: wmods, kind: wk, .. }) = (strip(have), strip(want)) else { return None };
    if hp.len() != wp.len() || hk != wk || !substitutable(hs) || !substitutable(ws) || !differs(have, hs, want, ws, prog) {
        return None;
    }
    let alloc = alloc.map(|a| a && !promises_noalloc(want));
    if hmods.iter().chain(wmods).any(|m| m == "async") {
        return None;
    }
    let hret = result_form(hr, hmods, hs, prog);
    let wret = result_form(wr, wmods, ws, prog);
    if hret != wret {
        return None;
    }
    let mut ps = Vec::new();
    let mut args = Vec::new();
    for (i, (h, w)) in hp.iter().zip(wp).enumerate() {
        let (h_mode, w_mode) = (fn_param_mode(hm, i), fn_param_mode(wm, i));
        if h_mode != w_mode {
            return None;
        }
        let name = format!("__a{depth}_{i}");
        let from = param_form(w, w_mode, ws, prog);
        let to = param_form(h, h_mode, hs, prog);
        ps.push(format!("{name}: {from}"));
        let arg = if from == to {
            name
        } else if matches!(strip(h), Type::Fn { .. }) && matches!(strip(w), Type::Fn { .. }) && w_mode == Mode::Read {
            // a function the caller lends, in the caller's form, lent to the value in its own: the inner adapter
            // runs the other way (the value calls it)
            let inner = make(&name, w, ws, h, hs, prog, alloc, depth + 1)?;
            format!("&({inner})")
        } else {
            convert(&name, &from, &to, alloc.unwrap_or(true))?
        };
        args.push(arg);
    }
    let binding = if hk == "fn mut" { "let mut __f" } else { "let __f" };
    let r = if wret == "()" { String::new() } else { format!(" -> {wret}") };
    let f = if depth == 0 { "__f".to_string() } else { format!("__f{depth}") };
    let binding = binding.replace("__f", &f);
    Some(format!("{{ {binding} = {code}; move |{}|{r} {{ {f}({}) }} }}", ps.join(", "), args.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::{named, optional};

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

    #[test]
    fn bind_finds_the_instantiation_at_every_place() {
        let mut s = Subst::new();
        bind(&func(vec![optional(t())], named("Int")), &func(vec![optional(named("Int"))], named("Int")), &mut s);
        assert_eq!(s.get("T").map(|x| x.show()), Some("Int".to_string()));
        let mut s = Subst::new();
        bind(&func(vec![named("String")], named("Int")), &func(vec![named("String")], named("Int")), &mut s);
        assert!(s.is_empty());
    }

    #[test]
    fn a_read_type_parameter_keeps_its_loan_under_substitution() {
        let prog = Program::default();
        assert_eq!(param_form(&t(), Mode::Read, &subst(named("Int")), &prog), "&i64");
        assert_eq!(param_form(&optional(t()), Mode::Read, &subst(named("Int")), &prog), "Option<&i64>");
        assert_eq!(param_form(&named("Int"), Mode::Read, &Subst::new(), &prog), "i64");
        assert_eq!(param_form(&t(), Mode::Owned, &subst(named("Int")), &prog), "i64");
    }

    #[test]
    fn identifiers_are_replaced_whole() {
        assert_eq!(replace_ident("&__ft_54", "__ft_54", "i64"), "&i64");
        assert_eq!(replace_ident("(__ft_5455, __ft_54)", "__ft_54", "i64"), "(__ft_5455, i64)");
        assert_eq!(replace_ident("x__ft_54", "__ft_54", "i64"), "x__ft_54");
    }

    #[test]
    fn conversions_cover_each_form_pair() {
        let cases = [
            ("i64", "&i64", Some("&a")),
            ("&i64", "i64", Some("*a")),
            ("Option<i64>", "Option<&i64>", Some("a.as_ref()")),
            ("Option<&i64>", "Option<i64>", Some("a.copied()")),
            ("&String", "&str", Some("a.as_str()")),
            ("&str", "&String", Some("&::std::string::String::from(a)")),
            ("&::std::boxed::Box<dyn I>", "&dyn I", Some("&**a")),
            ("&dyn I", "&::std::boxed::Box<dyn I>", None),
            ("i64", "&str", None),
        ];
        for (from, to, want) in cases {
            assert_eq!(convert("a", from, to, true).as_deref(), want, "{from} -> {to}");
        }
        assert_eq!(convert("a", "&str", "&String", false), None);
    }

    #[test]
    fn a_generic_result_is_adapted_to_its_instantiation() {
        let prog = Program::default();
        let have = func(vec![t()], named("Int"));
        let want = func(vec![named("Int")], named("Int"));
        let code = adapter("make::<i64>()", &have, &subst(named("Int")), &want, &Subst::new(), &prog, true, 0).unwrap();
        assert_eq!(code, "{ let __f = make::<i64>(); move |__a0_0: i64| -> i64 { __f(&__a0_0) } }");
        // a class instantiation is lent either way: nothing to adapt
        assert!(adapter("v", &have, &subst(named("List")), &func(vec![named("List")], named("Int")), &Subst::new(), &prog, true, 0).is_none());
    }

    #[test]
    fn substitution_is_simultaneous() {
        let prog = Program::default();
        let u = Type::TypeParam("U".into());
        let pair = Type::Tuple(vec![t(), u.clone()]);
        // T stands for U and U for Int: the U that T became is not substituted again
        let s = Subst::from([("T".to_string(), u.clone()), ("U".to_string(), named("Int"))]);
        assert_eq!(subst_form("(__ft_54, __ft_55)", &pair, &s, &prog), "(__ft_55, i64)");
    }

    #[test]
    fn a_function_lent_to_a_function_is_adapted_the_other_way() {
        let prog = Program::default();
        let inner_have = func(vec![named("Int")], named("Int"));
        let inner_want = func(vec![t()], named("Int"));
        let have = func(vec![inner_have], named("Int"));
        let want = func(vec![inner_want], named("Int"));
        assert_eq!(param_form(&want_param(&want), Mode::Read, &subst(named("Int")), &prog), "&dyn Fn(&i64) -> i64");
        let code = adapter("f", &have, &Subst::new(), &want, &subst(named("Int")), &prog, true, 0).unwrap();
        assert_eq!(code, "{ let __f = f; move |__a0_0: &dyn Fn(&i64) -> i64| -> i64 { __f(&({ let __f1 = __a0_0; move |__a1_0: i64| -> i64 { __f1(&__a1_0) } })) } }");
    }

    fn want_param(t: &Type) -> Type {
        match t {
            Type::Fn { params, .. } => params[0].clone(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn async_callables_and_differing_results_are_not_adapted() {
        let prog = Program::default();
        let mut have = func(vec![t()], named("Int"));
        if let Type::Fn { modifiers, .. } = &mut have {
            modifiers.push("async".into());
        }
        let mut want = func(vec![named("Int")], named("Int"));
        if let Type::Fn { modifiers, .. } = &mut want {
            modifiers.push("async".into());
        }
        assert!(adapter("f", &have, &subst(named("Int")), &want, &Subst::new(), &prog, true, 0).is_none());
        let have = func(vec![t()], named("Int"));
        let want = func(vec![named("Int")], named("String"));
        assert!(adapter("f", &have, &subst(named("Int")), &want, &Subst::new(), &prog, true, 0).is_none());
    }

    fn noalloc(mut t: Type) -> Type {
        if let Type::Fn { modifiers, .. } = &mut t {
            modifiers.push("noalloc".into());
        }
        t
    }

    #[test]
    fn a_noalloc_function_type_forbids_the_adapters_copy_wherever_it_is_made() {
        // X-1323, D-2097: `make[T]() noalloc fn(T) Int` used as `noalloc fn(String) Int`, made in an allocating
        // function: the copy would run inside the callable's calls, so it is refused, and the probe says why
        let prog = Program::default();
        let have = noalloc(func(vec![t()], named("Int")));
        let want = noalloc(func(vec![named("String")], named("Int")));
        let s = subst(named("String"));
        assert!(promises_noalloc(&want) && !promises_noalloc(&func(vec![t()], named("Int"))));
        assert_eq!(adapter("v", &have, &s, &want, &Subst::new(), &prog, true, 0), None);
        assert!(copies_text(&have, &s, &want, &Subst::new(), &prog));
        // without the promise, outside `noalloc`, the copy is made; inside a `noalloc` function it is not
        let plain = func(vec![named("String")], named("Int"));
        let made = adapter("v", &func(vec![t()], named("Int")), &s, &plain, &Subst::new(), &prog, true, 0).unwrap();
        assert!(made.contains("String::from"), "{made}");
        assert_eq!(adapter("v", &func(vec![t()], named("Int")), &s, &plain, &Subst::new(), &prog, false, 0), None);
        assert!(copies_text(&func(vec![t()], named("Int")), &s, &plain, &Subst::new(), &prog));
        // an adapter that copies nothing is made under the promise
        let ints = adapter("v", &noalloc(func(vec![t()], named("Int"))), &subst(named("Int")), &noalloc(func(vec![named("Int")], named("Int"))), &Subst::new(), &prog, true, 0);
        assert_eq!(ints.as_deref(), Some("{ let __f = v; move |__a0_0: i64| -> i64 { __f(&__a0_0) } }"));
        assert!(!copies_text(&func(vec![t()], named("Int")), &subst(named("Int")), &func(vec![named("Int")], named("Int")), &Subst::new(), &prog));
    }

    #[test]
    fn a_nested_adapter_keeps_the_outer_promise() {
        // a function lent to a `noalloc` callable is called inside its calls: its adapter copies nothing either
        let prog = Program::default();
        let have = func(vec![func(vec![named("String")], named("Int"))], named("Int"));
        let want = noalloc(func(vec![func(vec![t()], named("Int"))], named("Int")));
        let s = subst(named("String"));
        assert_eq!(adapter("f", &have, &Subst::new(), &want, &s, &prog, true, 0), None);
        assert!(copies_text(&have, &Subst::new(), &want, &s, &prog));
    }

    #[test]
    fn a_concrete_callback_is_adapted_to_a_generic_slot() {
        let prog = Program::default();
        let have = func(vec![optional(named("Int"))], named("Int"));
        let want = func(vec![optional(t())], named("Int"));
        let code = adapter("f", &have, &Subst::new(), &want, &subst(named("Int")), &prog, true, 0).unwrap();
        assert_eq!(code, "{ let __f = f; move |__a0_0: Option<&i64>| -> i64 { __f(__a0_0.copied()) } }");
    }
}
