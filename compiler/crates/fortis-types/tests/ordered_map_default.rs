//! An `OrderedMap` field has a derived default (LR 6.10; D-1648), the table shared with
//! tests/python/typing_rules/test_ordered_map_default.py. Each accepted form stands beside the neighbours that stay refused, with
//! their codes.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "ordered_map_default.ft");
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

fortis_testkit::case_tests!("types/ordered_map_default.json", check;
    default_of_an_ordered_map,
    default_of_a_newtype_of_an_ordered_map,
    default_of_an_ordered_map_constant,
    default_of_an_unordered_key_refused,
    default_of_an_array_refused,
    default_of_a_class_named_ordered_map_refused
);
