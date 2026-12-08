//! LR 6.10 (D-2057): a codec diagnostic names an integer past every native type by its value's canonical text, as the
//! interpreter formats the integer it parsed: no `+`, no leading zeros, `0` unsigned. The VM and native code write it
//! with `fortis_runtime::json::integer_text`; the interpreter's `str(int(text))` reads the same table,
//! tests/cases/codec/integer_text.json, in tests/python/evaluation/test_v08p5_runtime_fixes.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let text = input.get("text").and_then(Json::as_str).unwrap();
    assert_eq!(fortis_runtime::json::integer_text(text), expect.as_str().unwrap());
}

fortis_testkit::case_tests!("codec/integer_text.json", check;
    leading_zeros,
    negative_leading_zeros,
    plus_sign,
    plus_leading_zeros,
    canonical,
    negative_canonical,
    zero,
    zeros,
    negative_zero,
    negative_zeros,
    plus_zero,
    one_after_zeros,
    ten,
);

/// The wire rule's message names the same text (D-2057): a number past the IEEE-safe range written with leading zeros.
#[test]
fn the_wire_message_names_the_value() {
    let e = fortis_runtime::json::int_from_number(None, "-000170141183460469231731687303715884105729").unwrap_err();
    assert_eq!(e.detail, "-170141183460469231731687303715884105729 is beyond the IEEE-safe range, so it is written as a string");
    let e = fortis_runtime::json::int_from_number(Some(9007199254740993), "0009007199254740993").unwrap_err();
    assert_eq!(e.detail, "9007199254740993 is beyond the IEEE-safe range, so it is written as a string");
}
