//! Snapshot assertions (LR 14, X-858, X-859): the frontend gives the reference checker's codes on the shared table.
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}
fortis_testkit::case_tests!("testing/snapshots.json", check;
    string, string_value, lines, lines_binding, display_class, display_int, display_list, name_characters,
    names_in_two_tests, lambda_in_test, contextual_words, fails_still_parses, refuse_cases, refuse_property,
    refuse_examples, refuse_duplicate, refuse_name_space, refuse_name_dot_first, refuse_name_slash, refuse_name_empty,
    refuse_name_non_ascii, refuse_name_interpolated, refuse_name_escape, refuse_function_value, refuse_outside_test
);
