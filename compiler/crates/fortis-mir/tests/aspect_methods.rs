#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, _expect: &Json) {
 let p = fixture::build(input.get("source").unwrap().as_str().unwrap());
 assert!(p.functions.iter().any(|f| f.label.starts_with("method ") && f.label.ends_with("#body")));
 assert!(p.functions.iter().any(|f| f.label.starts_with("aspect ")));
}
fortis_testkit::case_tests!("runtime/aspect_methods.json", check; order, edit, owned, handler, generic, default, needs_receiver, owned_failure, kinds);
