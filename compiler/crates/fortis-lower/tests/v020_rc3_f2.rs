//! v0.2 rc.3 carried runtime defects (D-980 to D-984): the shared programs lower to safe Rust; the order itself is run
//! end to end by the conformance fixtures `exec_d980`..`exec_d984` on all three backends (LR 7.9). D-980 needs the
//! linked library's `Money`, which this fixture does not link: `exec_d980_library_class_name.ft` builds it.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn lower(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "f2".into(),
        file: "f2.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

fn check(input: &Json, _expect: &Json) {
    let main_rs = lower(input.get("source").unwrap().as_str().unwrap());
    assert!(main_rs.contains("#![forbid(unsafe_code)]"));
}

fortis_testkit::case_tests!("runtime/v020_rc3_f2.json", check;
    library_class_name,
    narrowed_destructure,
    consumer_items_owned,
    alias_closure_lent,
    alias_closure_order,
    annotated_generic_local,
    annotated_generic_enum
);

fn row(name: &str) -> String {
    let rows = fortis_testkit::read_cases("runtime/v020_rc3_f2.json");
    rows.into_iter().find(|r| r.name == name).unwrap().input.get("source").unwrap().as_str().unwrap().to_string()
}

/// D-981: a narrowed optional is taken before it is destructured.
#[test]
fn a_narrowed_optional_is_taken_before_destructuring() {
    let code = lower(&row("narrowed_destructure"));
    assert!(code.contains("let (a, b) = pair.take().unwrap();"), "{code}");
}

/// D-984: an annotated generic local is dropped explicitly, in its turn.
#[test]
fn an_annotated_generic_local_is_dropped_explicitly() {
    let code = lower(&row("annotated_generic_local"));
    let at = code.find("pub fn annotated<").expect("annotated");
    let body = &code[at..at + code[at..].find("\npub fn ").unwrap_or(code.len() - at)];
    assert!(body.contains("drop(h)"), "{body}");
}
