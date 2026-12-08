//! LR 11.8: hook aliases share target places, and hooks cannot consume target inputs.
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
}

fortis_testkit::case_tests!("effects/aspect_hook_ownership.json", check; grouped_match, call, capture, plain_match, receiver_alias, parameter_alias, sequential_alias, owned_needs_match, local_move, constant_shadow_target, cursor_holder, moved_loan_value, function_call, function_grouped_match, function_capture, function_local_move, function_borrow, needs_owned_function_before, needs_owned_function_after, needs_owned_function_failure, needs_owned_method_before, needs_owned_method_after, needs_owned_method_failure);
