//! D-2378: a store through a captured binding destroys the value it replaces, once, and a loan or nothing never (LR 7.9).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "stores.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/captured_stores.json", check; async_closure, by_value, element, field, functions, in_field, in_list, loan_replaced, loan_to_loan, local, loop_inside, loop_outside, moved_before, nested, once, optional, optional_fill, passed, then_moved, twice, whole_list, early_return, fails, functions_back, functions_both, in_method, moved_loan, record, returned, task, tuple_whole);
