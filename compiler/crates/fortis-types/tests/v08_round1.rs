//! v0.8 review round 1's checker rules (stream K8), each table shared with tests/python/typing_rules/test_v08_round1.py:
//! index places and their proof (LR 6.7, 7.2; D-1674, D-1675), aspect arguments and the HTTP kit's `responses:`
//! statuses (LR 11.8, Platform 4.1; D-1661, D-1646), fixed capacities (LR 6.2; D-1662, D-1663) and Decimal literals
//! (LR 3.5, 6.5; D-1664, D-1669).
use fortis_testkit::Json;

/// The record codes, and where the row names them, every correction's replacement in record order and a message
/// fragment.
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
    if let Some(want) = expect.get("replacements") {
        let want: Vec<&str> = want.as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        let got: Vec<String> = records
            .iter()
            .filter_map(|r| r.correction.as_ref())
            .flat_map(|c| c.get("edits").and_then(|e| e.as_arr()).cloned().unwrap_or_default())
            .filter_map(|e| e.get("replacement").and_then(|x| x.as_str()).map(str::to_string))
            .collect();
        assert_eq!(got, want, "{records:?}");
    }
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
        assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
}

mod index_places {
    use super::*;
    fortis_testkit::case_tests!("types/index_places.json", rules_check;
        fixed_list_write_unproved,
        list_write_unproved,
        field_list_write_unproved,
        array_write_in_range,
        array_write_out_of_range,
        array_hex_capacity_write,
        array_hex_capacity_read,
        array_binary_capacity_read_out,
        compound_list_write_unproved,
        refined_list_write_refused,
        list_set_accepted,
        linear_list_index_write_overwrites,
        map_index_write,
        linear_map_index_write,
        ordered_map_index_write,
        fixed_map_index_write,
        field_map_index_write,
        compound_map_index_write,
        set_index_write,
        int_index_write,
        map_index_read,
        ordered_map_text_index_read,
        fixed_map_index_read,
        map_get_plain_accepted
    );
}

mod aspect_arguments {
    use super::*;
    fortis_testkit::case_tests!("types/aspect_arguments.json", rules_check;
        variant_map_for_int,
        variant_map_values_checked,
        variant_map_complete_accepted,
        variant_map_missing_entry,
        optional_parameter_checked,
        generic_parameter_checked,
        result_variant_map_values_checked,
        result_variant_map_accepted,
        responses_accepted,
        responses_status_out_of_range,
        responses_status_text,
        responses_status_spellings,
        responses_nested_map,
        responses_missing_variant,
        status_variant_map,
        failures_accepted,
        failures_hex_status,
        failures_status_out_of_range
    );
}

mod capacities {
    use super::*;
    fortis_testkit::case_tests!("types/capacities.json", rules_check;
        above_maximum,
        map_above_maximum,
        array_above_maximum,
        at_maximum,
        type_capacity,
        class_type_parameter,
        function_type_parameter,
        inferred_type_parameter,
        spellings_one_type,
        capacity_shows_as_integer,
        noalloc_copy_optional,
        noalloc_copy_tuple,
        noalloc_copy_class,
        noalloc_copy_newtype,
        noalloc_copy_heap_part,
        noalloc_copy_heap_element,
        noalloc_copy_generic_element
    );
}

mod decimal_literals {
    use super::*;
    fortis_testkit::case_tests!("types/decimal_literals.json", rules_check;
        coefficient_above_maximum,
        coefficient_at_maximum,
        scale_above_maximum,
        scale_at_maximum,
        trailing_zeros_count,
        rounding_carries,
        rounding_half_even_down,
        rounding_overflows,
        in_a_hole,
        in_a_pattern,
        in_a_constant,
        underscores,
        hex_operand_correction,
        binary_operand_correction,
        octal_operand_correction,
        decimal_operand_correction,
        compound_in_test,
        int_compound_in_test,
        compound_outside_test,
        compound_groups_operand,
        int_compound_outside_test,
        recovers_correction,
        recovers_correction_lambda,
        async_correction
    );
}
