//! D-2982, D-2983 (LR 6.9, 6.10; X-916): a tuple or a record satisfies no interface, through a type argument and a
//! container as in a field, so `==`, `<`, a written `equals`, `hash` or `compare` and every `implements` bound judge
//! the interface at the instantiation, as a set's key does; a written `equals` needs Equatable, as `==` does.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "v03.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
}

fortis_testkit::case_tests!("types/structural_equality_instantiated.json", check;
    box_record_eq,
    box_record_ne,
    box_tuple_eq,
    box_optional_record_eq,
    box_list_of_tuples_eq,
    box_inferred_record_eq,
    list_of_tuples_eq,
    map_of_records_eq,
    optional_list_of_records_eq,
    ranked_tuple_less,
    generic_bound_at_record_box,
    box_record_set_key,
    box_int_eq,
    box_list_of_strings_eq,
    box_named_class_eq,
    box_type_param_bounded_eq,
    list_of_named_class_eq,
    ranked_int_less,
    record_field_read_eq,
    tuple_set_key_unchanged,
    written_equals_box_record,
    written_equals_box_shared,
    written_compare_ranked_tuple,
    written_equals_displayable_only,
    written_equals_codec_only,
    written_equals_named_class,
    written_equals_generic_body,
    written_equals_string,
    written_compare_int,
    written_equals_generic_unbounded,
    written_equals_generic_list,
    written_compare_generic_unbounded,
    written_equals_generic_displayable,
    written_display_equatable_only,
    written_encode_equatable_only,
    written_equals_wrong_argument,
    written_equals_two_arguments,
    written_equals_newtype,
    written_compare_newtype,
    written_equals_list_of_int,
    // a derived interface method's argument is judged by the interface's declared parameter, as any call's (D-3101)
    written_display_extra_arguments,
    written_display_no_builder,
    written_display_wrong_argument,
    written_display_unmarked_builder,
    written_display_named,
    written_equals_wrong_label,
    written_equals_named,
    written_compare_wrong_label,
    written_hash_extra_argument,
    written_encode_extra_argument,
    derive_field_box_record,
    derive_field_newtype_tuple,
    derive_field_box_int,
    derive_generic_field_judged_later
);
