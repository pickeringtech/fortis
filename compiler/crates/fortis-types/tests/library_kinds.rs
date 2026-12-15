//! The standard library's failure kinds in the checker (LR 10.3, 4.3; D-58.10, X-1401), each row shared with
//! tests/python/typing_rules/test_library_kinds.py: a prelude kind is a prelude name and a host kind an import of
//! fortis.host; a kind binds only the payload fields every operation raising it gives; a program may construct one,
//! name one in `expect ... fails` and in a `failures:` key, and shadow one with its own declaration; and the candidates
//! of an undeclared `is X` are the module's errors as before, with a standard kind only when it is within two edits of X.
use fortis_testkit::Json;

/// The record codes; where the row names them, each record as `CODE@LINE:COLUMN`, a message fragment, and the
/// candidates of the first E-NAM-001 (the Python test's `kinds_check`).
fn kinds_check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "kinds.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(want) = expect.get("records").and_then(|r| r.as_arr()) {
        let got: Vec<String> = records.iter().map(|r| format!("{}@{}:{}", r.code, r.line, r.column)).collect();
        let want: Vec<String> = want.iter().map(|x| x.as_str().unwrap().to_string()).collect();
        assert_eq!(got, want, "{records:?}");
    }
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
        assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
    if let Some(want) = expect.get("candidates") {
        let first = records.iter().find(|r| r.code == "E-NAM-001").expect("an E-NAM-001 record");
        assert_eq!(first.fields.get("candidates"), Some(want), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/library_kinds.json", kinds_check;
    a_kind_matches_without_an_import,
    a_kind_binds_its_declared_field,
    overflow_binds_no_operation,
    a_shift_binds_no_bits,
    a_host_kind_is_imported,
    an_imported_host_kind_binds_its_field,
    a_misspelt_kind_is_a_candidate,
    a_programs_errors_stay_the_candidates,
    a_program_constructs_a_kind,
    a_kind_is_expected_in_a_test,
    a_modules_own_error_shadows_the_kind,
    a_kind_is_a_failures_key,
    the_duplicate_key_kind_is_declared
);
