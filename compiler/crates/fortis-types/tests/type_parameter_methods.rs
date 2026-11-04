//! D-913 and D-915: a method on a type parameter needs a bound that declares it (LR 6.10), and E-EFF-060 explains an
//! open failure set no `fails` clause can list (LR 10.1); shared with tests/python/typing_rules/test_type_parameter_methods.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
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

fortis_testkit::case_tests!("types/type_parameter_methods.json", check;
    unbounded_free_function,
    unbounded_called_with_int,
    bounded_free_function,
    bound_lacks_method,
    unbounded_class_parameter,
    fails_bound_open_conversion,
    fails_omitted_open_conversion,
);
