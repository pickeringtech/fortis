//! D-57.3 (LR 10.3): a failure takes its origin where it first appears as the value of a program expression: an
//! error's constructor, and an intrinsic call or a conversion that can fail, are placed at their line, in their module
//! and function. A call of a program function is not wrapped: its failure was placed inside it. Rust text only.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "origins".into(),
        file: "origins.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

const SOURCE: &str = "error Bad {\n  code: \"o.bad\"\n}\n\ntry func half(n: Int) Int {\n  if n > 1 {\n    fail Bad()\n  }\n  return n\n}\n\ntry func read(s: StringView) Int {\n  let n = s as Int or fail\n  return n\n}\n\ntry func main() {\n  let v = half(4) or fail\n  let w = read(\"x\") or fail\n  discard v\n  discard w\n}\n";

#[test]
fn a_constructor_is_placed_at_its_line() {
    let rs = lowered(SOURCE);
    assert!(rs.contains(".placed(\"half\", \"main\", 7)"), "{rs}");
}

#[test]
fn a_fallible_conversion_is_placed_at_its_line() {
    let rs = lowered(SOURCE);
    assert!(rs.contains("rt::failure::placed(") && rs.contains("\"read\", \"main\", 13)"), "{rs}");
}

#[test]
fn a_program_call_is_not_placed_again() {
    let rs = lowered(SOURCE);
    assert!(!rs.contains("\"main\", \"main\", 18)"), "{rs}");
    assert!(!rs.contains("\"main\", \"main\", 19)"), "{rs}");
}
