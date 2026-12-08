#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/observation_weave.rs"]
mod cases;

#[test]
fn native_frame_wraps_weave_and_is_lent_to_body() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "weave".into(), file: "weave.ft".into(), decl_files: vec![], tests: false };
        let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
        assert_eq!(code.matches("rt::records::ObservationFrame::new(").count(), 1, "{name}");
        assert_eq!(code.matches("__frame.finish(").count(), 1, "{name}");
        assert!(code.contains("fn __observed_"), "{name}");
        if name.contains("async") { assert_eq!(code.matches("(\"visit\", \"Seen\", 1)").count(), 1, "{name}"); }
        if !name.contains("no_aspects") {
            assert!(code.contains("__frame)"), "{name}: the woven body takes the outer frame");
        }
    }
}
