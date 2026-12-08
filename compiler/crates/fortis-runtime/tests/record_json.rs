//! X-1295 (LR 10.3; D-1962): every runtime record's JSON line is the interpreter's (`json.dumps(record,
//! sort_keys=True)`), byte for byte, on the VM and natively: keys sorted at every level and every character outside
//! printable ASCII a `\u` escape, so a line or paragraph separator, a C1 control or any other character never ends the
//! record's line. tests/cases/runtime/record_json.json is the arbiter, shared with tests/python/runtime_edges.
use fortis_testkit::Json;

fn check(record: &Json, expect: &Json) {
    let line = fortis_runtime::records::json_line(record);
    assert_eq!(Json::str(&line), *expect);
    assert!(line.is_ascii() && !line.contains('\n'), "{line}");
}

fortis_testkit::case_tests!("runtime/record_json.json", check;
    log_line_separators,
    failure_controls,
    astral_and_bidi,
    numbers_and_nesting
);

/// The string rule written to a byte sink (native code's records) and to a `String` gives the same text.
#[test]
fn one_string_rule_for_every_sink() {
    fortis_testkit::forall(|rng| -> String {
        let n = rng.between(0, 11);
        (0..n).map(|_| char::from_u32(rng.between(0, 0x10ffff) as u32).unwrap_or('\u{2028}')).collect()
    }, 2000, None, |text| {
        let mut built = String::new();
        fortis_runtime::telemetry::json_str(&mut built, text);
        let mut streamed = String::new();
        fortis_runtime::telemetry::write_json_str(&mut streamed, text).unwrap();
        assert_eq!(built, streamed);
        assert!(built.is_ascii(), "{built}");
        assert_eq!(Json::parse(&built).unwrap(), Json::str(text.as_str()));
    });
}
