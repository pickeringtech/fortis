//! v1.0 stream KC's checker rules, each table shared with tests/python/typing_rules/test_kc_constants.py: an associated
//! constant of a class or an enum is typed, folded, cycle-checked and visibility-checked as a module constant is, and
//! read only as `Type.name` (LR 5.1, 9.3, 4.4; X-1317, X-1318; D-2070 to D-2073).
use fortis_testkit::Json;

/// The record codes, and where the row names them, a message fragment and every correction's edits in record order as
/// [line, column, end column, replacement] (tests/python/typing_rules/test_kc_constants.py's `constants_check`).
fn constants_check(input: &Json, expect: &Json) {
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

fortis_testkit::case_tests!("types/kc_constants.json", constants_check;
    untyped_class_const_string_as_int,
    untyped_enum_const_into_range,
    untyped_const_folds_typed_one,
    annotated_const_folds_in_constant,
    untyped_const_aspect_argument,
    untyped_consts_accepted,
    untyped_list_const_as_string,
    generic_class_const_typed,
    through_value_class,
    through_self_class_method,
    through_self_enum_method,
    through_path_of_fields,
    through_call_result_no_correction,
    through_spaced_receiver_no_correction,
    through_value_interface_constant,
    through_type_accepted,
    cycle_module,
    cycle_class,
    cycle_enum,
    cycle_self,
    cycle_untyped,
    cycle_module_class_enum,
    cycle_through_record_and_parens,
    chain_without_cycle_accepted,
    depends_on_cycle,
    private_const_in_own_module_accepted,
    exported_const_names_private_type,
    exported_untyped_const_names_private_type,
    private_const_private_type_accepted,
    cycle_through_derived_default,
    cycle_through_constructor_default,
    constructor_given_field_breaks_no_cycle,
    constant_field_read_refused,
    through_self_in_mixin_no_correction
);
