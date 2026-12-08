//! LR 0, 4.2 (D-1731, D-1756): `check` reads a file as a module, and only as a module, on both checkers: a file of
//! statements alone is E-SYN-000 at its first statement, whatever the statements hold (a lambda's modifiers out of
//! order included). The syntax runner's `judge` still reads the corpus's statement examples as a function body. The
//! table is shared with the reference's tests/python/parsing/test_file_reading.py.
use fortis_syntax::check::{judge, judge_module};
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let int = |j: &Json, k: &str| j.get(k).unwrap().as_i64().unwrap() as usize;
    let text = |j: &Json, k: &str| j.get(k).unwrap().as_str().unwrap().to_string();
    let o = judge_module("example.ft", source);
    match expect.get("check").unwrap() {
        Json::Null => {
            assert!(o.ok, "{:?}", o.records.first().map(|r| &r.message));
            assert!(o.records.is_empty());
            assert_eq!(o.form, "module");
        }
        want => {
            assert!(!o.ok);
            assert_eq!((o.code.clone().unwrap_or_default(), o.line, o.col), (text(want, "code"), int(want, "line"), int(want, "column")));
            let r = o.records.first().unwrap();
            assert_eq!((r.code.clone(), r.line, r.column), (text(want, "code"), int(want, "line"), int(want, "column")));
            assert_eq!(r.fields.get("found_token").and_then(|f| f.as_str()), Some(text(want, "found_token").as_str()));
        }
    }
    let o = judge("example.ft", source);
    let want = expect.get("judge").unwrap();
    assert_eq!(o.ok, matches!(want.get("ok"), Some(Json::Bool(true))));
    if o.ok {
        assert_eq!(o.form, text(want, "form"));
    } else {
        assert_eq!((o.code.clone().unwrap_or_default(), o.line, o.col), (text(want, "code"), int(want, "line"), int(want, "column")));
    }
}

fortis_testkit::case_tests!("parser/file_reading.json", check;
    statements_alone,
    statements_with_misordered_lambda,
    misordered_lambda_after_a_statement,
    repeated_lambda_modifier_in_statements,
    expression_statement_alone,
    statement_before_declaration,
    misordered_head_after_statement,
    misordered_head_in_module,
    misordered_lambda_in_module,
    empty_file,
    comment_only
);
