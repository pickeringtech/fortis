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
    return_closure_holding_a_loan_refused,
    // a `let mut` view assigned a view holds its loan for the rest of its block (D-3070)
    view_assigned_from_a_parameter,
    view_assigned_twice,
    view_assigned_in_a_loop,
    view_assigned_from_a_local_of_its_block,
    view_assigned_from_a_deeper_local_refused,
    view_assigned_from_a_local_returned_refused,
    view_assigned_owner_moved_refused,
    view_assigned_from_a_second_parameter_refused,
    // a view holds every loan any path gave it: after a join, from each branch that gives it one, and through a view
    // drawn from it (D-3100)
    view_assigned_in_both_branches,
    view_assigned_second_parameter_in_the_first_branch_refused,
    view_assigned_local_in_the_first_branch_refused,
    view_assigned_in_an_else_if_chain,
    view_assigned_second_parameter_in_an_else_if_refused,
    view_assigned_in_match_arms,
    view_assigned_local_in_a_match_arm_refused,
    view_assigned_before_and_in_a_loop,
    view_assigned_second_parameter_before_a_loop_refused,
    view_given_by_both_branches,
    view_given_second_parameter_by_the_second_branch_refused,
    view_early_return_of_the_origin_accepted,
    view_drawn_from_a_view_of_the_origin,
    view_drawn_from_a_view_of_a_local_refused,
    view_drawn_from_a_view_of_a_local_returned_refused
);
