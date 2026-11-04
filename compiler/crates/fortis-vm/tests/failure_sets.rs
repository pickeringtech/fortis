//! Shared runtime regressions: type facts reach MIR and survive VM execution.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/failure_sets.json", check;
closed_match,
bounded_callback,
constructor_failure,
handler_residual,
qualified_pattern,
bounded_interface,
aspect_replaces_failures,
aspect_recovers_failure,
aspect_result_specialisation,
aspect_outer_hook_to_inner_handler
);
