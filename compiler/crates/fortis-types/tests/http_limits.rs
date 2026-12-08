//! Platform 4.1, 4.5 (v0.3 R5, R10, R11, R20): the HTTP kit's validator, from the shared table
//! `tests/cases/http/endpoints.json` that `tests/python/http_kit/test_endpoints.py` reads too.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("http/limits.json", check;
    nested_limits,
    timeout_zero,
    timeout_negative,
    period_zero,
    period_negative,
    rate_missing,
    rate_wrong_type,
    rate_bounds,
    unknown_limit,
    null_limits,
    parenthesised_zero,
    parenthesised_negative,
    parenthesised_positive,
    grouped_named_zero,
    unevaluable_duration
);
