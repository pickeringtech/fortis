//! v0.2.0-rc.2b runtime fixes (D-944, D-945, D-946, D-947, D-952): the VM runs each shared program as the interpreter
//! does.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "h1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/v020_rc2b_h1.json", check;
    for_range_bound_in_flight,
    map_and_set_display,
    map_and_set_equality,
    generic_associated_function_deep_optional,
    generic_method_deep_optional,
    recover_success_deep_optional
);
