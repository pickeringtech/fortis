//! D-2369: a list's element at a literal index is a place (LR 7.2), so an owned position asks the marker of it that it
//! asks of a field path (LR 7.5); its correction parses and, applied, leaves the program with no record. The rows are
//! shared with tests/python/ownership/test_element_markers.py.
use fortis_testkit::Json;

fn records(source: &str) -> Vec<fortis_diag::Record> {
    let parsed = fortis_syntax::parse_module(source).unwrap();
    fortis_types::check::check_parsed(&parsed, "elements.ft")
}

/// The source with one correction edit applied (lines and columns from 1, the end column exclusive).
fn apply(source: &str, edit: &Json) -> String {
    let at = |k: &str| edit.get(k).and_then(Json::as_i64).unwrap() as usize;
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let line: Vec<char> = lines[at("line") - 1].chars().collect();
    let before: String = line[..at("column") - 1].iter().collect();
    let after: String = line[at("end_column") - 1..].iter().collect();
    lines[at("line") - 1] = format!("{before}{}{after}", edit.get("replacement").and_then(Json::as_str).unwrap());
    lines.join("\n")
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let found = records(source);
    let mut actual: Vec<_> = found.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{found:?}");
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(found.iter().any(|r| r.message.contains(message)), "{found:?}");
    }
    let Some(replacement) = expect.get("replacement") else { return };
    let own: Vec<_> = found.iter().filter(|r| r.code == "E-OWN-001").collect();
    let Some(replacement) = replacement.as_str() else {
        assert!(own.iter().all(|r| r.correction.is_none()), "{own:?}");
        return;
    };
    let edits = own[0].correction.as_ref().and_then(|c| c.get("edits")).and_then(Json::as_arr).unwrap();
    assert_eq!(edits.len(), 1, "{own:?}");
    assert_eq!(edits[0].get("replacement").and_then(Json::as_str), Some(replacement));
    let fixed = apply(source, &edits[0]);
    assert!(records(&fixed).is_empty(), "{fixed}\n{:?}", records(&fixed));
}

fortis_testkit::case_tests!("ownership/element_markers.json", check;
    let_copyable,
    let_not_copyable,
    let_field,
    let_nested,
    let_self_field,
    let_noalloc,
    return_copyable,
    return_not_copyable,
    expression_body,
    generic_element,
    owned_argument,
    owned_argument_not_copyable,
    variadic_argument,
    field_initialiser,
    tuple_element,
    record_element,
    editable_argument,
    editable_argument_trivial,
    assignment,
    give,
    destructure,
    coalesce_owned,
    closure_return,
    owned_self_receiver,
    owned_self_receiver_not_copyable,
    editable_self_receiver_immutable,
    marked_forms,
    trivial_element,
    function_element,
    optional_function_element,
    variable_index,
    view_element,
    read_positions,
    receivers_kept,
    variable_let,
    variable_let_not_copyable,
    variable_field,
    variable_owned_argument,
    variable_editable_argument,
    variable_return,
    variable_complex_index,
    variable_marked_unproved,
    variable_assignment,
    variable_capture,
    variable_loan_conflict,
    variable_marked_forms,
    marked_element_receivers,
    marked_element_receiver_immutable
);
