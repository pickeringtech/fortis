//! An enum's member is the class member `enumMember` wraps (LR 9.1, 9.3, 4.4), so it is read as a class's is: its
//! `export` (D-2028: an exported method of an exported enum was E-NAM-004 in another module) and its associated
//! constant's written type (D-1874: never checked). tests/python/name_rules/test_enum_members.py is the twin.
mod u1_names_support;
use fortis_syntax::{parse_module, view::N};
use fortis_types::decls::{DeclChecker, Session};

const ENUM: &str = "export enum Shape {\n  Dot\n  Line(length: Int)\n\n  export const unit = 1\n\n  export func label(self) Int => 1\n\n  export func line(n: Int) Shape => Line(length: n)\n\n  func hidden(self) Int => 0\n\n  export convert to Int(self) {\n    return 1\n  }\n}\n";

#[test]
fn an_enum_member_s_export_is_its_own() {
    let libs = u1_names_support::libraries();
    let session = Session::new(&libs);
    let parsed = parse_module(ENUM).unwrap();
    let mut dc = DeclChecker::new(&session, 0, "unit.ft", "main", "");
    dc.load(N::new(&parsed.root, &parsed.toks), false);
    let shape = dc.table.get("Shape").expect("the enum").clone();
    let exported = |m: &str| shape.methods.get(m).map(|s| s.exported);
    assert_eq!((exported("label"), exported("line"), exported("hidden")), (Some(true), Some(true), Some(false)));
    assert!(shape.converts.iter().all(|c| c.exported), "an exported conversion");
    assert!(shape.constants.contains("unit"));
}

#[test]
fn an_enum_s_constant_is_checked_against_its_type() {
    let source = "enum Shape {\n  Dot\n\n  const small: Int<0..5> = 10\n  const text: String = 3\n  const fine: Int<0..5> = 4\n}\n\nfunc main() {\n}\n";
    let parsed = parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "unit.ft");
    let mut found: Vec<(usize, &str)> = records.iter().map(|r| (r.line, r.code.as_str())).collect();
    found.sort();
    assert_eq!(found, [(4, "E-REF-001"), (5, "E-TYP-040")], "{records:?}");
}
