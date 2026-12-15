//! An aspect applies to a function or a method (LR 11.8): one above another declaration or member is E-TYP-150 (D-3028). Both checkers read the
//! table: tests/python/typing_rules/test_aspect_targets.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found: Vec<_> = fortis_types::check::check_parsed(&parsed, "aspect_targets.ft").into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(found.iter().any(|r| r.message.contains(message)), "{found:?}");
    }
}

fortis_testkit::case_tests!("types/aspect_targets.json", check;
    d3028_above_a_class,
    d3028_above_an_enum,
    d3028_above_a_constant,
    d3028_above_a_newtype,
    d3028_above_an_interface,
    d3028_above_a_test,
    d3028_above_a_field,
    d3028_unknown_name_above_a_class,
    d3028_on_a_function,
    d3028_on_a_method,
    d3028_above_a_model,
);
