//! X-780..786: identity-resolved reading rewrites and conservative retention.
use fortis_testkit::Json;

#[test]
fn inferred_string_arguments_keep_their_owning_type() {
    for source in [
        "func f() { let xs = List.of(\"a\" as String, \"b\" as String)\n discard xs }\n",
        "pure func pick[T](a: T, b: T) T where T implements Comparable, T implements Copyable { return copy a }\nfunc f() { discard pick(\"a\" as String, \"b\" as String) }\n",
        "func f() { let xs = List.of(\"a\" as String, \"b\" as String)\n discard xs.first() }\n",
    ] {
        let formatted = fortis_fmt::format_migrating(source, "unit.ft").unwrap().0;
        assert!(formatted.contains("as String"), "an inferred generic needs its owning anchor: {formatted}");
        assert_eq!(fortis_fmt::format_migrating(&formatted, "unit.ft").unwrap().0, formatted);
    }
}
fn check(data: &Json, expected: &Json) {
    let src = data.as_str().unwrap();
    let parsed = fortis_syntax::parse_module(src).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "unit.ft");
    assert!(records.is_empty(), "{src}: {records:?}");
    let migrate = expected.get("migrate").and_then(Json::as_bool).unwrap_or(true);
    let format = |text: &str| fortis_fmt::format_migrating_options_in(text, fortis_types::check::Unit::Alone("unit.ft"), migrate).unwrap().0;
    let actual = format(src);
    assert_eq!(actual, expected.get("text").unwrap().as_str().unwrap());
    assert_eq!(format(&actual), actual);
}
fortis_testkit::case_tests!("formatting/reading.json", check;
    literal_return,
    literal_optional,
    literal_untyped_kept,
    literal_view_kept,
    variant_right,
    variant_left,
    optional_scalar,
    optional_owned,
    parse_refined,
    parse_two_steps,
    numeric_refined_kept,
    shift_left,
    shift_right,
    literal_shadow_kept,
    parse_literal,
    lambda_claims,
    lambda_contract,
    parse_used_binding_kept,
    optional_copy_kept,
    optional_comment_kept,
    shift_shadow_kept,
    literal_return_no_migrate,
    optional_scalar_no_migrate,
    parse_refined_no_migrate,
    parse_two_steps_no_migrate,
    optional_binary_operand,
    optional_boolean_operand,
    optional_nested_failure,
    parse_binary_operand,
    parse_coalesce_operand,
    parse_two_steps_coalesce,
    shift_nested_sum,
    shift_nested_product,
    shift_left_associative,
    shift_right_associative,
    sum_nested_product,
    literal_nested_argument,
    variant_nested_comparison,
    operator_form_keeps_string_operand
);
