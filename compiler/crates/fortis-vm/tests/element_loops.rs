//! D-2547: a `for` over a list's element, or a field of one, reads it as over the place itself (LR 7.5): the loop lends
//! the items and the list keeps them, each `cleanup` running once, when the list ends. The rows are shared with the
//! interpreter (tests/python/runtime_edges/test_element_loops.py).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "loops.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/element_loops.json", check; literal_index, variable_index, element_field, cleanup_once, moved_list_is_the_loops);
