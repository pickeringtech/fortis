//! v0.3 stream K, the `dynamic` and linearity design pass (X-889 DQ1 to DQ7, X-894; D-996, D-1004 to D-1009): one
//! rule for `dynamic I` in every position, judged by both checkers with exactly the records listed.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "v03.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/v03_dynamic.json", check;
    d1004_downcast_return,
    d1004_downcast_list,
    d1004_downcast_tuple,
    d1004_downcast_callable,
    d1004_downcast_binding,
    d1005_tuple,
    d1005_record,
    d1005_optional,
    d1005_dynamic_in_argument,
    d1005_upcast_at_top,
    d1005_class_converts,
    dq2_dynamic_first,
    dq2_class_first,
    dq2_match,
    dq2_upcast,
    dq2_unrelated,
    dq2_list_of_class_first,
    dq2_list_of_unrelated,
    dq2_coalesce_dynamic_left,
    dq3_class_constant,
    dq3_upcast_constant,
    dq3_unrelated_constant,
    dq4_linear_moved_to_read,
    dq4_linear_moved_to_dynamic_read,
    dq4_plain_moved_to_read,
    dq4_linear_lent_unchanged,
    dq5_lent_tuple_element,
    dq5_lent_optional_inside,
    dq5_fresh_tuple,
    dq5_lent_top_level,
    dq5_lent_injected,
    d1007_filled_dynamic,
    d1007_filled_record,
    dq6_requires_shareable_crosses,
    dq6_through_a_requirement,
    dq6_plain_interface_stays,
    dq1_read_as,
    dq1_move_fields,
    dq1_move_as,
    dq1_unrelated,
    dq1_fields_read,
    dq1_fields_and_as,
    dq1_field_literal,
    dq1_not_exhaustive,
    d1135_free_field_interface,
    d1135_free_param_interface,
    d1135_free_argument_interface,
    d1135_free_field_linear,
    d1135_free_field_blocking_drop,
    d1135_free_field_accepted,
    d1135_free_bound_accepted,
    d1135_named_argument_interface,
    d1135_named_argument_linear,
    d1135_named_argument_made_accepted,
    d1135_named_argument_annotated_accepted,
    d1135_rigid_tuple_refused,
    d1135_rigid_tuple_accepted,
    d1135_rigid_argument_refused
);
