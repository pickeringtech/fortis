//! Refusal lowering must preserve the types of the new kit signatures, including nested types.
fn build(source: &str) -> fortis_mir::Program {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK)
            .spawn_scoped(scope, || {
                let lib = fortis_mir::build::LibIndex::load(&fortis_names::library::repo_root());
                fortis_mir::build_source(source, "seed.ft", &lib).unwrap()
            }).unwrap().join().unwrap()
    })
}

#[test]
fn seed_result_types_are_materialised_without_implementations() {
    let source = "import fortis.web.forms { Form, Shown }\nimport fortis.web.ssr { Html, Flow }\nclass Entry { name: String }\nfunc show(value: Form[Entry]?) Html[Flow]? { return null }\nfunc main() { let shown = Shown[Entry].blank()\n discard shown.text(\"name\") }\n";
    let program = build(source);
    for name in ["Form", "Shown", "Html", "Flow"] {
        assert!(program.type_def(name).is_some(), "missing {name}");
    }
    assert!(program.functions.iter().all(|f| !f.name.contains("method Shown.")));
}

#[test]
fn plain_programs_do_not_acquire_web_types() {
    let program = build("func main() {}");
    assert!(program.types.iter().all(|t| !t.module.starts_with("fortis.web")));
}

#[test]
fn legacy_unavailable_stub_is_not_materialised_by_the_seed() {
    let program = build("import fortis.web.ssr { SafeHtml }\nfunc legacy(value: SafeHtml) {}\n");
    assert!(program.type_def("SafeHtml").is_none());
}
