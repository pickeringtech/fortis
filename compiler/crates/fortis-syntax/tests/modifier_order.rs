//! LR 8.1 (D-59.4): single-word modifiers parse in any order; another order than the canonical one, or a word written
//! twice, is E-SYN-014 at the first word out of place, with a correction that writes them in canonical order.
use fortis_syntax::check::judge;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let o = judge("example.ft", source);
    assert!(!o.ok);
    let num = |k: &str| expect.get(k).unwrap().as_i64().unwrap() as usize;
    let text = |k: &str| expect.get(k).unwrap().as_str().unwrap().to_string();
    assert_eq!((o.code.clone().unwrap_or_default(), o.line, o.col), (text("code"), num("line"), num("column")));
    assert_eq!(o.records.len(), 1);
    let r = &o.records[0];
    assert_eq!(r.rule, "LANG-08-01");
    assert_eq!(r.message, text("message"));
    assert_eq!(r.fields.get("found_token"), Some(&Json::str(&text("found"))));
    assert_eq!(r.fields.get("expected_tokens"), Some(&Json::Arr(vec![Json::str(&text("canonical"))])));
    let c = r.correction.as_ref().unwrap();
    let Some(Json::Arr(edits)) = c.get("edits") else { panic!("edits") };
    let e = &edits[0];
    let at = |k: &str| match e.get(k) { Some(Json::Int(n)) => *n as usize, _ => panic!("{k}") };
    let want: Vec<usize> = match expect.get("edit") { Some(Json::Arr(v)) => v.iter().map(|x| x.as_i64().unwrap() as usize).collect(), _ => panic!("edit") };
    assert_eq!(vec![at("line"), at("column"), at("end_line"), at("end_column")], want);
    assert_eq!(e.get("replacement"), Some(&Json::str(&text("canonical"))));
    // the formatter writes the same order, and the result is judged canonical
    let fixed = fortis_fmt_free_canonical(source, &want, &text("canonical"));
    assert!(judge("example.ft", &fixed).ok, "{fixed}");
}

/// The correction applied (the formatter's own rewrite is tested in fortis-fmt).
fn fortis_fmt_free_canonical(source: &str, edit: &[usize], replacement: &str) -> String {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let row: Vec<char> = lines[edit[0] - 1].chars().collect();
    lines[edit[0] - 1] = row[..edit[1] - 1].iter().collect::<String>() + replacement + &row[edit[3] - 1..].iter().collect::<String>();
    lines.join("\n")
}

#[test]
fn the_canonical_order_is_accepted() {
    assert!(judge("example.ft", "export trusted pure noalloc async try recovers func f() Int\n").ok);
}

fortis_testkit::case_tests!("parser/modifier_order.json", check;
    two_words_reversed,
    a_word_written_twice,
    contracts_stay_first,
    three_words_reordered,
    recovers_before_try,
    function_type
);
