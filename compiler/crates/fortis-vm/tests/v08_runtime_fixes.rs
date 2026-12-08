//! v0.8 review round 1, runtime (stream R8): the VM against the fixtures that pin each rule on every backend, and
//! the rules themselves. 6.10 (D-1670, D-1672), 7.9 (D-1671, D-1681, D-1682, D-1683), 6.5 (D-1680), 10.8 (D-1684).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::model::{BinOp, Program};
use fortis_vm::{machine::Vm, sync::Rc, value::{freeze, Value}};
use fortis_runtime::Decimal;

/// The fixtures that use no library code with a body (`SortedSet` and `Deque` are Fortis classes, which this unit
/// fixture does not build); exec_v08r8_comparable_order.ft and exec_v08r8_removed_value_cleanup.ft run in the corpus.
const CASES: &[(&str, &str)] = &[
    ("decimal_keys", include_str!("../../../../conformance/programs/exec_v08r8_decimal_keys.ft")),
    ("decimal_round_overflow", include_str!("../../../../conformance/programs/exec_v08r8_decimal_round_overflow.ft")),
    ("duration_unit_defect", include_str!("../../../../conformance/programs/exec_v08r8_duration_unit_defect.ft")),
    ("mutex_guard_order", include_str!("../../../../conformance/programs/exec_v08r8_mutex_guard_order.ft")),
    ("rejected_value_order", include_str!("../../../../conformance/programs/exec_v08r8_rejected_value_order.ft")),
];

#[test]
fn the_fixtures_print_what_they_pin() {
    let mut wrong = vec![];
    for (name, source) in CASES {
        let program = fixture::build(source);
        let out = fortis_vm::run_main(&program, "unit.ft", &[], &Default::default());
        let want = source.lines().find_map(|s| s.strip_prefix("// execute: ")).unwrap();
        if out.text != want || out.exit_code != if want.contains("defect:") { fortis_runtime::failure::EXIT_DEFECT } else { 0 } {
            wrong.push(format!("{name}: {} {}", out.exit_code, out.text));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn dec(neg: bool, coeff: u128, scale: u32) -> Value {
    Value::Dec(Decimal::new(neg, coeff, scale).unwrap())
}

#[test]
fn lr6_10_a_decimal_key_is_its_value() {
    for extra in 0..6u32 {
        for (neg, coeff, scale) in [(false, 15u128, 1u32), (true, 7, 0), (false, 0, 0), (true, 0, 2)] {
            let a = freeze(&dec(neg, coeff, scale)).unwrap();
            let b = freeze(&dec(neg, coeff * 10u128.pow(extra), scale + extra)).unwrap();
            assert_eq!(a, b, "{neg} {coeff} {scale} +{extra}");
        }
    }
    assert_eq!(freeze(&dec(true, 0, 3)).unwrap(), freeze(&dec(false, 0, 0)).unwrap());
    assert_ne!(freeze(&dec(false, 15, 1)).unwrap(), freeze(&dec(false, 15, 2)).unwrap());
    let nested = |s| Value::Tuple(Rc::new(vec![dec(false, 1, s), Value::str("x")].into()));
    assert_eq!(freeze(&nested(0)).unwrap(), freeze(&Value::Tuple(Rc::new(vec![dec(false, 1000, 3), Value::str("x")].into()))).unwrap());
}

#[test]
fn lr6_10_operators_agree_with_compare_for_every_builtin() {
    let prog = Program::default();
    let mut vm = Vm::new(&prog, "unit");
    let scalar = |c: char| Value::Scalar(Rc::from(c.to_string().as_str()));
    let pairs = vec![
        (Value::Bool(false), Value::Bool(true)),
        (Value::Bool(true), Value::Bool(true)),
        (scalar('e'), scalar('\u{e9}')),
        (scalar('\u{1F600}'), scalar('\u{FFFD}')),
        (Value::Int(-3), Value::Int(2)),
        (Value::str("A"), Value::str("\u{e9}")),
        (dec(false, 10, 1), dec(false, 1, 0)),
        (Value::Dur(5), Value::Dur(-5)),
    ];
    for (a, b) in pairs {
        for (x, y) in [(a.clone(), b.clone()), (b.clone(), a.clone())] {
            let c = vm.compare(&x, &y).unwrap();
            let got: Vec<bool> = [BinOp::Lt, BinOp::Le, BinOp::Gt, BinOp::Ge]
                .into_iter()
                .map(|op| matches!(vm.binary(op, x.clone(), y.clone()).unwrap(), Value::Bool(true)))
                .collect();
            assert_eq!(got, vec![c.is_lt(), c.is_le(), c.is_gt(), c.is_ge()], "{x:?} {y:?}");
        }
    }
    let nan = Value::Float(f64::NAN);
    assert!(matches!(vm.binary(BinOp::Lt, nan.clone(), Value::Float(1.0)).unwrap(), Value::Bool(false)));
    assert!(matches!(vm.binary(BinOp::Ge, nan, Value::Float(1.0)).unwrap(), Value::Bool(false)));
}
