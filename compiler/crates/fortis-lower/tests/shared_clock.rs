//! D-902: `sleep` on a `Shared[Clock]` reads the clock through its handle, as any method of a shared value does (7.8).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "shared_clock".into(),
        file: "shared_clock.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    let sleep = lowered.main_rs.lines().find(|l| l.contains(".sleep(")).expect("a sleep call");
    assert!(sleep.contains(".read(); __clock }).sleep("), "{sleep}");
}

fortis_testkit::case_tests!("runtime/shared_clock.json", check; shared_clock_sleep);
