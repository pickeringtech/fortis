use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fields) = expect.get("fields") {
        assert_eq!(Json::Obj(records[0].fields.clone()), *fields);
    }
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
        assert!(!records.iter().any(|r| r.message.contains("copy parse")), "{records:?}");
    }
}

fortis_testkit::case_tests!("ownership/g2_rules.json", check;
    tuple_reassign,
    tuple_return,
    record_return,
    tuple_owned_sibling,
    tuple_other_origin,
    tuple_local_owner,
    tuple_live_write,
    defer_optional,
    defer_tuple,
    defer_enclosing,
    defer_ended_use,
    defer_restores_live,
    void_map,
    void_wrong_result,
    void_constructor,
    shadow_void,
    function_hint,
    function_copy,
    function_move,
    copyable_hint,
    tuple_clear_loan,
    tuple_owned_place,
    record_owned_place,
    tuple_inferred_owned_place,
    tuple_moved_owned_place,
    record_moved_owned_place,
    tuple_fresh_in_loan,
    tuple_moved_in_loan,
    stored_owned_in_loan
);
