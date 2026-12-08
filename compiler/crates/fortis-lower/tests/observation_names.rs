//! D-1384: span names retain declarations, while observation records retain their existing field.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn internal_spans_keep_class_and_module() {
    let program = fixture::build("observation Seen {}\nclass First {\n @observe(Seen)\n func visit(self) {}\n}\nclass Second {\n @observe(Seen)\n func visit(self) {}\n}\nfunc main() {\n First().visit()\n Second().visit()\n}\n");
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "names".into(), file: "names.ft".into(), decl_files: vec![], tests: false };
    let rs = fortis_lower::lower(&program, &options).unwrap().main_rs;
    for class in ["First", "Second"] {
        assert!(rs.contains(&format!("ObservationFrame::new(\"Seen\", 1, \"visit\", \"main.{class}.visit\",")), "{rs}");
    }
    assert!(rs.contains("__frame.finish("), "{rs}");
}
