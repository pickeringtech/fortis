//! A variadic parameter is the standard library's form (LR 6.2): a program's is E-TYP-187 (D-3027). Both checkers read the
//! table: tests/python/typing_rules/test_variadics.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found: Vec<_> = fortis_types::check::check_parsed(&parsed, "variadics.ft").into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(found.iter().any(|r| r.message.contains(message)), "{found:?}");
    }
}

fortis_testkit::case_tests!("types/variadics.json", check;
    d3027_function_variadic,
    d3027_method_variadic,
    d3027_owned_variadic,
    d3027_list_parameter,
    d3027_library_variadic_call,
    d3027_aspect_rest_is_not_variadic,
    d3027_function_type_shown_whole,
);
