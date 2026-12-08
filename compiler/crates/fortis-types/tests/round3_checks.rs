//! v0.7 review round 3, stream K4: a tuple's element is a place (D-1593), `present` keeps a loan (D-1840), `owned
//! self` is never a loan (D-1598, D-1842), a variant's function payload is not called (D-1609) and a lambda's written
//! types name the enclosing type parameters (D-1438, D-1610). Shared with Python.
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
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
    if let Some(replacement) = expect.get("replacement").and_then(Json::as_str) {
        // the marker's edit makes the place parse: a tuple's element is rewritten, not prefixed (D-1593)
        let edits: Vec<_> = records.iter().filter_map(|r| r.to_json().get("correction").cloned()).collect();
        assert!(edits.iter().any(|c| c.get("edits").and_then(Json::as_arr).is_some_and(|es| es.iter().any(|e| e.get("replacement").and_then(Json::as_str) == Some(replacement)))), "{edits:?}");
    }
}

fortis_testkit::case_tests!("effects/round3_checks.json", check;
    elem_let_bare,
    elem_owned_argument,
    elem_marked_ok,
    elem_read_ok,
    present_loan_owned_annotation,
    present_loan_owned_parameter,
    present_loan_read_ok,
    variant_fn_payload_async_ok,
    variant_fn_payload_pure_ok,
    owned_self_through_loan,
    owned_self_through_moved_loan,
    owned_self_through_chain,
    owned_self_copy_ok,
    owned_self_trivial_loan_ok,
    lambda_result_type_parameter_ok,
    lambda_parameter_type_parameter_ok,
    lambda_nested_type_parameter_ok,
    lambda_dynamic_type_parameter,
    lambda_undeclared_type,
);
