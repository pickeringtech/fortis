//! Snapshot assertions lower to safe Rust that calls the shared check (LR 14, X-861); the native runs themselves are
//! the conformance fixture and `conformance/tools/tests_check.py`.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    // a List[String] snapshot joins its lines with the core library's `String.join`, so the core is linked in
    static CORE: std::sync::OnceLock<fortis_mir::Program> = std::sync::OnceLock::new();
    let core = CORE.get_or_init(|| {
        let root = fortis_names::library::repo_root();
        fortis_mir::library_program(&root, &fortis_mir::build::LibIndex::load(&root))
    });
    let program = fortis_mir::link(fixture::build(input.get("source").unwrap().as_str().unwrap()), core);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "s1".into(), file: "unit.ft".into(), decl_files: vec![], tests: true };
    let lowered = fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    assert!(lowered.main_rs.contains("rt::snapshot::check("));
}
fortis_testkit::case_tests!("testing/snapshot_files.json", check;
    missing, matching, no_final_newline, lines_mismatch, lines_match, update_writes_missing, update_rewrites,
    display_class, display_list, empty_lines, trailing_newline_text, first_failure_stops, in_lambda
);
