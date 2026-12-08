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

fortis_testkit::case_tests!("http/endpoints.json", check;
    endpoint_function_ok,
    endpoint_method_ok,
    endpoint_method_checked,
    endpoint_needs_public_api,
    endpoint_auth_ok,
    endpoint_auth_without_who,
    endpoint_who_without_auth,
    endpoint_auth_not_a_rule,
    endpoint_status_ok,
    endpoint_failures_ok,
    endpoint_failures_twice,
    endpoint_failures_status,
    endpoint_body_not_encodable,
    endpoint_body_encodable,
    endpoint_param_not_decodable,
    endpoint_path_float,
    endpoint_path_enum_ok,
    endpoint_path_payload_enum,
    endpoint_path_newtype_ok,
    endpoint_bad_template,
    endpoint_context_in_template,
    endpoint_logger_ok,
    group_ok,
    group_conflict,
    group_methods_conflict,
    group_not_endpoint,
    group_nested_conflict,
    method_hook_aspect,
    lenient_ok,
    lenient_path_parameter,
    lenient_unknown_parameter,
    lenient_false
);
