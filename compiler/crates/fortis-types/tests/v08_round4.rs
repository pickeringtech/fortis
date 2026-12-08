//! v0.8 review round 4's checker rules (stream P5-checkers), the table shared with
//! tests/python/typing_rules/test_v08_round4.py: a probe activation shares the module's tree and name counts, so a
//! correction made while typing a lambda, an enum operand or a generic body's storage does not crash (D-2050); a
//! member written on a temporary whose type arguments nothing fixed is E-TYP-160 at the member (LR 6.10; D-2051); a
//! use in an interpolation hole is a use, for the corrections that must not break one (D-2052); and `Failure(…)`
//! records keep their own spans, the module declaring each error name once (LR 10.3; D-2053).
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

/// The record codes; every record as `code@line:column`, in order; where the row names them, every correction's
/// replacement in record order and a message fragment; and with `applied`, the program with every correction
/// applied checks with no record.
fn round4_check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let records = records_of(source);
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(want) = expect.get("records") {
        let want: Vec<&str> = want.as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        let got: Vec<String> = records.iter().map(|r| format!("{}@{}:{}", r.code, r.line, r.column)).collect();
        assert_eq!(got, want, "{records:?}");
    }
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

mod v08_round4 {
    use super::*;
    fortis_testkit::case_tests!("types/v08_round4.json", round4_check;
        failure_in_lambda_body,
        failure_in_lambda_argument,
        failure_in_enum_operand,
        failure_in_generic_storage_probe,
        method_of_unfixed_temporary,
        method_of_unfixed_function_result,
        missing_method_of_unfixed_temporary,
        field_of_unfixed_temporary,
        optional_member_of_unfixed_temporary,
        outcome_failure_method,
        outcome_failure_discarded_map,
        member_of_unfixed_binding_once,
        member_of_written_type_arguments,
        member_of_fixed_temporary,
        try_withheld_for_hole_use,
        move_withheld_for_hole_use,
        move_offered_after_hole_use,
        failure_name_taken_in_hole,
        failure_declared_once,
        failure_two_on_one_line,
        failure_same_name_other_code
    );
}

/// `with_hole_tokens` puts each hole's tokens after its string token, at their places in the file, a hole's own holes
/// included (D-2052).
#[test]
fn hole_tokens_follow_their_string() {
    let toks = fortis_syntax::lexer::lex("let s = \"a ${f(x)} ${\"${y}\"}\"\n").unwrap();
    let all = fortis_types::typer::expr::with_hole_tokens(toks.iter());
    let lower: Vec<(String, usize, usize)> = all.iter().filter(|t| t.kind == fortis_syntax::lexer::Kind::Lower).map(|t| (t.text.clone(), t.line, t.col)).collect();
    assert_eq!(lower, vec![("s".to_string(), 1, 5), ("f".to_string(), 1, 14), ("x".to_string(), 1, 16), ("y".to_string(), 1, 25)]);
}
