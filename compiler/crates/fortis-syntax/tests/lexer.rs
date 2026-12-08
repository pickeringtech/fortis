use fortis_syntax::lexer::{lex, Kind};
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let actual = Json::Arr(
        lex(input.as_str().unwrap())
            .unwrap()
            .iter()
            .filter(|t| t.kind != Kind::Eof)
            .map(|t| Json::Arr(vec![Json::str(t.kind.as_str()), Json::str(&t.text)]))
            .collect(),
    );
    assert_eq!(&actual, expect);
}

fortis_testkit::case_tests!("lexer/tokens.json", check;
    integer_zero,
    integer_decimal,
    integer_groups,
    integer_hex,
    integer_binary,
    integer_octal,
    float_fraction,
    float_exponent,
    float_signed_exponent,
    float32_suffix,
    decimal_integer,
    decimal_fraction,
    boolean_and_null,
    string_empty,
    string_unicode,
    string_escapes,
    string_interpolation,
    raw_string,
    byte_string,
    duration_units,
    declaration_keywords,
    control_keywords,
    integer_member,
    keyword_member,
    state_is_a_name,
    head_prefixes_are_names
);

#[test]
fn bare_cr_is_not_a_line_end() {
    for row in fortis_testkit::read_cases("syntax/bare_cr.json") {
        let source = row.input.as_str().unwrap();
        assert!(lex(source).is_ok(), "{}", row.name);
        assert!(fortis_syntax::parse_module(source).is_ok(), "{}", row.name);
    }
}

/// D-1747, D-1769: E-SYN-001's correction deletes a `;` that ends a statement, and breaks the line at one between two
/// statements, so that the corrected source lexes and parses; a `;` inside an expression gets none
/// (tests/cases/syntax/semicolons.json; run.py agrees).
#[test]
fn semicolon_corrections_leave_a_module_that_parses() {
    for row in fortis_testkit::read_cases("syntax/semicolons.json") {
        let source = row.input.get("source").unwrap().as_str().unwrap();
        let (line, column) = (row.input.get("line").unwrap().as_i64().unwrap() as usize, row.input.get("column").unwrap().as_i64().unwrap() as usize);
        let err = lex(source).err().unwrap_or_else(|| panic!("{}: lexes", row.name));
        assert_eq!((err.code, err.line, err.col), ("E-SYN-001", line, column), "{}", row.name);
        let judged = fortis_syntax::check::judge("m.ft", source);
        assert_eq!(judged.records[0].correction, fortis_syntax::check::semicolon_correction("m.ft", source, line, column, 0, "module"), "{}", row.name);
        if row.expect.get("kind").unwrap().as_str().is_none() {
            assert!(judged.records[0].correction.is_none(), "{}", row.name);
            continue;
        }
        let correction = judged.records[0].correction.clone().unwrap();
        assert_eq!(correction.get("kind").and_then(|k| k.as_str()), row.expect.get("kind").unwrap().as_str(), "{}", row.name);
        let edit = &correction.get("edits").and_then(|e| e.as_arr()).unwrap()[0];
        assert_eq!(edit.get("end_column").and_then(|c| c.as_i64()), row.expect.get("end_column").unwrap().as_i64(), "{}", row.name);
        assert_eq!(edit.get("replacement").and_then(|r| r.as_str()), row.expect.get("replacement").unwrap().as_str(), "{}", row.name);
        // the edit applied, in characters of the line
        let lines: Vec<&str> = source.split('\n').collect();
        let chars: Vec<char> = lines[line - 1].chars().collect();
        let end = edit.get("end_column").and_then(|c| c.as_i64()).unwrap() as usize;
        let fixed_line: String = chars[..column - 1].iter().collect::<String>() + edit.get("replacement").and_then(|r| r.as_str()).unwrap() + &chars[end - 1..].iter().collect::<String>();
        let mut fixed_lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        fixed_lines[line - 1] = fixed_line;
        let fixed = fixed_lines.join("\n");
        assert_eq!(fixed, row.expect.get("fixed").unwrap().as_str().unwrap(), "{}", row.name);
        // else the text fails further on, past the corrected place
        if row.expect.get("fixed_parses").and_then(|p| if let fortis_testkit::Json::Bool(b) = p { Some(*b) } else { None }) != Some(false) {
            assert!(fortis_syntax::parse_module(&fixed).is_ok(), "{}: {fixed:?}", row.name);
        }
    }
}
