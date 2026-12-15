//! LR 3.4, D-54.6: lowerers use the same syntax judgement as check; D-2975: every keyword used as a name is reported,
//! in source order, then the first other syntax error past them.
use fortis_diag::Json;
fn check(input: &Json, expect: &Json) {
    let source = input.as_str().unwrap();
    let syntax = fortis_syntax::check::judge("unit.ft", source);
    assert_eq!(&Json::Arr(syntax.records.iter().map(|r| r.to_json()).collect()), expect);
    let (records, build_errors) = fortis_mir::build_source(source, "unit.ft", &Default::default()).unwrap_err();
    assert!(build_errors.is_empty());
    assert_eq!(&Json::Arr(records.iter().map(|r| r.to_json()).collect()), expect);
}
fortis_testkit::case_tests!("parser/keyword_records.json", check;
    keyword_first, keyword_second, keyword_multiline, keyword_method,
    keyword_every_field, keyword_every_parameter, keyword_every_let, keyword_every_type, keyword_every_declaration,
    keyword_then_syntax_error, keyword_in_holes_first_only, keyword_beside_another_mistake
);

/// D-2975: a source gets at most `MAX_KEYWORD_RECORDS` keyword records, the first in source order, and nothing after
/// them, as conformance/tools/run.py bounds them.
#[test]
fn keyword_records_are_bounded() {
    let bound = fortis_syntax::check::MAX_KEYWORD_RECORDS;
    assert_eq!(bound, 100); // conformance/tools/run.py's MAX_KEYWORD_RECORDS
    let source = format!("func main() {{\n{}  let x = = 1\n}}\n", "  let model = 1\n".repeat(bound + 1));
    let syntax = fortis_syntax::check::judge_module("unit.ft", &source);
    assert!(!syntax.ok);
    assert_eq!(syntax.records.len(), bound);
    assert!(syntax.records.iter().all(|r| r.code == "E-SYN-002"));
    assert_eq!(syntax.records.iter().map(|r| r.line).collect::<Vec<_>>(), (2..2 + bound).collect::<Vec<_>>());
}

#[test]
fn keyword_member_name_remains_valid() {
    let source = "class Box { func from(self) {} }\nfunc main() {}";
    assert!(fortis_syntax::check::judge("unit.ft", source).ok);
    assert!(fortis_mir::build_source(source, "unit.ft", &Default::default()).is_ok());
}
