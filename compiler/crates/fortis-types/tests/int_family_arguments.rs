//! D-2516: a checked operation of `Int` or a sized type takes an argument of an integer type whose range its type
//! contains, which widens as at any call, and refuses any other with E-TYP-040 (LR 6.4, 6.13); in a `try` function the
//! first record's correction converts each refused argument (`a as Int or fail`), and the corrected program checks.
//! Shared with tests/python/typing_rules/test_int_family_arguments.py.
use fortis_diag::Record;
use fortis_testkit::Json;

fn records(source: &str) -> Vec<Record> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed(&parsed, "family.ft")
}

/// The source with each edit (on one line, as these are) applied, the last first.
fn apply(source: &str, edits: &[Json]) -> String {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut edits: Vec<(usize, usize, usize, String)> = edits
        .iter()
        .map(|e| {
            let n = |k: &str| e.get(k).and_then(Json::as_i64).unwrap() as usize;
            (n("line"), n("column"), n("end_column"), e.get("replacement").and_then(Json::as_str).unwrap().to_string())
        })
        .collect();
    edits.sort();
    for (line, column, end, replacement) in edits.into_iter().rev() {
        let chars: Vec<char> = lines[line - 1].chars().collect();
        lines[line - 1] = chars[..column - 1].iter().collect::<String>() + &replacement + &chars[end - 1..].iter().collect::<String>();
    }
    lines.join("\n")
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let found = records(source);
    let mut actual: Vec<_> = found.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{found:?}");
    let corrections: Vec<&Json> = found.iter().filter_map(|r| r.correction.as_ref()).collect();
    let replacements: Vec<&str> = expect.get("replacements").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    if replacements.is_empty() {
        assert!(corrections.is_empty(), "{found:?}");
        return;
    }
    assert_eq!(corrections.len(), 1, "{found:?}");
    assert!(found[0].correction.is_some(), "the first record carries it: {found:?}");
    let edits = corrections[0].get("edits").unwrap().as_arr().unwrap();
    assert_eq!(edits.iter().map(|e| e.get("replacement").and_then(Json::as_str).unwrap()).collect::<Vec<_>>(), replacements);
    let fixed = apply(source, edits);
    assert!(records(&fixed).is_empty(), "{fixed}: {:?}", records(&fixed));
}

fortis_testkit::case_tests!("types/int_family_arguments.json", check;
    int_add_uint64_both,
    int_sub_uint_first,
    int_mul_uint64_second,
    int_div_uint64_first,
    int_rem_uint_both,
    int_shift_left_uint64,
    int_shift_right_uint,
    int64_add_uint64_same_as_int,
    int32_mul_int_first,
    uint8_add_int8_first,
    argument_call_spelled_as_written,
    argument_handled_outcome_parenthesised,
    outside_try_no_correction,
    lambda_no_correction,
    int_add_int32_uint8_widen,
    int_mul_uint32_uint16_widen,
    int_sub_refined_uint64_fits,
    int_add_converted_arguments,
    int64_add_int_same_type,
    named_arguments_bound_by_name,
    named_arguments_accepted,
    punned_argument_keeps_its_name,
    deferred_no_correction,
    abs_uint64,
    pow_uint64,
);
