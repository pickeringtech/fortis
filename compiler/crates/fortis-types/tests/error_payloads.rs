//! A failure record writes its error's payload and message, so a payload holds no `Secret[T]` or `PasswordHash` at any
//! depth (LR 10.3; D-3067). Both checkers read the table: tests/python/typing_rules/test_error_payloads.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found: Vec<_> = fortis_types::check::check_parsed(&parsed, "error_payloads.ft").into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
    if let Some(Json::Int(count)) = expect.get("count") {
        assert_eq!(found.len() as i64, *count, "{found:?}");
    }
}

fortis_testkit::case_tests!("types/error_payloads.json", check;
    d3067_password_hash_payload,
    d3067_secret_payload,
    d3067_secret_inside_a_payload_class,
    d3067_ordinary_payload,
    d3112_smtp_login_payload,
    d3112_smtp_settings_payload,
    d3112_authenticator_payload,
    d3112_library_value_payload,
);
