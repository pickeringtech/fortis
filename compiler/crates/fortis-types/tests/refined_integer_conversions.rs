//! D-2960: a refined integer whose interval the expected integer type's range does not contain, `Int<0..1000>` where
//! a `UInt8` is expected, is E-TYP-040 (LR 6.13), at an argument, an initialiser, an assigned or returned value and a
//! constructor's field alike; in a `try` function the record's correction converts it (`a as UInt8 or fail`), and the
//! corrected program checks. A refinement within the range, or narrowed into it by a test, widens. Shared with
//! tests/python/typing_rules/test_refined_integer_conversions.py.
use fortis_diag::Record;
use fortis_testkit::Json;

fn records(source: &str) -> Vec<Record> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed(&parsed, "narrowing.ft")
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
    let replacements: Vec<&str> = expect.get("replacement").and_then(Json::as_str).into_iter().collect();
    if replacements.is_empty() {
        assert!(corrections.is_empty(), "{found:?}");
        return;
    }
    assert_eq!(corrections.len(), 1, "{found:?}");
    let edits = corrections[0].get("edits").unwrap().as_arr().unwrap();
    assert_eq!(edits.iter().map(|e| e.get("replacement").and_then(Json::as_str).unwrap()).collect::<Vec<_>>(), replacements);
    let fixed = apply(source, edits);
    assert!(records(&fixed).is_empty(), "{fixed}: {:?}", records(&fixed));
}

fortis_testkit::case_tests!("types/refined_integer_conversions.json", check;
    argument,
    argument_named,
    argument_punned_after_a_named_one,
    let_with_declared_type,
    assigned,
    returned,
    result_of_an_expression_body,
    field,
    field_punned,
    operand_parenthesised,
    checked_region_into_int,
    signed_into_uint32,
    outside_try_no_correction,
    lambda_no_correction,
    widened_argument,
    widened_let,
    widened_return,
    widened_field,
    widened_uint64_into_int,
    narrowed_by_a_test,
    converted,
    optional_result,
    optional_result_in_try,
    tuple_element,
    record_field,
    optional_class_field,
    list_element,
    widened_optional,
    deferred_no_correction,
    literal_out_of_range_stays_a_refinement_finding,
);
