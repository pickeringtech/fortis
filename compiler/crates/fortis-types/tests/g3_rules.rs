use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");

}

mod loans {
use super::*;
fortis_testkit::case_tests!("ownership/g3_match.json", check;
    consumed_optional,
    live_arm,
    outer_loan,
    match_result,
    other_holder,
    borrowed_match,
    use_after_consumption,
    consumed_tuple,
    guard_keeps_loan,
    owned_optional,
    outcome_failure_independent,
    owned_sibling_independent
);

}
mod bounds {
use super::*;
fortis_testkit::case_tests!("types/g3_bounds.json", check;
    tuple_hashable,
    record_hashable,
    tuple_equatable,
    record_equatable,
    tuple_comparable,
    record_comparable,
    tuple_copyable,
    record_copyable,
    tuple_shareable,
    record_shareable,
    tuple_encodable,
    record_encodable,
    tuple_decodable,
    record_decodable,
    tuple_displayable,
    record_displayable,
    tuple_default,
    record_default,
    custom_interface,
    nominal_derived,
    nominal_newtype,
    scalar_bound,
    rigid_granted,
    key_tuple,
    key_record,
    direct_structural_copy,
    generic_class_copy,
    concrete_class_copy
);

}