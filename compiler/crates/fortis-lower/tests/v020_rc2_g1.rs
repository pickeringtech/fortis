//! v0.2.0-rc.2 runtime fixes (D-921, D-930, D-931, D-938): the shared programs lower to safe Rust, and the shapes
//! that rustc refused before lower as the interpreter runs them.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn lower(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "g1".into(),
        file: "g1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

fn check(input: &Json, _expect: &Json) {
    let main_rs = lower(input.get("source").unwrap().as_str().unwrap());
    assert!(main_rs.contains("#![forbid(unsafe_code)]"));
}

fortis_testkit::case_tests!("runtime/v020_rc2_g1.json", check;
    display_core_types,
    display_through_bound,
    derived_equality_class_field,
    record_field_holding_a_cleanup_class,
    for_over_temporary_field,
    generic_result_fixed_by_expected_type
);

fn row(name: &str) -> String {
    let rows = fortis_testkit::read_cases("runtime/v020_rc2_g1.json");
    rows.into_iter().find(|r| r.name == name).unwrap().input.get("source").unwrap().as_str().unwrap().to_string()
}

/// The Rust type name of a program class (`__ft_` and the name's bytes in hex).
fn class_ty(name: &str) -> String {
    format!("__ft_{}", name.bytes().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The derive line of a generated struct.
fn derives<'a>(code: &'a str, ty: &str) -> &'a str {
    let at = code.find(&format!("pub struct {ty} ")).or_else(|| code.find(&format!("pub struct {ty}<"))).unwrap_or_else(|| panic!("{ty} in {code}"));
    let line_start = code[..at].trim_end().rfind('\n').map_or(0, |i| i + 1);
    &code[line_start..at]
}

/// D-931: a class whose record or tuple field holds a class that cannot be compared does not derive `PartialEq`, so
/// rustc is never asked for an equality of the lowered record (E0369); a class deriving Equatable over a comparable
/// class keeps it (a derivation over a record field is refused: 6.9, D-943).
#[test]
fn a_record_field_without_equality_leaves_its_class_without_one() {
    let code = lower(&row("record_field_holding_a_cleanup_class"));
    assert!(!derives(&code, &class_ty("Wrap")).contains("PartialEq"), "{}", derives(&code, &class_ty("Wrap")));
    assert!(!derives(&code, &class_ty("Twin")).contains("PartialEq"), "{}", derives(&code, &class_ty("Twin")));
    let code = lower(&row("derived_equality_class_field"));
    assert!(derives(&code, &class_ty("Point")).contains("PartialEq"), "{}", derives(&code, &class_ty("Point")));
}

/// D-938: a `for` over a field of a statement temporary walks the field through a borrow and copies trivial items,
/// so the binding is the item's own value (`i: i64`), not a reference to it.
#[test]
fn a_for_over_a_temporarys_field_walks_it_by_borrow() {
    let code = lower(&row("for_over_temporary_field"));
    let probe = &code[code.find("pub fn probe").unwrap()..];
    let line = probe.lines().find(|l| l.contains(" for i in ")).unwrap();
    assert!(line.contains(".iter().copied()"), "{line}");
}

/// D-930: `display` of a core value and through a `Displayable` bound appends the value's `rt::Show` text.
#[test]
fn display_appends_the_shown_text() {
    let code = lower(&row("display_core_types"));
    let main = &code[code.find("pub fn fortis_main").unwrap()..];
    assert!(main.matches(".append(&").count() >= 7, "{main}");
    let code = lower(&row("display_through_bound"));
    let show = &code[code.find("pub fn show").unwrap()..];
    assert!(show.contains(".append("), "{show}");
}
