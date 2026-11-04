//! R5, X-822: a value moved out on every exit is destroyed by its new owner, where that owner's cleanup is charged.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
    let trace: Vec<String> = observed.trace.into_iter().filter(|e| e != "loans-end").collect();
    assert_eq!(Json::strs(trace), *input.get("trace").unwrap());
}

fortis_testkit::case_tests!("runtime/exit_cleanup.json", check; expression_body, early_and_final_return, constructor_and_optional, dropped_by_caller_statement,
    unwind_constructor_field, unwind_call_argument, unwind_tuple_item, unwind_nested_arguments, unwind_lent_and_moved_arguments,
    unwind_variant_and_record, fresh_values_taken_apart, unwind_temporary_after_operand, unwind_operand_after_temporary,
    unwind_lent_temporary, unwind_same_level_temporary, handler_return_destroys_operand, handler_continue_destroys_temporary,
    bound_and_closure_operands, expression_body_temporary, method_expression_body_temporary, lambda_expression_body_temporary);
