//! LR 3.5, 6.3, 6.10 and 8.4: integer literals inside optionals, branch joins, a literal-built value's parts where a
//! type is expected, and lambdas in a declared `fn` collection (D-2570, D-2572, D-3052). The shared table runs on both
//! checkers (tests/python/typing_rules/test_literal_values.py).
use fortis_testkit::Json;

fn codes(source: &str) -> Vec<String> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<String> = records.iter().map(|r| r.code.clone()).collect();
    actual.sort();
    actual.dedup();
    actual
}

fn check(input: &Json, expect: &Json) {
    let actual = codes(input.get("source").unwrap().as_str().unwrap());
    let mut wanted: Vec<String> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    wanted.sort();
    assert_eq!(actual, wanted);
}

fortis_testkit::case_tests!("types/literal_values.json", check;
    optional_written_through_field,
    optional_branches_join,
    optional_record_in_list,
    sibling_part_differs,
    text_part_differs,
    mutable_optional_takes_another,
    immutable_optional_keeps_its_value,
    number_and_present_join,
    record_returned_at_refined_type,
    record_passed_at_refined_type,
    record_written_then_passed,
    generic_call_two_lambdas,
    push_after_one_lambda,
    map_literal_record_written,
    list_literal_record_written,
    map_literal_optional_written,
    list_literal_optional_tuple_written
);
