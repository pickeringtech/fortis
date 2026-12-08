use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "inference.ft");
    let actual = Json::Arr(records.iter().map(|record| record.to_json()).collect());
    assert_eq!(&actual, expect.get("records").unwrap(), "{records:?}");
}
fortis_testkit::case_tests!("types/v07k_inference.json", check;
    ambiguous, ambiguous_reverse, unique, typed_callback, later_argument, earlier_argument, expected_result, optional_injection, optional_null, inherited_ambiguous, inherited_unique, optional_generic, optional_typed, inherited_dynamic_ambiguous, later_callback, later_callback_checks_body
);
