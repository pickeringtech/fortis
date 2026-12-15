use super::*;
use fortis_types::types::{named, named_args};

fn closure(region: &str, dynamic: bool) -> Type {
    Type::Fn { deferred: Default::default(), failures: None,
        params: vec![], ret: Box::new(named("Int")), kind: "fn".into(), modifiers: vec![],
        origin: region.into(), dynamic, identity: String::new(), param_modes: vec![], capture_origins: vec![],
    }
}

#[test]
fn returned_closure_holders_keep_a_concrete_environment() {
    let prog = Program::default();
    let f = closure("", false);
    let cases = [
        (named_args("List", vec![f.clone()]), "Vec<impl Fn() -> i64>"),
        (named_args("Outcome", vec![f.clone()]), "rt::Outcome<impl Fn() -> i64>"),
        (Type::Optional(Box::new(f.clone())), "Option<impl Fn() -> i64>"),
        (Type::Tuple(vec![f, named("Int")]), "(impl Fn() -> i64, i64)"),
    ];
    for (ty, expected) in cases {
        assert_eq!(result_ty(&ty, &prog), expected);
    }
}

#[test]
fn explicit_dynamic_holder_still_uses_a_box() {
    assert_eq!(result_ty(&named_args("List", vec![closure("", true)]), &Program::default()),
               "Vec<::std::boxed::Box<dyn Fn() -> i64>>");
}

fn forwarding(region: &str) -> Function {
    let f = closure(region, false);
    Function {
        name: "main::function lend".into(), label: "function lend".into(), module: "main".into(),
        body_module: None, source: vec![], line: 1, modifiers: vec![], body: None, effects: Effects::default(),
        observe: None, closure: None, bounds: vec![], ret: f.clone(),
        params: vec![Param { local: 0, name: "s".into(), mode: Mode::Read, default: None },
                     Param { local: 1, name: "f".into(), mode: Mode::Owned, default: None }],
        locals: vec![LocalDecl { name: "s".into(), ty: named("String"), mutable: false, kind: LocalKind::Param, boxed: false },
                     LocalDecl { name: "f".into(), ty: f, mutable: false, kind: LocalKind::Param, boxed: false }],
    }
}

#[test]
fn owned_callback_outlives_the_returned_region() {
    assert_eq!(signature(&Program::default(), &forwarding("s"), "lend", false, false),
               "fn lend<'s>(s: &'s str, f: impl Fn() -> i64 + 's) -> impl Fn() -> i64 + 's");
}

#[test]
fn static_callback_uses_the_rust_static_lifetime() {
    assert!(signature(&Program::default(), &forwarding("static"), "lend", false, false)
        .contains("f: impl Fn() -> i64 + 'static"));
}

#[test]
fn callable_outcome_is_part_of_every_signature() {
    let prog = Program::default();
    for asynchronous in [false, true] {
        for kind in ["fn", "fn mut", "fn once"] {
            let mut f = closure("", false);
            if let Type::Fn { modifiers, kind: k, .. } = &mut f {
                *k = kind.into();
                modifiers.push("try".into());
                if asynchronous { modifiers.push("async".into()); }
            }
            for mode in [Mode::Read, Mode::Owned, Mode::Editable] {
                assert!(param_ty(&f, mode, &prog).contains("rt::Outcome<i64>"), "{f:?}");
            }
            assert!(result_ty(&f, &prog).contains("rt::Outcome<i64>"));
            if !asynchronous && kind == "fn" {
                assert_eq!(fn_pointer_ty(&f, &prog).unwrap(), "fn() -> rt::Outcome<i64>");
            }
        }
    }
}

#[test]
fn record_instantiation_and_permutation_preserve_field_types() {
    use fortis_testkit::{forall, Rng};
    forall(|rng: &mut Rng| (rng.between(0, 20), rng.between(0, 20)), 200, Some(790), |&(a, b)| {
        let prog = Program::default();
        let left = vec![(format!("field_{a}"), named("Int")), (format!("other_{b}"), named("Bool"))];
        let mut right = left.clone();
        right.reverse();
        assert_eq!(rust_ty(&Type::Record(left.clone()), &prog), rust_ty(&Type::Record(right), &prog));
        let mut optional = left.clone();
        optional[0].1 = Type::Optional(Box::new(optional[0].1.clone()));
        assert_ne!(record_name(&left), record_name(&optional));
        assert_ne!(rust_ty(&Type::Record(left), &prog), rust_ty(&Type::Record(optional), &prog));
    });
}

#[test]
fn nested_callable_results_keep_the_established_boxed_boundary() {
    let prog = Program::default();
    let inner = closure("", false);
    let mut outer = inner.clone();
    if let Type::Fn { ret, .. } = &mut outer { *ret = Box::new(inner); }
    assert_eq!(param_ty(&outer, Mode::Owned, &prog),
        "impl Fn() -> ::std::boxed::Box<dyn Fn() -> i64>");
}

