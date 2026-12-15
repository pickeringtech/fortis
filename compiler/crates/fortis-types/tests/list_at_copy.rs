//! D-2980 (LR 6.11): `List.at` hands back an owned copy of an element it only reads, so both checkers require a
//! Copyable element type at every call (E-TYP-090), as for `Array.filled`; `get` and a proved index lend instead.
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

fortis_testkit::case_tests!("types/list_at_copy.json", check;
    at_int,
    at_string,
    at_copyable_class,
    at_class_with_cleanup,
    at_nested_copyable,
    at_outcome,
    at_linear_class,
    at_failure,
    at_dynamic,
    at_shared,
    at_closure,
    at_class_holding_shared,
    at_generic_unbounded,
    at_generic_copyable_bound,
    at_generic_linear,
    at_generic_instantiated_copyable,
    at_generic_class_copyable,
    at_generic_class_not_copyable,
    get_lends_outcome,
    get_lends_dynamic,
    index_lends_dynamic,
    at_editable_receiver,
    at_outcome_catch,
    at_file,
    copy_file,
    at_own_class_named_file,
    reveal_text,
    reveal_generic_unbounded,
    reveal_generic_copyable
);
