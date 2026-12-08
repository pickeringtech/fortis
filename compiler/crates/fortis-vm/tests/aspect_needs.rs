#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
 let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
 let observed = fortis_vm::run_main(&program, "needs.ft", &[], &Default::default());
 assert_eq!(observed.exit_code, 0, "{}", observed.text);
 assert_eq!(Json::strs(observed.out), *expect);
}
fortis_testkit::case_tests!("runtime/aspect_needs.json", check; function_read, function_editable, method_read, method_editable, inner_refinement);

#[test]
fn before_failure_has_the_hook_frame_on_functions_and_methods() {
    let source = include_str!("../../../../conformance/programs/exec_aspect_hook_failure_origin.ft");
    let program = fixture::build(source);
    let observed = fortis_vm::run_main(&program, "origin.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    let failures: Vec<_> = observed.reports.iter().filter(|r| r.iter().any(|(k, v)| k == "kind" && v == "runtime-failure")).collect();
    assert_eq!(failures.len(), 2);
    for (report, target) in failures.iter().zip(["method Counter.work", "function work"]) {
        let expected = format!("aspect cover before@10 for main::{target}");
        assert!(report.iter().any(|(k, v)| k == "function" && v == &expected), "{report:?}");
    }
}
