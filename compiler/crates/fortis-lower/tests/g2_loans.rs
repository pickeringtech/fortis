//! X-754, D-766: returned aggregate loans declare their origin in the native signature.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn aggregate_result_origin_is_bound_to_its_parameter() {
    for (result, value) in [
        ("((alias Cell from xs)?, Int)", "(xs.get(0), 1)"),
        ("{ item: (alias Cell from xs)?, count: Int }", "{ item: xs.get(0), count: 1 }"),
        ("(((alias Cell from xs)?, Int), Int)", "((xs.get(0), 1), 2)"),
    ] {
        let source = format!("class Cell {{ export value: Int }}\nfunc first(xs: List[Cell]) {result} {{ return {value} }}\nfunc main() {{ let xs = List.of(Cell(value: 1))\n let p = first(xs) }}\n");
        let program = fixture::build(&source);
        let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "g2".into(), file: "g2.ft".into(), decl_files: vec![], tests: false };
        let lowered = fortis_lower::lower(&program, &options).unwrap();
        let signature = lowered.main_rs.lines().find(|line| line.contains("fn first")).unwrap();
        assert!(signature.contains("first<'xs>(xs: &'xs "), "{signature}");
    }
}
