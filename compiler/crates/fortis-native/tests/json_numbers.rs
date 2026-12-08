//! D-1805: native code's JSON reader takes a number only as RFC 8259 writes it (fortis-runtime's `json::number_ok`),
//! so `01`, `00`, `+1`, `1.` and `.5` are `codec.invalid` (Platform 4.5) in the canonical text, the codecs' JSON and a
//! request body alike. The shared table tests/cases/json/numbers.json is read by fortis-vm's and fortis-runtime's
//! tests/json_numbers.rs and tests/python/json_wire/test_numbers.py too.
use fortis_testkit::Json;

#[test]
fn every_number_row_natively() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("json/numbers.json") {
        let text = row.input.get("text").and_then(Json::as_str).unwrap();
        let got = fortis_native::codec::parse_text(text).err().map(|e| e.code);
        let want = row.expect.get("error").and_then(Json::as_str);
        if got != want {
            failed.push(format!("{}: {got:?}, expected {want:?}", row.name));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
