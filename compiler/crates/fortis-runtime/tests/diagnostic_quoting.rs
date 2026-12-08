//! LR 6.10 (D-2004): a codec diagnostic names a text quoted as the canonical text writes a string, on every backend.
//! The VM and native code quote with `fortis_runtime::json::quoted`; the interpreter's `codec.quoted` reads the same
//! table, tests/cases/codec/diagnostic_quoting.json, in tests/python/evaluation/test_v08r11_runtime_fixes.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let text = input.get("text").and_then(Json::as_str).unwrap();
    assert_eq!(fortis_runtime::json::quoted(text), expect.as_str().unwrap());
}

fortis_testkit::case_tests!("codec/diagnostic_quoting.json", check;
    plain,
    empty,
    double_quote,
    single_quote,
    backslash,
    newline,
    carriage_return,
    tab,
    backspace,
    form_feed,
    other_control,
    unit_separator,
    delete_is_kept,
    accented,
    astral,
    line_separator_kept,
);
