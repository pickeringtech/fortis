//! D-771, D-862: a value of a type parameter is destroyed in its owner's turn, and only the instance announces it.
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

fortis_testkit::case_tests!("runtime/generic_cleanup.json", check; direct_parameter, parameter_order, present_optional, absent_optional, holder_field_silent, list_elements_silent, generic_local_order, moved_on_one_path);
