//! v0.2 rc.3 carried runtime defects (D-980 to D-984): the VM runs each shared program with the console lines and the
//! trace the interpreter gives (LR 7.9).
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

fortis_testkit::case_tests!("runtime/v020_rc3_f2.json", check;
    library_class_name,
    narrowed_destructure,
    consumer_items_owned,
    alias_closure_lent,
    alias_closure_order,
    annotated_generic_local,
    annotated_generic_enum
);
