//! LR 10.6, D-57.3, D-57.10: a runtime failure's text shows its origin's place and its annotations.
use fortis_testkit::Json;

fn check(r: &Json, expect: &Json) {
    let text = |j: Option<&Json>| j.and_then(Json::as_str).unwrap_or("").to_string();
    let origin = r.get("origin").unwrap();
    let line = match origin.get("line") { Some(Json::Int(n)) => *n as u32, _ => 0 };
    let Json::Obj(payload) = r.get("payload").unwrap() else { panic!("payload object") };
    let payload: Vec<(String, String)> = payload.iter().map(|(k, v)| (k.clone(), text(Some(v)))).collect();
    let Json::Arr(notes) = r.get("annotations").unwrap() else { panic!("annotations array") };
    let notes: Vec<String> = notes.iter().map(|n| text(Some(n))).collect();
    let file = text(origin.get("file"));
    let got = fortis_runtime::failure::failure_text(
        &text(r.get("code")),
        &text(origin.get("function")),
        Some((file.as_str(), line)),
        &payload,
        &text(r.get("message")),
        &notes,
    );
    assert_eq!(Json::str(got), *expect);
}

fortis_testkit::case_tests!("runtime/failure_text.json", check;
    lr10_6_text_bare,
    lr10_6_text_placed,
    lr10_6_text_payload_and_message,
    lr10_6_text_two_fields,
    lr10_6_text_annotations_in_order,
    lr10_6_text_unplaced_annotation,
    // a program's control characters are escaped in the text (X-1228, D-1759)
    d1759_newline_in_payload_message_and_note,
    d1759_forged_record_line,
    d1759_other_controls,
    d1759_backslash_and_text_kept,
    // the code and the place too, and U+2028 and U+2029 (X-1295; D-1961, D-1962)
    x1295_code_and_place_escaped,
    x1295_line_separators,
    x1295_unplaced_code_escaped
);

/// X-1295: what a record's text escapes is a control character or a line or paragraph separator, so that no text a
/// program supplies ends a line for a reader that splits on Unicode's line boundaries; everything else is kept.
#[test]
fn text_value_leaves_no_line_boundary() {
    fortis_testkit::forall(|rng| -> String {
        let n = rng.between(0, 11);
        (0..n).map(|_| char::from_u32(rng.between(0, 0x2fff) as u32).unwrap_or('?')).collect()
    }, 2000, None, |text| {
        let text = text.as_str();
        let shown = fortis_runtime::failure::text_value(text);
        assert!(!shown.chars().any(fortis_runtime::failure::escaped), "{text:?} -> {shown:?}");
        // Python's `str.splitlines` boundaries: LF, VT, FF, CR, FS, GS, RS, NEL, U+2028, U+2029
        assert!(!shown.chars().any(|c| matches!(c, '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}')), "{shown:?}");
        if !text.chars().any(fortis_runtime::failure::escaped) {
            assert_eq!(shown, text);
        }
    });
    assert!(!fortis_runtime::failure::escaped('\u{e9}') && !fortis_runtime::failure::escaped('\u{202e}') && !fortis_runtime::failure::escaped('\\'));
}
