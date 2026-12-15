//! v0.8 review rounds 2 and 3's checker rules (streams K9 and K10), each table shared with
//! tests/python/typing_rules/test_v08_round2.py:
//! `Array.set`'s index proof (LR 6.7; D-1891), the length facts an element write keeps (LR 6.3; D-1892), `Instant`
//! outside `Comparable` (LR 6.10; D-1896), and corrections that fix the program they are offered for (D-1893, D-1894,
//! D-1895): each row's corrections, applied, give a program both checkers accept. Round 3 (K10): a correction is
//! withheld where applying it adds a record (D-2012), an edit is spliced from the source (D-2013), `Failure(…)` has no
//! constructor (D-2015), and in types/v08_round3.json an optional outcome built from its expected type (D-2011), an
//! index below several collections (D-2014) and a failure's case named as written (D-2016).
use fortis_testkit::Json;

/// The source with every edit applied, the last first, as an agent applies a record's correction.
fn apply_edits(source: &str, edits: &[(usize, usize, usize, String)]) -> String {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut sorted = edits.to_vec();
    sorted.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
    for (line, column, end, replacement) in sorted {
        let chars: Vec<char> = lines[line - 1].chars().collect();
        let head: String = chars[..column - 1].iter().collect();
        let tail: String = chars[end - 1..].iter().collect();
        lines[line - 1] = format!("{head}{replacement}{tail}");
    }
    lines.join("\n")
}

fn records_of(source: &str) -> Vec<fortis_diag::Record> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed(&parsed, "rules.ft")
}

/// The record codes; where the row names them, every correction's replacement in record order and a message
/// fragment; and with `applied`, the program with every correction applied checks with no record.
fn rules_check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let records = records_of(source);
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    let edits: Vec<(usize, usize, usize, String)> = records
        .iter()
        .filter_map(|r| r.correction.as_ref())
        .flat_map(|c| c.get("edits").and_then(|e| e.as_arr()).cloned().unwrap_or_default())
        .map(|e| {
            let n = |k: &str| e.get(k).and_then(|x| x.as_i64()).unwrap() as usize;
            (n("line"), n("column"), n("end_column"), e.get("replacement").and_then(|x| x.as_str()).unwrap().to_string())
        })
        .collect();
    if let Some(want) = expect.get("replacements") {
        let want: Vec<&str> = want.as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        let got: Vec<&str> = edits.iter().map(|e| e.3.as_str()).collect();
        assert_eq!(got, want, "{records:?}");
    }
    if let Some(fragment) = expect.get("message").and_then(|m| m.as_str()) {
        assert!(records.iter().any(|r| r.message.contains(fragment)), "{records:?}");
    }
    if expect.get("applied").and_then(|a| a.as_bool()).unwrap_or(false) {
        let fixed = apply_edits(source, &edits);
        let after = records_of(&fixed);
        assert!(after.is_empty(), "{fixed}\n{after:?}");
    }
}

mod array_set_index {
    use super::*;
    fortis_testkit::case_tests!("types/array_set_index.json", rules_check;
        set_literal_in_range,
        set_literal_out_of_range,
        set_negative_literal,
        set_unproved_variable,
        set_upper_bound_only,
        set_lower_bound_only,
        set_call_result,
        set_count_itself,
        set_proved_by_test,
        set_twice_under_one_test,
        set_in_else_of_bound,
        set_in_ranged_loop,
        set_refined_index,
        set_refined_index_too_wide,
        set_field_array_proved,
        set_field_array_unproved,
        set_hex_capacity,
        set_test_of_other_array,
        list_set_unchanged,
        read_unchanged,
        read_after_set,
        index_rewritten
    );
}

mod index_facts {
    use super::*;
    fortis_testkit::case_tests!("types/index_facts.json", rules_check;
        two_writes_under_one_test,
        swap_under_one_test,
        variable_read_after_write,
        variable_read_after_literal_write,
        fixed_list_writes_nested_tests,
        compound_writes_under_one_test,
        field_list_writes,
        whole_list_assignment_discards,
        push_discards,
        pop_discards,
        editable_loan_discards,
        holder_assignment_discards
    );
}

