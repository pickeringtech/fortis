//! The sqlite binding's front end against the shared block table (LR 16.3; X-993, X-1406).
use fortis_diag::Json;
use std::collections::BTreeMap;

fn schemas() -> BTreeMap<String, Json> {
    fortis_testkit::read_cases("data/block_schemas.json").into_iter().map(|c| (c.name, c.expect)).collect()
}

#[test]
fn shared_block_cases() {
    let schemas = schemas();
    let mut failures = vec![];
    for case in fortis_testkit::read_cases("data/blocks.json") {
        let actual = fortis_types::sql::case_outcome(&case.input, &schemas);
        if actual != case.expect {
            failures.push(format!("{}: expected {}, got {}", case.name, case.expect.to_line(), actual.to_line()));
        }
    }
    assert!(failures.is_empty(), "{} of the shared cases differ:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn placeholders_follow_the_dialect() {
    let segments: Vec<String> = ["a = ", " AND b = ", ""].iter().map(|s| s.to_string()).collect();
    assert_eq!(fortis_types::sql::placeholders(&segments, fortis_types::sql::dialect("sqlite").unwrap()), "a = ? AND b = ?");
    assert_eq!(fortis_types::sql::placeholders(&segments, fortis_types::sql::dialect("postgres").unwrap()), "a = $1 AND b = $2");
}

#[test]
fn types_show_their_fortis_spelling() {
    let named = BTreeMap::new();
    for spelling in ["Int", "Int<1..20>", "Int<0..>", "Int<..5>", "String<scalars: 1..40>", "Int32", "Float", "Bool", "StringView"] {
        let (t, optional) = fortis_types::sql::parse_type(spelling, &named);
        assert_eq!((t.show(), optional), (spelling.to_string(), false));
    }
    let (t, _) = fortis_types::sql::parse_type("UInt", &named);
    assert_eq!((t.show(), t.bounds()), ("UInt64".to_string(), (Some(0), Some((1i128 << 64) - 1))));
}

#[test]
fn header_text_matches_python_json() {
    assert_eq!(fortis_types::sql::json_text("a\"b\\c\n\u{7f}é😀"), "\"a\\\"b\\\\c\\n\\u007f\\u00e9\\ud83d\\ude00\"");
    assert_eq!(
        fortis_types::sql::header("sqlite", &["Int".into()], &["String?".into()], Some(&[("a".into(), "b".into())]), None, false, false),
        "/*fortis.data {\"dialect\":\"sqlite\",\"params\":[\"Int\"],\"columns\":[\"String?\"],\"fields\":{\"a\":\"b\"}}*/"
    );
}
