//! v1.0 stream FL's checker rules, each table shared with tests/python/typing_rules/test_fl_final_rules.py: an
//! associated constant is an immutable place (X-1333); an aspect specialisation's `R` and callbacks are judged at every
//! level (X-1334); a count never hides an element, a constant reaches what its holes and derived defaults read, and a
//! type parameter takes no type arguments (X-1335).
use fortis_testkit::Json;

/// The record codes, and where the row names them, a message fragment and every correction's edits in record order as
/// [line, column, end column, replacement] (tests/python/typing_rules/test_kc_constants.py's `constants_check`).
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
    if let Some(want) = expect.get("edits") {
        let want: Vec<String> = want.as_arr().unwrap().iter().map(|e| {
            let e = e.as_arr().unwrap();
            format!("{}:{}-{} {}", e[0].as_i64().unwrap(), e[1].as_i64().unwrap(), e[2].as_i64().unwrap(), e[3].as_str().unwrap())
        }).collect();
        let got: Vec<String> = records
            .iter()
            .filter_map(|r| r.correction.as_ref())
            .flat_map(|c| c.get("edits").and_then(|e| e.as_arr()).cloned().unwrap_or_default())
            .map(|e| format!("{}:{}-{} {}", e.get("line").and_then(|x| x.as_i64()).unwrap(), e.get("column").and_then(|x| x.as_i64()).unwrap(),
                e.get("end_column").and_then(|x| x.as_i64()).unwrap(), e.get("replacement").and_then(|x| x.as_str()).unwrap()))
            .collect();
        assert_eq!(got, want, "{records:?}");
    }
}

fortis_testkit::case_tests!("types/fl_final_rules.json", rules_check;
    const_place_push_refused,
    const_place_let_refused_no_correction,
    const_place_owned_argument_refused,
    const_place_return_refused,
    const_place_field_initialiser_refused,
    const_place_part_refused,
    const_place_enum_editable_method_refused,
    const_place_editable_argument_refused,
    const_place_reads_accepted,
    const_place_copy_through_module_constant_accepted,
    module_const_push_still_refused,
    aspect_r_forwarded_into_interval,
    aspect_r_own_parameter_judged,
    aspect_r_forwarded_string_into_int,
    aspect_r_two_levels,
    aspect_r_accepted,
    aspect_callback_specialisation_judged,
    aspect_callback_chain_judged,
    aspect_callback_r_judged,
    aspect_callback_accepted,
    fn_result_count_hides_no_element,
    fn_result_refined_have_element_outside,
    fn_result_count_and_element_within,
    const_cycle_through_interpolation,
    const_cycle_through_associated_interpolation,
    const_interpolation_without_cycle,
    const_cycle_through_derived_default,
    const_cycle_through_nested_derived_defaults,
    const_derived_default_without_cycle,
    type_parameter_takes_no_type_arguments,
    type_parameter_field_takes_no_type_arguments,
    type_parameter_shadowing_a_generic_takes_none,
    generic_owner_constant_in_constant_expression
);
