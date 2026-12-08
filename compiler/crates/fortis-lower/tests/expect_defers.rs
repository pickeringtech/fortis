//! D-1000 (LR 12, 14): a failed `expect` runs the deferred blocks of the open blocks before it ends the case, in a
//! test body (which then returns the evidence) and in a lambda (which then unwinds with it). Rust text only.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "defers".into(),
        file: "defers.ft".into(),
        decl_files: vec![],
        tests: true,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

/// The text between the first `start` and the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let i = s.find(start).unwrap_or_else(|| panic!("no {start} in {s}"));
    let j = s[i..].find(end).unwrap_or_else(|| panic!("no {end} after {start} in {s}"));
    &s[i..i + j]
}

const ERRORS: &str = "export error Ran {\n  code: \"t.ran\"\n}\n";

#[test]
fn a_failed_expect_in_a_test_runs_the_deferred_blocks_before_it_returns() {
    let rs = lowered(&format!("{ERRORS}test \"t\" {{\n  defer {{\n    report Ran()\n  }}\n  expect 8 == 9\n}}\n"));
    let failure = between(&rs, "end_case(&__ev);", "return Err(TestFailure::Expect(__ev));");
    assert!(failure.contains("rt::trace::event(\"defer\")"), "{rs}");
}

#[test]
fn a_failed_expect_in_a_lambda_runs_its_own_deferred_blocks_before_it_unwinds() {
    let rs = lowered(&format!("{ERRORS}test \"t\" {{\n  let g = fn(n: Int) Int {{\n    defer {{\n      report Ran()\n    }}\n    expect n == 0\n    return n\n  }}\n  expect g(5) == 5\n}}\n"));
    let failure = between(&rs, "end_case(&__ev);", "rt::expect_failed(__ev);");
    assert!(failure.contains("rt::trace::event(\"defer\")"), "{rs}");
}

#[test]
fn a_failed_expect_with_no_deferred_block_ends_the_case_as_before() {
    let rs = lowered("test \"t\" {\n  expect 8 == 9\n}\n");
    let failure = between(&rs, "end_case(&__ev);", "return Err(TestFailure::Expect(__ev));");
    assert!(!failure.contains("defer"), "{rs}");
}
