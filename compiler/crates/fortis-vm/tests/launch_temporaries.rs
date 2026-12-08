//! D-150.3 (12.3, 7.9, X-251): a directly launched call's task owns the temporaries that are its arguments, until
//! its body has run, newest first; the interpreter runs the same table (tests/python/runtime_edges).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "launch.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/launch_temporaries.json", check; awaited, cancelled_before_start, newest_first, inner_temporary_ends_with_the_statement);
