//! X-952, D-1150: any task that stops on a defect releases the guards it held and poisons their mutexes, so a later
//! lock fails `concurrency.poisoned`, a detached task's as a handler's, on the VM and the interpreter
//! (tests/python/runtime_edges/test_task_defect_poisons.py reads the same table).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "poisons.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/task_defect_poisons.json", check; a_detached_task_s_defect_poisons_its_guards,
    a_detached_task_that_completes_releases_its_guard);
