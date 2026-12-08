//! v1.0 stream KT's type rules, each table shared with tests/python/typing_rules/test_kt_type_rules.py: a type is
//! written with exactly the type arguments its declaration takes, at every depth (LR 6.10; D-2062, D-2080, X-1319); a
//! function type's result refinement is judged through every type argument (LR 8.4; D-2081, X-1320); a specialisation's
//! forwarded argument is an argument of the base's parameter (LR 11.8; D-2082, X-1320); and each branch of an
//! if-expression without `give` keeps its own unused-value record (LR 5.5; D-2083).
use fortis_testkit::Json;

/// The record codes; where the row names them, each record as `CODE@LINE:COLUMN` in record order, every correction's
/// replacement in record order, and a message fragment (the Python test's `kt_check`).
fn kt_check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "rules.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(want) = expect.get("records").and_then(|r| r.as_arr()) {
        let got: Vec<String> = records.iter().map(|r| format!("{}@{}:{}", r.code, r.line, r.column)).collect();
        let want: Vec<String> = want.iter().map(|x| x.as_str().unwrap().to_string()).collect();
        assert_eq!(got, want, "{records:?}");
    }
    if let Some(want) = expect.get("replacements").and_then(|r| r.as_arr()) {
        let got: Vec<String> = records.iter().filter_map(|r| r.correction.as_ref())
            .flat_map(|c| c.get("edits").and_then(|e| e.as_arr()).cloned().unwrap_or_default())
            .map(|e| e.get("replacement").and_then(|x| x.as_str()).unwrap_or_default().to_string()).collect();
        let want: Vec<String> = want.iter().map(|x| x.as_str().unwrap().to_string()).collect();
        assert_eq!(got, want, "{records:?}");
    }
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
        assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/kt_type_rules.json", kt_check;
    bare_parameter,
    bare_binding,
    bare_type_argument,
    bare_map_value_argument,
    partial_annotation,
    bare_field,
    bare_result,
    bare_in_function_type,
    bare_optional_and_tuple,
    bare_user_generic_declared_later,
    bare_alias,
    decoder_nested_unwritten,
    decoder_nested_map_unwritten,
    receiver_argument_unwritten,
    receiver_left_to_inference,
    receiver_partly_written,
    written_whole_accepted,
    extra_arguments,
    arguments_on_a_plain_type,
    extra_arguments_on_a_receiver,
    fn_result_in_type_argument,
    fn_result_list_argument,
    fn_result_nested_optional_argument,
    fn_result_tuple_argument,
    fn_result_argument_position,
    fn_result_try,
    fn_type_as_type_argument,
    fn_result_narrower_argument_invariant,
    fn_result_same_argument_accepted,
    forwarded_interval_wider,
    forwarded_string_for_int,
    forwarded_optional_for_value,
    forwarded_through_a_chain,
    forwarded_count_wider,
    application_value_for_specialisation_parameter,
    application_interval_for_specialisation_parameter,
    forwarded_callback_wider,
    forwarded_within_accepted,
    forwarded_rest_accepted,
    unapplied_specialisation_not_judged,
    if_without_give_loans,
    if_without_give_values,
    if_without_give_same_type_values
);
