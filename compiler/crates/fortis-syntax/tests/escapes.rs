//! LR 3.6 (D-1911, LANG-03-09): a backslash before a character that 3.6 gives no escape for is the warning E-NAM-014 at
//! that backslash, with a correction that writes the character alone; tests/cases/lexer/escapes.json, which
//! tests/python/lexing/test_escapes.py reads too.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let toks = fortis_syntax::lex(input.as_str().unwrap()).unwrap();
    let records = fortis_syntax::escapes::warnings("a.ft", &toks);
    let got: Vec<Json> = records
        .iter()
        .map(|r| Json::Arr(vec![Json::Int(r.line as i64), Json::Int(r.column as i64), r.fields.get("name").cloned().unwrap(), r.fields.get("candidates").cloned().unwrap()]))
        .collect();
    assert_eq!(&Json::Arr(got), expect);
    for r in &records {
        assert_eq!((r.code.as_str(), r.severity), ("E-NAM-014", "warning"));
    }
}

fortis_testkit::case_tests!("lexer/escapes.json", check;
    unknown_escapes,
    every_escape_3_6_gives,
    raw_string_has_none,
    a_holes_string,
    after_a_backslash,
    a_raw_string_in_a_hole,
    a_fenced_blocks_hole
);
