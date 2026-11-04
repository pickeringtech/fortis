#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::model::*;
use fortis_types::types::{optional, int};

#[test]
fn nested_assignment_injects_exactly_one_layer() {
    let p = fixture::build("func value(x: Int?) (Int?)? { return x }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("return") };
    let ExprKind::Present(inner) = &e.kind else { panic!("present") };
    assert_eq!(inner.ty, optional(int()));
    assert_eq!(e.ty, optional(optional(int())));
}

#[test]
fn depth_ignores_loans_and_counts_every_optional() {
    fortis_testkit::forall(|rng| rng.between(0, 64), 200, Some(800), |n| {
        let mut ty = int();
        for _ in 0..*n { ty = optional(ty); }
        assert_eq!(fortis_mir::build::optional_depth(&ty), *n as usize);
    });
}

#[test]
fn branch_exit_injects_a_generic_payload() {
    let p = fixture::build("func value[T](x: owned T, ok: Bool) T? { return if ok { give move x } else { give null } }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("return") };
    let ExprKind::If { then, .. } = &e.kind else { panic!("if") };
    let StmtKind::Give(given) = &then.stmts[0].kind else { panic!("give") };
    assert!(matches!(given.kind, ExprKind::Present(_)));
}

#[test]
fn optional_coalesce_injects_the_fallback() {
    let p = fixture::build("func value(xs: List[Int?]) Int? { let v = xs.get(0)\n return copy v ?? 0 }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[1].kind else { panic!("return") };
    let ExprKind::Coalesce(_, fallback) = &e.kind else { panic!("coalesce") };
    assert!(matches!(fallback.kind, ExprKind::Present(_)));
}

#[test]
fn explicit_present_keeps_context_on_its_payload() {
    for source in [
        "func value() ((Int?)?)? { return present(null) }",
        "func value(x: Int?) ((Int?)?)? { return present(x) }",
    ] {
        let p = fixture::build(source);
        let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
        let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("return") };
        let ExprKind::Present(inner) = &e.kind else { panic!("present") };
        assert_eq!(e.ty, optional(optional(optional(int()))));
        if source.contains("null") {
            assert!(matches!(inner.kind, ExprKind::Const(Const::Null)), "{e:?}");
        } else {
            assert!(matches!(inner.kind, ExprKind::Present(_)), "{e:?}");
        }
    }
}

/// An inferred `Never?` payload under any number of optional layers widens by its uninhabited payload: a
/// deeper expected optional never adds a present layer around it (X-824; D-887).
#[test]
fn never_bottom_widening_adds_no_present_layer() {
    for source in [
        "func value(x: Int?) (Int?)? { return x.map(fn(n) => null) }",
        "func value(x: (Int?)?) ((Int?)?)? { return x.map(fn(n) => null) }",
        "func value(x: ((Int?)?)?) ((Int?)?)? { return x.map(fn(n) => null) }",
        "func value(x: ((Int?)?)?) (((Int?)?)?)? { return x.map(fn(n) => null) }",
    ] {
        let p = fixture::build(source);
        let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
        let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("return") };
        assert!(!matches!(e.kind, ExprKind::Present(_)), "{source}: {e:?}");
    }
}

#[test]
fn never_bottom_recognises_never_under_every_layer() {
    use fortis_types::types::never;
    fortis_testkit::forall(|rng| rng.between(0, 32), 100, Some(887), |n| {
        let (mut bottom, mut inhabited) = (never(), int());
        for _ in 0..*n { bottom = optional(bottom); inhabited = optional(inhabited); }
        assert!(fortis_mir::build::never_bottom(&bottom));
        assert!(!fortis_mir::build::never_bottom(&inhabited));
    });
}

/// D-921: the expected result fixes a generic call's type argument before its arguments (6.10), so `deep[T](x: T?)`
/// stored in a `((Int?)?)?` takes `T = Int?` and its `Int?` argument is injected into `(Int?)?`; a shallower
/// expectation (`(Int?)?`) fixes `T = Int` and injects nothing. The call keeps the type the checker gave it.
#[test]
fn a_generic_call_takes_the_type_argument_its_expected_result_fixes() {
    for (want, injected) in [("((Int?)?)?", true), ("(Int?)?", false)] {
        let source = format!("func deep[T](x: owned T?) (T?)? => present(move x)\nfunc value(n: Int?) {want} {{ let v: {want} = deep(n)\n return v }}");
        let p = fixture::build(&source);
        let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
        let StmtKind::Let { init, .. } = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("let") };
        let ExprKind::Call { args, .. } = &init.kind else { panic!("{init:?}") };
        assert_eq!(matches!(args[0].value.kind, ExprKind::Present(_)), injected, "{want}: {:?}", args[0].value);
        assert_eq!(fortis_mir::build::optional_depth(&init.ty), fortis_mir::build::optional_depth(&args[0].value.ty) + 1, "{want}");
    }
}

/// D-947: the expected result fixes the type argument of a generic associated function and of a generic method as it
/// does a free function's (6.10), so `Util.deep[T](x: T?)` and `m.deep[T](x: T?)` stored in a `((Int?)?)?` inject
/// their `Int?` argument into `(Int?)?`; a shallower expectation injects nothing.
#[test]
fn a_generic_member_takes_the_type_argument_its_expected_result_fixes() {
    for (want, injected) in [("((Int?)?)?", true), ("(Int?)?", false)] {
        for call in ["Util.deep(n)", "Util(k: 0).deepM(n)"] {
            let source = format!("class Util {{\n k: Int\n func deep[T](x: owned T?) (T?)? => present(move x)\n func deepM[T](self, x: owned T?) (T?)? => present(move x)\n}}\nfunc value(n: Int?) {want} {{ let v: {want} = {call}\n return v }}");
            let p = fixture::build(&source);
            let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
            let StmtKind::Let { init, .. } = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("let") };
            let ExprKind::Call { args, .. } = &init.kind else { panic!("{init:?}") };
            let arg = args.iter().find(|a| a.param == "x").unwrap();
            assert_eq!(matches!(arg.value.kind, ExprKind::Present(_)), injected, "{want} {call}: {:?}", arg.value);
        }
    }
}
