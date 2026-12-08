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

fortis_testkit::case_tests!("http/pages.json", check;
    page,
    body,
    flow,
    phrasing,
    rows,
    page_status,
    page_bad_status,
    page_failures,
    page_bad_failure,
    local_root,
    local_query,
    local_unicode,
    local_relative,
    local_authority,
    local_scheme,
    local_backslash,
    local_newline,
    local_tab,
    local_nul,
    local_del,
    local_variable,
    local_shadow,
    local_alias,
    local_raw,
    local_optional,
    local_optional_null,
    local_optional_value,
    local_control_c1,
    local_interpolation,
    page_status_constant,
    local_literal_allocates,
    local_parentheses,
    local_branch
);
