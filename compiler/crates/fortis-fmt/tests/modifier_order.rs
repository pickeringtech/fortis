//! LR 8.1 (D-59.4): `fortis fmt` writes single-word modifiers in canonical order, once each, as E-SYN-014's
//! correction does (tests/cases/parser/modifier_order.json), and changes nothing else.
use fortis_fmt::{canonical_modifiers, format_reprinting};
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let edit: Vec<usize> = match expect.get("edit") { Some(Json::Arr(v)) => v.iter().map(|x| x.as_i64().unwrap() as usize).collect(), _ => panic!("edit") };
    let canonical = expect.get("canonical").unwrap().as_str().unwrap();
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let row: Vec<char> = lines[edit[0] - 1].chars().collect();
    lines[edit[0] - 1] = row[..edit[1] - 1].iter().collect::<String>() + canonical + &row[edit[3] - 1..].iter().collect::<String>();
    let want = lines.join("\n");
    assert_eq!(canonical_modifiers(source), want);
    assert_eq!(canonical_modifiers(&want), want, "idempotent");
    assert!(fortis_syntax::check::judge("example.ft", &want).ok, "{want}");
}

#[test]
fn every_list_of_a_module_is_reordered_and_the_rest_kept() {
    let src = "export try pure func a() Int => 1\n\n// try pure stays in a comment\nfunc b() {\n  let g = try async pure fn() Int => 1\n  discard g\n}\n";
    let want = "export pure try func a() Int => 1\n\n// try pure stays in a comment\nfunc b() {\n  let g = pure async try fn() Int => 1\n  discard g\n}\n";
    assert_eq!(canonical_modifiers(src), want);
    // the whole formatter does it first, then lays the module out
    assert_eq!(format_reprinting(src, "t.ft").unwrap().0, want);
}

#[test]
fn a_source_that_does_not_parse_is_left_alone() {
    let src = "export try pure func a( Int => 1\n";
    assert_eq!(canonical_modifiers(src), src);
}

fortis_testkit::case_tests!("parser/modifier_order.json", check;
    two_words_reversed,
    a_word_written_twice,
    contracts_stay_first,
    three_words_reordered,
    recovers_before_try,
    function_type
);

/// D-1758: a lambda's modifiers inside a string's interpolation hole are written in canonical order too, by the
/// judgement's correction, in the source's columns (tests/cases/parser/hole_positions.json).
fn hole(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    match (expect.get("code").and_then(|c| c.as_str()), expect.get("fixed")) {
        (Some("E-SYN-014"), Some(Json::Str(fixed))) => {
            assert_eq!(canonical_modifiers(source), *fixed);
            assert_eq!(canonical_modifiers(fixed), *fixed, "idempotent");
        }
        _ => assert_eq!(canonical_modifiers(source), source),
    }
}

mod holes {
    use super::*;
    fortis_testkit::case_tests!("parser/hole_positions.json", hole;
        hole_after_text,
        hole_after_escape_and_accent,
        repeated_word_in_hole,
        second_hole,
        nested_hole,
        syntax_error_in_hole,
        canonical_hole_accepted
    );
}
