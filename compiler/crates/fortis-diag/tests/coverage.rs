use fortis_diag::{validate_coverage, Json};
fn check(input: &Json, expected: &Json) {
    assert_eq!(
        validate_coverage(input).is_empty(),
        expected.as_bool().unwrap()
    );
}
fortis_testkit::case_tests!("diagnostics/coverage.json",check;
    valid, non_boolean, zero_line, negative_total, excess_hits, wrong_kind, bad_branch, missing_field
);