#[test]
fn interface_callable_arguments_are_nameable_types() {
    let prog = Program::default();
    assert_eq!(trait_args(&prog, "Shaped", &[closure("", false)]),
        vec!["::std::boxed::Box<dyn Fn() -> i64>"]);
}

#[test]
fn record_representation_ignores_static_callable_identity() {
    use fortis_testkit::{forall, Rng};
    forall(|rng: &mut Rng| (rng.between(0, 200), rng.between(0, 200)), 100, Some(811), |&(a, b)| {
        let mut left = closure("", false);
        let mut right = left.clone();
        if let Type::Fn { identity, .. } = &mut left { *identity = format!("main:{a}:1"); }
        if let Type::Fn { identity, .. } = &mut right { *identity = format!("main:{b}:2"); }
        let fields = |f| vec![("work".into(), f)];
        assert_eq!(record_name(&fields(left.clone())), record_name(&fields(right.clone())));
        if let Type::Fn { kind, .. } = &mut right { *kind = "fn mut".into(); }
        assert_ne!(record_name(&fields(left)), record_name(&fields(right)));
    });
}

fn class(name: &str, fields: Vec<(&str, Type)>) -> TypeDef {
    TypeDef {
        name: name.into(), module: "main".into(),
        kind: TypeKind::Class { fields: fields.into_iter().map(|(n, ty)| FieldDef { name: n.into(), ty, exported: false, default: None }).collect() },
        type_params: vec![], bounds: vec![], trivial: false, copyable: false, copyable_at_arguments: false,
        implements: vec![], derives: vec![], mixins: vec![], lifetimes: vec![],
        cleanup: None, methods: vec![], iface_args: vec![], requires: vec![], sigs: vec![],
    }
}

/// `Keeper { f: fn() Int }`, `Outer { k: Keeper, tag: Int }`, `Deep { o: Outer, g: fn() Int }`,
/// `Hook { f: dynamic fn() Int }`, `Holder { a: Hook }` (D-988, D-994)
fn holders() -> Program {
    let mut prog = Program::default();
    prog.types = vec![
        class("Keeper", vec![("f", closure("", false))]),
        class("Outer", vec![("k", named("Keeper")), ("tag", named("Int"))]),
        class("Deep", vec![("o", named("Outer")), ("g", closure("", false))]),
        class("Hook", vec![("f", closure("", true))]),
        class("Holder", vec![("a", named("Hook"))]),
    ];
    prog
}

#[test]
fn a_class_holding_a_closure_holder_is_generic_over_the_closure() {
    let prog = holders();
    let slots = |n: &str| callable_slots(prog.type_def(n).unwrap(), &prog).len();
    assert_eq!([slots("Keeper"), slots("Outer"), slots("Deep"), slots("Hook"), slots("Holder")], [1, 1, 2, 0, 0]);
    assert_eq!(rust_ty(&named("Outer"), &prog), format!("{}<impl Fn() -> i64>", ident("Outer")));
    assert_eq!(rust_ty(&named("Deep"), &prog), format!("{}<impl Fn() -> i64, impl Fn() -> i64>", ident("Deep")));
    let outer = type_decl(&prog, prog.type_def("Outer").unwrap());
    // the field names the holder's own parameter, never `impl Fn` (rustc E0562)
    assert!(outer.contains(&format!("pub k: {}<__Callable0>", ident("Keeper"))), "{outer}");
    assert!(!outer.contains("impl Fn"), "{outer}");
    let deep = type_decl(&prog, prog.type_def("Deep").unwrap());
    assert!(deep.contains(&format!("pub o: {}<__Callable0>", ident("Outer"))), "{deep}");
    assert!(deep.contains("pub g: __Callable1"), "{deep}");
    assert!(deep.contains(&format!("impl<__Callable0: Fn() -> i64, __Callable1: Fn() -> i64> rt::Show for {}<__Callable0, __Callable1>", ident("Deep"))), "{deep}");
}

#[test]
fn a_class_with_a_function_field_shows_the_function_as_fn() {
    let prog = holders();
    let hook = type_decl(&prog, prog.type_def("Hook").unwrap());
    assert!(hook.contains(&format!("rt::Show for {} {{", ident("Hook"))), "{hook}");
    assert!(hook.contains("format!(\"f: {}\", \"<fn>\")"), "{hook}");
    let keeper = type_decl(&prog, prog.type_def("Keeper").unwrap());
    // the hidden parameter keeps its `Fn` bound: a closure is not `rt::Show`
    assert!(keeper.contains(&format!("impl<__Callable0: Fn() -> i64> rt::Show for {}<__Callable0>", ident("Keeper"))), "{keeper}");
    let holder = type_decl(&prog, prog.type_def("Holder").unwrap());
    assert!(holder.contains("rt::Show::show(&self.a)"), "{holder}");
}

