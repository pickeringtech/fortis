//! LR 6.9 (X-1404): which representations may derive `Arithmetic`, and which operands the unit table reads as a
//! literal. The reference checker's tests/python/nominal_identity/test_arithmetic_newtypes.py checks its own copies.
use fortis_syntax::view::{C, N};
use fortis_types::decls::arithmetic_rep;
use fortis_types::typer::expr::{int_literal, number_literal};
use fortis_types::types::{named, named_args, nt, refined, Type};

/// The body of `func f() Int => TEXT` as the operand node the typer meets.
fn with_operand<R>(text: &str, f: impl Fn(Option<C>) -> R) -> R {
    let parsed = fortis_syntax::parse_module(&format!("func f() Int => {text}\n")).unwrap();
    let tree = N::new(&parsed.root, &parsed.toks);
    let e = tree.find("expr").unwrap();
    f(Some(C::N(e)))
}

#[test]
fn numbers_derive() {
    let reps: Vec<Type> = vec![named("Int"), named("Int32"), named("UInt8"), named("Byte"), refined(nt("Int"), Some(0), None, "range"),
        refined(nt("Int16"), Some(-5), Some(5), "range"), named("Decimal"), named("Float"), named("Float32")];
    for t in &reps {
        assert!(arithmetic_rep(Some(t)).is_some(), "{t:?}");
    }
    assert_eq!(arithmetic_rep(Some(&refined(nt("Int32"), Some(1), None, "range"))), Some(nt("Int32")));
}

#[test]
fn other_representations_do_not() {
    let reps: Vec<Type> = vec![named("String"), named("Bool"), named("BigInt"), named("Duration"), named_args("List", vec![named("Int")]),
        fortis_types::types::named_pkg("Pence", vec![], "pkg/money"), fortis_types::types::named_pkg("Int", vec![], "pkg/mine")];
    for t in &reps {
        assert!(arithmetic_rep(Some(t)).is_none(), "{t:?}");
    }
    assert!(arithmetic_rep(None).is_none());
}

#[test]
fn integer_literals() {
    for (text, value) in [("5", 5), ("-5", -5), ("(5)", 5), ("((-7))", -7), ("0x10", 16), ("1_000", 1000)] {
        assert_eq!(with_operand(text, int_literal), Some(value), "{text}");
    }
    for text in ["a", "5 + 1", "(1) + (2)", "2d", "2.0", "-a", "f(5)", "Pence(5)"] {
        assert_eq!(with_operand(text, int_literal), None, "{text}");
    }
    assert_eq!(int_literal(None), None);
}

#[test]
fn a_literal_of_the_representation_kind() {
    let yes = |text: &str, base: &str| with_operand(text, |c| number_literal(c, base));
    assert!(yes("2d", "Decimal"));
    assert!(yes("(-1.5d)", "Decimal"));
    assert!(yes("2.0", "Float"));
    assert!(yes("2.0f32", "Float32"));
    assert!(!yes("2.0", "Float32"));
    assert!(!yes("2.0f32", "Float"));
    assert!(!yes("2", "Decimal"));
    assert!(!yes("2d", "Float"));
    assert!(!yes("x", "Decimal"));
}
