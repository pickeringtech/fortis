//! A hand-written `Encodable` or `Decodable` is encoded by its fields like a derived one, so every field and payload
//! must be encodable itself (LR 6.10; D-3025): a program's own class that implements no codec stays off the wire inside
//! one that claims a codec by hand. Both checkers read the table: tests/python/typing_rules/test_encodable_fields.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let found: Vec<_> = fortis_types::check::check_parsed(&parsed, "encodable_fields.ft").into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
    if let Some(Json::Int(count)) = expect.get("count") {
        assert_eq!(found.len() as i64, *count, "{found:?}");
    }
}

fortis_testkit::case_tests!("types/encodable_fields.json", check;
    d3025_hand_written_over_a_program_class,
    d3025_hand_written_over_an_encodable_class,
    d3025_hand_written_in_a_list,
    d3025_hand_written_recursive_holds,
    d3025_hand_written_generic_argument,
    d3025_hand_written_enum_payload,
    d3025_hand_written_decodable,
    d3025_hand_written_log_field,
    d3065_polymorphic_recursion_is_not_proved,
    d3066_generic_derived_wrapper,
    d3066_generic_derived_wrapper_in_a_hand_written_codec,
    d3066_generic_derived_wrapper_log_field,
    d3066_generic_derived_wrapper_of_an_encodable,
    d3066_unbounded_parameter_hand_written,
    d3066_unbounded_parameter_derived,
    d3066_bounded_parameter_derived,
    d3066_derived_displayable_interpolates_a_hash,
    d3066_derived_displayable_of_a_number,
);
