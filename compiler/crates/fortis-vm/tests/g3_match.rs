//! X-802: consuming match distinguishes loans from owned payloads.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
    assert_eq!(Json::strs(observed.trace), *input.get("trace").unwrap());
    if let Some(want) = input.get("reports") {
        let messages = observed.reports.iter().filter_map(|r| r.iter().find(|(k, _)| k == "message").map(|(_, v)| v.as_str())).collect::<Vec<_>>();
        assert_eq!(Json::strs(messages), *want);
    }
}

fortis_testkit::case_tests!("runtime/g3_match.json", check;
    loan_statement,
    loan_expression,
    owned_statement,
    owned_expression,
    mixed_tuple,
    null_optional,
    owned_given,
    nested_fallback
);
