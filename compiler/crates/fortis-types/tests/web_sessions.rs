//! The session rules share one case table with the reference checker.
#[test]
fn session_checks() {
    for case in fortis_testkit::read_cases("http/session_checks.json") {
        let source = case.input.get("source").unwrap().as_str().unwrap();
        let elaborated = fortis_di::application::elaborate(source);
        let parsed = fortis_syntax::parse_module(&elaborated.text).unwrap();
        let records = if let Some(fortis_testkit::Json::Obj(modules)) = case.input.get("modules") {
            use std::sync::Arc;
            use fortis_names::{Libraries, Library, LibraryModule};
            use fortis_types::{decls::{Session, DeclChecker}, typer::Typer};
            let mut lib = Library::new();
            for (name, source) in modules {
                let text = fortis_di::application::elaborate(source.as_str().unwrap()).text;
                let module = Arc::new(fortis_syntax::parse_module(&text).unwrap());
                lib.modules.insert(name.clone(), Arc::new(LibraryModule::new(&format!("{name}.ft"), "sample", module, None)));
            }
            let mut libs = Libraries { libs: vec![lib] };
            if let Some(fortis_testkit::Json::Obj(modules)) = case.input.get("entryModules") {
                let mut entry = Library::new();
                for (name, source) in modules {
                    let text = fortis_di::application::elaborate(source.as_str().unwrap()).text;
                    let module = Arc::new(fortis_syntax::parse_module(&text).unwrap());
                    entry.modules.insert(name.clone(), Arc::new(LibraryModule::new(&format!("{name}.ft"), "app", module, None)));
                }
                libs.libs.push(entry);
            }
            let session = Session::new(&libs);
            let tree = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
            let module = case.input.get("module").unwrap().as_str().unwrap();
            let mut dc = DeclChecker::new(&session, 0, "web_sessions.ft", module, "sample");
            dc.load(tree, false);
            dc.check();
            let mut typer = Typer::new(dc);
            typer.run(tree);
            typer.dc.records
        } else { fortis_types::check::check_parsed(&parsed, "web_sessions.ft") };
        let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
        actual.sort();
        let mut expected: Vec<_> = case.expect.get("codes").unwrap().as_arr().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
        expected.sort();
        assert_eq!(actual, expected, "{}: {records:?}", case.name);
    }
}
