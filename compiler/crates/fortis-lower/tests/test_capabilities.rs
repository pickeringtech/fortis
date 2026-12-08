//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: true,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    assert!(lowered.main_rs.contains("Test::Capabilities"));
}
fortis_testkit::case_tests!("testing/capability_runtime.json", check;
    clock, deadline, random, console, console_failure, environment, table, examples,
    filesystem, fresh_files, files_line_endings, console_lambda, clock_derived, clock_negative, clock_overflow, elapsed_overflow, network
);
