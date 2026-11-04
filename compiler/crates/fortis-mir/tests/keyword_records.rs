//! LR 3.4, D-54.6: lowerers use the same syntax judgement as check.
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
    keyword_first, keyword_second, keyword_multiline, keyword_method
);

#[test]
fn keyword_member_name_remains_valid() {
    let source = "class Box { func from(self) {} }\nfunc main() {}";
    assert!(fortis_syntax::check::judge("unit.ft", source).ok);
    assert!(fortis_mir::build_source(source, "unit.ft", &Default::default()).is_ok());
}
