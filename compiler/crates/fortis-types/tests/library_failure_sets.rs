//! The standard library's closed failure sets (LR 8.1, 4.8, 10.5; D-58.10, X-1401), each row shared with
//! tests/python/effect_analysis/test_library_failure_sets.py: a core operation lists the kinds it raises with `fails`,
//! so a caller's inferred set is closed, a bound that covers it is accepted and one that leaves a kind out is E-EFF-060
//! naming it, a `match` names every kind without a catch-all, a catch-all and an arm outside the set stay accepted, and
//! a decoder, a method that runs a `try` callback and `Outcome.collect` stay open.
use fortis_testkit::Json;

/// The record codes, a message fragment where the row names one, and each named function's inferred failure set
/// (the Python test's `check`, effect_analysis/test_failure_sets.py).
fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let (records, summaries) = fortis_types::check::check_parsed_with(&parsed, "effects.ft", |t| t.summaries.clone());
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
        assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
    if let Some(Json::Obj(rows)) = expect.get("failures") {
        for (label, want) in rows {
            let fs = &summaries[label].failures;
            let actual = Json::obj([("identities", Json::Arr(fs.identities.iter().map(Json::str).collect())), ("open", Json::Bool(fs.open))]);
            assert_eq!(&actual, want, "{label}");
        }
    }
}

fortis_testkit::case_tests!("effects/library_failure_sets.json", check;
    checked_add_is_closed,
    checked_div_lists_two_kinds,
    checked_rem_never_overflows,
    unsigned_div_never_overflows,
    sized_shift_lists_range_and_overflow,
    integer_functions_are_closed,
    decimal_round_is_closed,
    decimal_rem_lists_zero,
    text_scalar_is_closed,
    list_at_is_closed,
    fixed_push_is_closed,
    duration_add_is_closed,
    sum_of_is_closed,
    host_read_text_lists_its_adapter_kinds,
    host_elapsed_lists_a_prelude_kind,
    money_add_lists_mismatch_and_overflow,
    a_bound_states_the_set,
    a_larger_bound_is_permitted,
    a_bound_missing_a_kind_names_it,
    a_match_names_every_kind,
    a_match_missing_a_kind_names_it,
    a_catch_all_over_a_closed_set_stays,
    an_arm_outside_the_set_stays,
    a_mutable_function_value_keeps_the_open_rest,
    a_decoder_stays_open,
    a_try_callback_method_stays_open,
    outcome_collect_stays_open,
    map_add_is_closed,
    an_operator_is_its_checked_operation,
    an_unsigned_operator_never_overflows_dividing,
    a_region_joins_its_operators,
    a_shift_operator_lists_range_and_overflow,
    a_decimal_operator_is_closed,
    an_operator_bound_states_the_set,
    a_catch_over_an_operator_names_every_kind,
    a_text_conversion_is_closed,
    a_refined_text_conversion_adds_the_refinement,
    a_narrowing_is_closed,
    a_decimal_to_an_integer_is_closed,
    an_inexact_float_is_closed,
    a_refinement_is_closed,
    validate_spells_the_refinement,
    a_newtype_is_closed,
    a_derived_enum_from_text_is_closed,
    a_parser_states_the_library_kinds,
    a_declared_conversion_stays_open,
    an_aggregate_is_its_kind,
    a_conversion_bound_missing_a_kind_names_it
);
