//! D-1805: RFC 8259's number grammar, `json::number_ok`, which the VM's and native code's JSON readers share. A row
//! whose text is one bare number is judged by the grammar alone; the whole table is read by fortis-vm's and
//! fortis-native's tests/json_numbers.rs and tests/python/json_wire/test_numbers.py too.
use fortis_runtime::json;
use fortis_testkit::Json;

#[test]
fn every_bare_number_row_by_the_grammar() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("json/numbers.json") {
        let text = row.input.get("text").and_then(Json::as_str).unwrap();
        if text.starts_with(['[', '{']) {
            continue;
        }
        let want = row.expect.get("ok").is_some();
        if json::number_ok(text) != want {
            failed.push(format!("{}: {}, expected {want}", row.name, !want));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
