//! LR 3.2; D-1096: a source is judged as a module, then as a function body wrapped in `{ `; the interpretation that
//! got further is reported, in the source's own columns, so the wrapper's two columns never move a first-line record.
//! A body reading that stops on a declaration head reports the module reading (D-57.8); a call-site `try` has its own
//! message (D-57.10); both checkers give one `found_token` (D-57.7).
use fortis_syntax::check::judge;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let o = judge("example.ft", input.as_str().unwrap());
    assert!(!o.ok);
    let want = (
        expect.get("code").unwrap().as_str().unwrap().to_string(),
        expect.get("line").unwrap().as_i64().unwrap() as usize,
        expect.get("column").unwrap().as_i64().unwrap() as usize,
    );
    assert_eq!((o.code.clone().unwrap_or_default(), o.line, o.col), want);
    let first = o.records.first().map(|r| (r.code.clone(), r.line, r.column));
    assert_eq!(first, Some(want));
    let record = o.records.first().unwrap();
    if let Some(found) = expect.get("found_token") {
        assert_eq!(record.fields.get("found_token").and_then(|f| f.as_str()), found.as_str());
    }
    if let Some(message) = expect.get("message") {
        assert_eq!(Some(record.message.as_str()), message.as_str());
    }
    if let Some(form) = expect.get("form") {
        assert_eq!(Some(o.form), form.as_str());
    }
}

fortis_testkit::case_tests!("parser/judged_positions.json", check;
    prefixed_application_head,
    statement_error_first_line,
    statement_error_second_line,
    module_error_first_line,
    statement_before_declaration,
    statement_error_before_declaration,
    call_site_try,
    call_site_try_type_name,
    call_site_try_await,
    try_before_literal_keeps_generic_message,
    interpolated_await
);
