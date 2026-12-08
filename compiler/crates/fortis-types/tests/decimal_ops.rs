use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort(); actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
    if let Some(fields) = expect.get("fields") {
        assert_eq!(Json::Obj(records[0].fields.clone()), *fields);
    }
    if let Some(message) = expect.get("message").and_then(Json::as_str) {
        assert!(records.iter().any(|r| r.message.contains(message)), "{records:?}");
    }
    if let Some(wanted) = expect.get("correction").and_then(Json::as_str) {
        let edit = &records[0].correction.as_ref().unwrap().get("edits").unwrap().as_arr().unwrap()[0];
        let replacement = edit.get("replacement").unwrap().as_str().unwrap();
        assert!(replacement.contains(wanted), "{edit:?}");
        if let Some(exact) = expect.get("replacement").and_then(Json::as_str) {
            assert_eq!(replacement, exact);
        }
        let n = |key| edit.get(key).unwrap().as_i64().unwrap() as usize;
        let mut lines: Vec<_> = source.lines().map(String::from).collect();
        let chars: Vec<_> = lines[n("line") - 1].chars().collect();
        lines[n("line") - 1] = chars[..n("column") - 1].iter().collect::<String>() + replacement + &chars[n("end_column") - 1..].iter().collect::<String>();
        let fixed = lines.join("\n") + "\n";
        let parsed = fortis_syntax::parse_module(&fixed).unwrap();
        let after = fortis_types::check::check_parsed(&parsed, "mopup.ft");
        assert!(after.is_empty(), "{fixed}: {after:?}");
    }

}

fortis_testkit::case_tests!("types/decimal_ops.json", check;
    add,
    add_outside,
    sub,
    sub_outside,
    mul,
    mul_outside,
    div,
    div_outside,
    rem,
    rem_outside,
    literal,
    integer_literal,
    integer_operand,
    integer_left,
    converted,
    mixed_regions,
    precedence,
    unary,
    unary_in_region,
    unary_handler,
    left_shift,
    right_shift,
    implied,
    failure_assertion,
    lambda_boundary,
    call_boundary,
    noalloc,
    integer_expression_left,
    integer_expression_right,
    integer_field,
    integer_call,
    integer_negated,
    decimal_fields_outside,
    property_implied
);
