//! D-1162: native code's JSON decoder reads at most fortis-runtime's `json::MAX_NESTING` levels of arrays and objects,
//! and a deeper text is `codec.invalid`, not a recursion as deep as the text, which overflowed a server's stack and
//! ended the process. The shared table tests/cases/json/nesting.json is read by fortis-vm's tests/json_nesting.rs and
//! tests/python/json_wire/test_nesting.py too.
use fortis_testkit::Json;

/// The row's text: its prefix, `depth` openings, its inner text, `depth` closings and its suffix.
fn text(input: &Json) -> String {
    let s = |k: &str| input.get(k).and_then(Json::as_str).unwrap().to_string();
    let depth = input.get("depth").and_then(Json::as_i64).unwrap() as usize;
    format!("{}{}{}{}{}", s("prefix"), s("open").repeat(depth), s("inner"), s("close").repeat(depth), s("suffix"))
}

#[test]
fn every_nesting_row_natively() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("json/nesting.json") {
        let got = fortis_native::codec::parse_text(&text(&row.input)).err().map(|e| e.code);
        let want = row.expect.get("error").and_then(Json::as_str);
        if got != want {
            failed.push(format!("{}: {got:?}, expected {want:?}", row.name));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
