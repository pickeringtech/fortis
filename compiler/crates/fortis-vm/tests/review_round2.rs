//! The shared review probes execute real Page.redirect and migration calls.
#![cfg(all(feature = "http", feature = "data"))]
#[test]
fn review_round2() {
    for row in fortis_testkit::read_cases("runtime/review_round2.json") {
        let file = row.input.get("fixture").unwrap().as_str().unwrap();
        let source = std::fs::read_to_string(fortis_names::library::repo_root().join(file)).unwrap();
        let elaborated = fortis_di::application::elaborate(&source);
        assert!(elaborated.problems.is_empty());
        let program = std::thread::scope(|scope| {
            std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn_scoped(scope, || {
                let lib = fortis_mir::build::LibIndex::load(&fortis_names::library::repo_root());
                let program = fortis_mir::build_source(&elaborated.text, file, &lib).unwrap();
                static CORE: std::sync::OnceLock<fortis_mir::Program> = std::sync::OnceLock::new();
                let core = CORE.get_or_init(|| fortis_mir::library_program(&fortis_names::library::repo_root(), &lib));
                fortis_mir::link(program, core)
            }).unwrap().join().unwrap()
        });
        let options = fortis_vm::testing::Options { test: Some(row.input.get("test").unwrap().as_str().unwrap().into()), ..Default::default() };
        let out = fortis_vm::testing::run(&program, file, &options);
        let records: Vec<_> = out.records.iter().filter(|r| r.get("kind").and_then(|j| j.as_str()) == Some("test-result")).collect();
        assert_eq!(records.len(), 1, "{}: {:?}", row.name, out.records);
        assert_eq!(records[0].get("status"), Some(&row.expect), "{}: {:?}", row.name, (&records, &out.records));
    }
}
