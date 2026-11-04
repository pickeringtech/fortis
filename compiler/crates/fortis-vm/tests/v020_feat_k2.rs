//! v0.2 carried runtime defects (D-942, D-948 to D-951, D-959): the VM runs each shared program with the console
//! lines and the trace the interpreter gives (LR 7.9).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "k2.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect.get("out").unwrap());
    assert_eq!(Json::strs(observed.trace), *expect.get("trace").unwrap());
}

fortis_testkit::case_tests!("runtime/v020_feat_k2.json", check;
    consuming_for_exit_order,
    generic_holder_local_order,
    closure_temporary_capture,
    operand_beside_loan,
    generic_and_dynamic_temporary,
    record_fn_field_inferred_pure
);
