//! D-1026 (LR 7.9): a field read through a field of a statement temporary (`boxed().tag.n`) reads the field; the
//! inner field is a borrow of the temporary's slot (`&(slot).tag`), so the receiver is parenthesised rather than
//! letting `&` take the whole read. Rust text only, no compilation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "fields".into(),
        file: "fields.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

#[test]
fn a_field_of_a_temporarys_field_is_read_not_borrowed() {
    let rs = lowered("class Tag {\n  n: Int\n  label: String\n  cleanup(editable self) {\n    log.info(\"drop\")\n  }\n}\n\nclass Box {\n  tag: Tag\n}\n\nfunc boxed() Box => Box(tag: Tag(n: 5, label: \"t\"))\n\nfunc same(n: Int) Int => n\n\nfunc use() Int => same(boxed().tag.n)\n");
    assert!(rs.contains(".tag).n"), "{rs}");
    assert!(!rs.contains("same(&("), "{rs}");
}