mod instant_order {
    use super::*;
    fortis_testkit::case_tests!("types/instant_order.json", rules_check;
        instant_less_refused,
        instant_compare_refused,
        instant_bound_refused,
        instant_equality_accepted,
        duration_order_accepted,
        timestamp_order_accepted,
        money_compare_refused
    );
}

mod applied_corrections {
    use super::*;
    fortis_testkit::case_tests!("diagnostics/applied_corrections.json", rules_check;
        fixed_map_write_in_try,
        fixed_map_write_outside_try,
        fixed_map_write_in_test,
        map_write,
        map_read_where_optional_expected,
        map_read_where_value_expected,
        map_read_unannotated_binding,
        decimal_operator_in_try,
        decimal_operator_outside_try,
        decimal_operator_in_hole,
        decimal_operand_in_region,
        decimal_operand_outside_region,
        decimal_operand_in_hole,
        decimal_operand_in_test,
        decimal_compound_in_try,
        decimal_compound_outside_try,
        int_compound_outside_try,
        decimal_literal_in_hole,
        decimal_literal_in_nested_hole,
        decimal_literal_in_second_hole,
        decimal_literal_too_large_in_hole,
        or_fail_outside_try,
        fail_outside_try,
        or_fail_in_recovers,
        or_fail_in_lambda,
        editable_marker,
        copy_marker,
        move_marker,
        outcome_statement_in_try,
        outcome_value_statement_in_try,
        outcome_statement_outside_try,
        unused_value_discarded,
        return_removed_from_defer,
        int_operator_checked,
        missing_arm_added,
        misspelled_name_renamed,
        closure_kind_strengthened,
        fail_in_woven_hook,
        try_withheld_when_called,
        try_withheld_for_interface_method,
        try_withheld_for_function_value,
        try_withheld_when_recursive,
        try_withheld_when_exported,
        try_offered_for_method,
        move_of_reused_local_copies,
        move_in_loop_copies,
        move_of_captured_local_copies,
        move_of_reused_field_copies,
        move_of_reused_local_in_noalloc,
        move_of_reused_uncopyable_local,
        copy_of_copyable_instantiation,
        move_of_last_use_moves,
        binding_of_reused_local_copies,
        editable_withheld_on_read_parameter,
        editable_withheld_on_let,
        editable_offered_on_let_mut,
        fixed_map_write_of_wrong_value,
        fixed_map_write_of_wrong_key,
        map_write_of_string_value,
        checked_operation_keeps_string_operand,
        checked_operation_keeps_operand_spelling,
        decimal_operator_keeps_string_operand,
        failure_constructed_declares_error,
        failure_constructed_in_outcome,
        failure_constructed_name_taken,
        failure_constructed_from_binding,
        failure_constructed_with_bad_code,
        async_withheld_when_called,
        async_offered_when_unused,
        recovers_withheld_for_interface_method,
        recovers_withheld_for_function_value,
        recovers_withheld_for_passed_lambda,
        recovers_offered_for_bound_lambda
    );
}

mod v08_round3 {
    use super::*;
    fortis_testkit::case_tests!("types/v08_round3.json", rules_check;
        optional_outcome_failure_bound,
        optional_outcome_failure_returned,
        nested_optional_outcome_failure,
        optional_outcome_failure_field,
        optional_outcome_failure_pushed,
        optional_outcome_failure_argument,
        optional_outcome_failure_in_tuple,
        unfixed_outcome_failure,
        optional_outcome_failure_dropped,
        index_below_two_arrays,
        index_below_two_arrays_reversed,
        index_below_three_arrays,
        index_below_two_lists,
        index_below_one_list_after_pop,
        index_below_either_list_unproved,
        index_below_list_on_both_paths,
        index_below_longer_array_only,
        index_below_nested_tests,
        failure_case_named_as_written
    );
}
