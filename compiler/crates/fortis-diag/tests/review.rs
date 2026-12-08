//! v0.9 S0: the guarantee diff's record shape (R3), reference/schemas/review.schema.json, judged by this validator and
//! by the reference's (tests/cases/diagnostics/review.json, shared with
//! tests/python/diagnostic_records/test_review_schema.py). The two valid records at its head are the day-0 fixture
//! the review view is built against.
use fortis_diag::{validate_json, validate_review, Json};

fn check(input: &Json, expected: &Json) {
    let valid = expected.as_bool().unwrap();
    assert_eq!(validate_review(input).is_empty(), valid, "{:?}", validate_review(input));
    // a record of either kind reaches this schema through the general validator too
    if matches!(input.get("kind").and_then(Json::as_str), Some("guarantee" | "diff-summary")) {
        assert_eq!(validate_json(input), validate_review(input));
    }
}

fortis_testkit::case_tests!("diagnostics/review.json", check;
    guarantee, diff_summary, guarantee_explained, added_declaration_has_no_old, removed_claim, summary_without_changes,
    unknown_group, unknown_change, unknown_compatibility, zero_line, old_without_column, facts_not_text, missing_after,
    exported_not_boolean, explain_without_reason, summary_negative_count, summary_group_not_a_count,
    summary_without_groups, unknown_kind
);
