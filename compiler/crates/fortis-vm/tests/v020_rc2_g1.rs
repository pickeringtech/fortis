//! v0.2.0-rc.2 runtime fixes (D-921, D-930, D-931, D-938): the VM runs each shared program as the interpreter does.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/v020_rc2_g1.json", check;
    display_core_types,
    display_through_bound,
    derived_equality_record_field,
    record_field_holding_a_cleanup_class,
    for_over_temporary_field,
    generic_result_fixed_by_expected_type
);
