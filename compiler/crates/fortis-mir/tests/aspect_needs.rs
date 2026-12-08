#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
 let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
 let _ = expect;
 let hook = program.functions.iter().find(|f| f.label.starts_with("aspect peek before@")).unwrap();
 let param = hook.params.iter().find(|p| p.name == "box" || p.name == "count" || p.name == "narrow").unwrap();
 let ty = hook.locals[param.local as usize].ty.show();
 assert!(ty.contains("Int"), "needs selected {ty}");
}
fortis_testkit::case_tests!("runtime/aspect_needs.json", check; function_read, function_editable, method_read, method_editable, inner_refinement);
