//! v0.8 review round 2, runtime (stream R9): the VM against the fixtures that pin each rule on every backend.
//! 6.10 (D-1686, D-1689: the `Decimal` codecs), 10.8 (D-1687: `-` on the minimum `Duration`), 6.10 (D-1881: `Decimal`'s
//! `compare` and `equals`), 6.9 (D-1882: a `VariantMap` of functions), 11.4 (D-1883: an optional aspect argument) and
//! 7.9 (D-1884: an outcome temporary lent to a read parameter). The fixtures that use library classes with bodies
//! (`SortedSet`, `Deque`: exec_v08r9_decimal_exact.ft, exec_v08r9_variant_map_drop_order.ft) run in the corpus.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_runtime::Decimal;

const CASES: &[(&str, &str)] = &[
    ("decimal_binary_codec", include_str!("../../../../conformance/programs/exec_v08r9_decimal_binary_codec.ft")),
    ("decimal_text_codec", include_str!("../../../../conformance/programs/exec_v08r9_decimal_text_codec.ft")),
    ("duration_negate_defect", include_str!("../../../../conformance/programs/exec_v08r9_duration_negate_defect.ft")),
    ("decimal_compare_direct", include_str!("../../../../conformance/programs/exec_v08r9_decimal_compare_direct.ft")),
    ("variant_map_functions", include_str!("../../../../conformance/programs/exec_v08r9_variant_map_functions.ft")),
    ("optional_aspect_argument", include_str!("../../../../conformance/programs/exec_v08r9_optional_aspect_argument.ft")),
    ("outcome_temporary_arguments", include_str!("../../../../conformance/programs/exec_v08r9_outcome_temporary_arguments.ft")),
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

/// 6.5 (D-1685): the runtime's `Decimal` is exact at 29 digits, which the interpreter now matches: two coefficients
/// that agree in their first 28 digits are two values, and rounding the largest to scale 0 keeps it.
#[test]
fn lr6_5_twenty_nine_digits_are_exact() {
    let d = |s: &str| Decimal::parse(s).unwrap();
    assert!(d("79228162514264337593543950330") < d("79228162514264337593543950331"));
    assert!(d("79228162514264337593543950330") != d("79228162514264337593543950331"));
    let max = d("79228162514264337593543950335");
    assert_eq!(max.round(0, fortis_runtime::Rounding::HalfEven).unwrap().to_string(), "79228162514264337593543950335");
    assert_eq!(Decimal::from_float(1.0e308, 0, fortis_runtime::Rounding::HalfEven), Err(fortis_runtime::DecError::Overflow));
}
