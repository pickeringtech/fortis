//! A mutex guard's loans, judged by both checkers over one table (tests/cases/types/guard_loans.json; LR 12.3, 12.7).
//! D-1131: a closure's blocks do not end the enclosing body's guards, so a guard still live after the closure is
//! reported at the next `await`. D-1132: a guard owns its lock, so a value read from it bare or with `alias`
//! (`let again = g`, `recover g`, `give g`) is a loan of the guard binding, which cannot leave the function; `move g`
//! hands the guard on.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records: Vec<_> = fortis_types::check::check_parsed(&parsed, "guard_loans.ft").into_iter().filter(|r| r.severity != "warning").collect();
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/guard_loans.json", check;
    block_closure_keeps_the_guard,
    nested_block_closure_keeps_the_guard,
    launched_closure_keeps_the_guard,
    guard_ended_before_await_accepted,
    closure_guard_is_its_own,
    recovered_guard_returned_refused,
    recovered_alias_guard_returned_refused,
    recovered_moved_guard_returned_accepted,
    bound_guard_returned_refused,
    given_guard_returned_refused,
    moved_guard_returned_accepted,
    guard_returned_accepted,
    guard_read_twice_accepted,
    d1123_detached_borrow_refused,
    d1123_detached_owned_accepted,
    d1123_awaited_borrow_accepted,
    d1123_detached_capability_accepted,
    x956_inline_borrow_refused,
    x956_inline_owned_accepted,
    x956_inline_capability_accepted,
    x956_moved_binding_refused,
    x956_passed_refused,
    x956_passed_twice_refused,
    x956_parameter_refused,
    x956_let_mut_refused,
    x956_reassigned_refused,
    x956_destructured_refused,
    x956_match_arm_refused,
    x956_field_refused,
    x956_closure_refused,
    x956_moved_future_refused,
    x956_moved_future_bound_refused,
    x956_wrapped_task_refused,
    x956_nested_launch_refused,
    x956_list_read_refused,
    x956_put_editable_refused,
    x956_if_refused,
    x956_function_value_refused,
    x956_holder_refused,
    x956_scope_parameter_refused,
    x956_other_scope_refused,
    x956_shadowed_scope_refused,
    x956_blocking_written_accepted,
    x956_blocking_moved_closure_refused,
    d1157_tuple_guard_across_await_refused,
    d1157_record_guard_across_await_refused,
    d1157_moved_aggregate_across_await_refused,
    d1157_destructured_guard_across_await_refused,
    d1157_arm_guard_across_await_refused,
    d1157_outcome_guard_across_await_refused,
    d1157_aggregate_guard_ended_accepted,
    d1157_arm_guard_ends_with_the_arm_accepted
);