#[test]
fn slots_of_classes_that_reach_each_other_are_finite() {
    let mut prog = Program::default();
    prog.types = vec![
        class("A", vec![("b", named("B")), ("f", closure("", false))]),
        class("B", vec![("a", named("A"))]),
    ];
    assert_eq!(callable_slots(prog.type_def("A").unwrap(), &prog).len(), 1);
    assert_eq!(callable_slots(prog.type_def("B").unwrap(), &prog).len(), 1);
}

#[test]
fn functions_inside_a_field_show_without_a_show_of_their_own() {
    let f = closure("", true);
    // D-1047: an optional function, a list of them, and one inside a tuple
    assert_eq!(shown_functions(&f, "self.f").as_deref(), Some("\"<fn>\""));
    assert_eq!(shown_functions(&Type::Optional(Box::new(f.clone())), "self.f").as_deref(),
               Some("(if self.f.is_some() { \"<fn>\" } else { \"null\" })"));
    assert!(shown_functions(&named_args("List", vec![f.clone()]), "self.all").unwrap().contains("self.all.iter().map(|_| \"<fn>\")"));
    assert_eq!(shown_functions(&Type::Tuple(vec![named("Int"), f]), "self.t").as_deref(), Some("\"<fn>\""));
    // a type that holds no function shows as it always has
    assert!(shown_functions(&named_args("List", vec![named("Int")]), "self.xs").is_none());
    assert!(shown_functions(&named("Keeper"), "self.k").is_none());
}

#[test]
fn an_owned_callable_boxed_into_a_dynamic_value_outlives_the_call() {
    // `func keep(f: owned fn() Int) dynamic fn() Int => f`, the conversion boxing `f` (D-1047)
    let f = closure("", false);
    let mut boxed = f.clone();
    if let Type::Fn { dynamic, .. } = &mut boxed { *dynamic = true; }
    let take = Expr::new(ExprKind::Place(Place::local(0), Use::Move), f.clone(), 1);
    let to_dyn = Expr::new(ExprKind::ToDynamic { iface: String::new(), value: Box::new(take), borrowed: false }, boxed.clone(), 1);
    let mut keep = forwarding("");
    keep.params = vec![Param { local: 0, name: "f".into(), mode: Mode::Owned, default: None }];
    keep.locals = vec![LocalDecl { name: "f".into(), ty: f, mutable: false, kind: LocalKind::Param, boxed: false }];
    keep.ret = boxed;
    keep.body = Some(Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(to_dyn)))], ..Default::default() });
    assert!(signature(&Program::default(), &keep, "keep", false, false).contains("f: impl Fn() -> i64 + 'static"));
    keep.body = None;
    assert!(!signature(&Program::default(), &keep, "keep", false, false).contains("'static"));
}

fn func_of(params: Vec<Type>, kind: &str) -> Type {
    Type::Fn { deferred: Default::default(), failures: None, param_modes: params.iter().map(|_| "read".to_string()).collect(), params,
        ret: Box::new(named("Int")), kind: kind.into(), modifiers: vec![], origin: String::new(), dynamic: false, identity: String::new(), capture_origins: vec![] }
}

/// X-1254: a function lent to a function is a lent trait object, never a nested `impl Fn` (D-1490); a lent `dynamic I`
/// is `&dyn I` (D-1488); an owned one keeps its form.
#[test]
fn a_callable_parameter_of_a_function_type_is_a_lent_trait_object() {
    let prog = Program::default();
    let inner = func_of(vec![named("Int")], "fn");
    assert_eq!(param_ty_in_fn(&inner, Mode::Read, &prog), "&dyn Fn(i64) -> i64");
    assert_eq!(param_ty_in_fn(&func_of(vec![named("Int")], "fn mut"), Mode::Read, &prog), "&mut dyn FnMut(i64) -> i64");
    assert_eq!(param_ty_in_fn(&inner, Mode::Editable, &prog), "&mut dyn Fn(i64) -> i64");
    assert!(param_ty_in_fn(&inner, Mode::Owned, &prog).starts_with("impl Fn"));
    assert_eq!(param_ty(&func_of(vec![inner], "fn"), Mode::Owned, &prog), "impl Fn(&dyn Fn(i64) -> i64) -> i64");
    let dynamic = Type::Dynamic(match named_args("Shape", vec![]) { Type::Named(n) => n, _ => unreachable!() });
    assert_eq!(param_ty_in_fn(&dynamic, Mode::Read, &prog), "&dyn __ft_5368617065");
}
