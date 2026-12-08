use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let parsed = fortis_syntax::parse_module(input.get("source").unwrap().as_str().unwrap()).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "atomic.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(actual, wanted, "{records:?}");
}
fortis_testkit::case_tests!("types/task_lambda_results.json", check;
blocking, parallel, launch, success, try_lambda, generic_once, cancelling_outcome);
