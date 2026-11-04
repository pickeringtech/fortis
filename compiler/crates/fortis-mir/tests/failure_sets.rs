//! Failure handlers bind their result parameter separately at each aspect application (X-806).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let p = fixture::build(input.get("source").unwrap().as_str().unwrap());
    if let Some(expected) = input.get("hook_returns") {
        let mut got: Vec<_> = p.functions.iter().filter(|f| f.label.starts_with("aspect rescue failure@"))
            .map(|f| f.ret.show()).collect();
        let labels: Vec<_> = p.functions.iter().filter(|f| f.label.starts_with("aspect rescue failure@"))
            .map(|f| f.label.as_str()).collect();
        assert_eq!(labels.iter().collect::<std::collections::BTreeSet<_>>().len(), labels.len(), "native hook symbols must distinguish applications");
        got.sort();
        let want: Vec<_> = expected.as_arr().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
        assert_eq!(got, want);
    }
}
fortis_testkit::case_tests!("runtime/failure_sets.json", check;
closed_match,
bounded_callback,
constructor_failure,
handler_residual,
qualified_pattern,
bounded_interface,
aspect_replaces_failures,
aspect_recovers_failure,
aspect_result_specialisation,
aspect_outer_hook_to_inner_handler
);
