//! LR 3.6, 8.1 (D-1758): a record inside a string's interpolation hole is in the source's columns, and so are its
//! correction's edits: applied, E-SYN-014's correction gives a module that parses. The table is shared with the
//! reference's tests/python/parsing/test_hole_positions.py and fortis-fmt's tests/modifier_order.rs.
use fortis_syntax::check::judge_module;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let o = judge_module("example.ft", source);
    let Some(code) = expect.get("code").and_then(|c| c.as_str()) else {
        assert!(o.ok);
        return;
    };
    let int = |k: &str| expect.get(k).unwrap().as_i64().unwrap() as usize;
    assert_eq!((o.code.clone().unwrap_or_default(), o.line, o.col), (code.to_string(), int("line"), int("column")));
    let r = o.records.first().unwrap();
    assert_eq!((r.code.as_str(), r.line, r.column), (code, int("line"), int("column")));
    let edits = r.correction.as_ref().and_then(|c| c.get("edits")).and_then(|e| e.as_arr());
    let Some(Json::Arr(want)) = expect.get("edit") else {
        assert!(edits.is_none());
        return;
    };
    let edits = edits.unwrap();
    assert_eq!(edits.len(), 1);
    let e = &edits[0];
    let n = |k: &str| e.get(k).unwrap().as_i64().unwrap() as usize;
    assert_eq!((n("column") as i64, n("end_column") as i64, e.get("replacement").unwrap().as_str().unwrap()), (want[0].as_i64().unwrap(), want[1].as_i64().unwrap(), want[2].as_str().unwrap()));
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let row: Vec<char> = lines[n("line") - 1].chars().collect();
    lines[n("line") - 1] = row[..n("column") - 1].iter().collect::<String>() + e.get("replacement").unwrap().as_str().unwrap() + &row[n("end_column") - 1..].iter().collect::<String>();
    let fixed = lines.join("\n");
    assert_eq!(fixed, expect.get("fixed").unwrap().as_str().unwrap());
    assert!(judge_module("example.ft", &fixed).ok, "{fixed}");
}

fortis_testkit::case_tests!("parser/hole_positions.json", check;
    hole_after_text,
    hole_after_escape_and_accent,
    repeated_word_in_hole,
    second_hole,
    nested_hole,
    syntax_error_in_hole,
    canonical_hole_accepted
);
