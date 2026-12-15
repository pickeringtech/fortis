//! Q58 (the owner's answer A of 9 December 2026; X-1400): a null test written alone discharges the absent case of a
//! linear optional held in a local binding, on the path where it is null; the present path still consumes it.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "nulls.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("obligations/null_tests.json", check;
present_test_consumes,
reversed_operands,
absent_test_returns,
absent_test_with_else,
else_if_chain,
parenthesised_test,
joined_test_does_not_discharge,
present_path_must_consume,
absent_path_of_equality_only,
absent_path_consumed_anyway_accepted
);
