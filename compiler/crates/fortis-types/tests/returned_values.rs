//! A call's loan of a trivial value is returned as that value (LR 7.6; D-1647), the table shared with
//! tests/python/typing_rules/test_returned_values.py. Each accepted form stands beside the neighbours that stay refused, with
//! their codes.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "returned_values.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/returned_values.json", check;
    return_trivial_loan_of_a_parameter,
    return_trivial_loan_of_a_local,
    return_trivial_loan_expression_body,
    return_trivial_loan_of_a_lambda,
    return_trivial_loan_optional_result,
    return_trivial_loan_in_a_branch,
    return_trivial_loan_of_a_variant_map,
    return_text_loan_refused,
    return_view_without_origin_refused,
    return_type_parameter_loan_refused,
    return_trivial_loan_from_a_second_origin_refused,
    return_trivial_loan_of_a_local_as_a_loan_refused,
    return_marked_place_refused,
    return_closure_holding_a_loan_refused
);
