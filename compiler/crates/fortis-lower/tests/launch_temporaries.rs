//! D-150.3 (12.3, 7.9, X-251): the owning block of a launch that lends two or more temporaries holds them in one
//! tuple, newest first, moved into the task's body, so they drop in reverse creation order when the body has run or
//! with the future when it never runs.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn lowered(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "launch".into(),
        file: "launch.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    lowered.main_rs
}

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let rust = lowered(source);
    let held = rust.contains("let __held = (") && rust.contains("let __held = __held;");
    assert_eq!(held, source.contains("pair("), "{rust}");
}

fortis_testkit::case_tests!("runtime/launch_temporaries.json", check; awaited, cancelled_before_start, newest_first, inner_temporary_ends_with_the_statement);
