use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "lambda.ft");
    let actual = Json::Arr(records.iter().map(|record| record.to_json()).collect());
    assert_eq!(&actual, expect.get("records").unwrap(), "{records:?}");
}
fortis_testkit::case_tests!("effects/lambda_excludes.json", check;
    enclosing_signature, enclosing_call, direct_call, closure_call, own_parameter, authority_scope
);
