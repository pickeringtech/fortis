//! v0.2.0-rc.2b runtime fixes (D-944, D-945, D-946, D-947, D-952): the shared programs lower to safe Rust, and the
//! shapes that rustc refused before lower as the interpreter runs them.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn lower(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "h1".into(),
        file: "h1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

fn check(input: &Json, _expect: &Json) {
    let main_rs = lower(input.get("source").unwrap().as_str().unwrap());
    assert!(main_rs.contains("#![forbid(unsafe_code)]"));
}

fortis_testkit::case_tests!("runtime/v020_rc2b_h1.json", check;
    for_range_bound_in_flight,
    map_and_set_display,
    map_and_set_equality,
    generic_associated_function_deep_optional,
    generic_method_deep_optional,
    recover_success_deep_optional
);

fn row(name: &str) -> String {
    let rows = fortis_testkit::read_cases("runtime/v020_rc2b_h1.json");
    rows.into_iter().find(|r| r.name == name).unwrap().input.get("source").unwrap().as_str().unwrap().to_string()
}

/// D-944: each bound of a ranged `for` is in parentheses, so a bound whose operands are in flight (a block) is not
/// read as the loop's body.
#[test]
fn a_range_bound_is_parenthesised() {
    let code = lower(&row("for_range_bound_in_flight"));
    let line = code.lines().find(|l| l.contains(" for i in ")).unwrap_or_else(|| panic!("{code}"));
    assert!(line.contains(" in (0i64)..({"), "{line}");
}

/// D-952: the success value of an `or recover` or a `catch` takes the present layers its deeper optional type adds.
#[test]
fn a_recovered_success_is_injected() {
    let code = lower(&row("recover_success_deep_optional"));
    let main = &code[code.find("pub fn fortis_main").unwrap()..];
    assert!(main.contains("Ok(v) => Some(v), Err(_) => None"), "{main}");
    assert!(main.contains("Ok(v) => Some(Some(v)), Err(_) => None"), "{main}");
    assert!(main.matches("Ok(v) => Some(v), Err(").count() >= 2, "{main}");
}

/// D-952: the layers are the difference of the optional depths; a `Never` payload and a non-outcome take none.
#[test]
fn success_layers_count_the_missing_depth() {
    use fortis_types::types::{int, named_args, never, optional};
    let outcome = |t| named_args("Outcome", vec![t]);
    let layers = fortis_mir::build::success_layers;
    assert_eq!(layers(&optional(int()), &outcome(int())), 1);
    assert_eq!(layers(&optional(optional(int())), &outcome(optional(int()))), 1);
    assert_eq!(layers(&optional(optional(optional(int()))), &outcome(int())), 3);
    assert_eq!(layers(&optional(int()), &outcome(optional(int()))), 0);
    assert_eq!(layers(&int(), &outcome(optional(int()))), 0);
    assert_eq!(layers(&optional(optional(int())), &outcome(optional(never()))), 0);
    assert_eq!(layers(&optional(int()), &int()), 0);
}
