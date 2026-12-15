//! Platform 4.1, LR 11.6 (D-2332): a capability enters a program only through `main`, so an endpoint parameter of a
//! capability type is `E-HTTP-002`, from the shared table `tests/cases/http/capability_params.json` that
//! `tests/python/http_kit/test_capability_params.py` reads too.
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

fortis_testkit::case_tests!("http/capability_params.json", check;
    network_parameter,
    clock_parameter_of_a_method,
    optional_and_shared_capabilities,
    console_and_environment,
    request_context_ok,
    client_in_state_ok,
    database_parameter,
    db_and_tx_parameters,
    capability_in_the_path,
    capability_through_a_newtype,
    programs_own_authority_unchanged
);

/// The binding rules add no record of their own to a parameter the authority rule refuses (the outside review's
/// Antigravity finding): one E-HTTP-002 each, not `is not Decodable` for `Shared[Network?]` nor E-HTTP-004 for a
/// template naming a capability. tests/python/http_kit/test_capability_params.py's `OneRecord`.
#[test]
fn a_refused_parameter_has_one_record() {
    let source = "import fortis.host { Network }\nimport fortis.http.server { PublicApi, get }\n\n@get(\"/a\")\nexport PublicApi func a(net: Shared[Network?]) Int => 1\n\n@get(\"/b/{network}\")\nexport PublicApi func b(network: Network) Int => 1\n";
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut got: Vec<(String, String)> = records.iter().map(|r| (r.code.clone(), r.fields.get("subject").and_then(|s| s.as_str()).unwrap_or("").to_string())).collect();
    got.sort();
    assert_eq!(got, vec![("E-HTTP-002".to_string(), "net".to_string()), ("E-HTTP-002".to_string(), "network".to_string())], "{records:?}");
}
