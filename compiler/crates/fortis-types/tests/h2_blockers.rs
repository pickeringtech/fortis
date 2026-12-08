//! v1.0 stream H2's checker rules, each table shared with tests/python/typing_rules/test_h2_blockers.py: a declaration
//! name passed as an aspect argument is typed as every value is (LR 11.8; D-1678, X-1313), and a decoder of a generic
//! type writes all its type arguments (LR 6.10; D-1651, X-1314).
use fortis_testkit::Json;

/// The record codes, and where the row names it, a message fragment (tests/python/typing_rules/test_v08_round1.py's
/// `rules_check`).
fn rules_check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "rules.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
    assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/h2_blockers.json", rules_check;
    aspect_enum_name_for_int,
    aspect_class_name_for_int,
    aspect_newtype_name_for_string,
    aspect_interface_name_for_bool,
    aspect_enum_name_for_its_enum,
    aspect_class_name_for_its_class,
    aspect_generic_class_name_for_list,
    aspect_observation_name_for_int,
    aspect_positional_type_name,
    aspect_specialisation_fixes_type_name,
    aspect_required_enum_parameter_type_name,
    aspect_bare_variant_accepted,
    aspect_qualified_variant_accepted,
    aspect_constructor_and_function_accepted,
    aspect_observation_schema_accepted,
    aspect_class_for_observation_schema,
    decoder_list_unwritten,
    decoder_list_unannotated,
    decoder_set_bytes_unwritten,
    decoder_map_unwritten,
    decoder_ordered_map_unwritten,
    decoder_fixed_list_unwritten,
    decoder_fixed_map_unwritten,
    decoder_array_unwritten,
    decoder_generic_class_unwritten,
    decoder_generic_class_json_unwritten,
    decoder_argument_position,
    decoder_written_accepted,
    decoder_generic_class_written_accepted,
    decoder_capacity_spelling_accepted,
    decoder_capacity_value_differs,
    decoder_plain_class_accepted
);
