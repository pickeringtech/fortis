#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
 let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
 let _ = expect;
 let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "needs".into(), file: "needs.ft".into(), decl_files: vec![], tests: false };
 let lowered = fortis_lower::lower(&program, &options).expect("safe lowering");
 assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
}
fortis_testkit::case_tests!("runtime/aspect_needs.json", check; function_read, function_editable, method_read, method_editable, inner_refinement);
