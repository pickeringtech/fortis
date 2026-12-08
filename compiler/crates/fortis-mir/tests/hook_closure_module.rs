//! D-1392: a cross-module hook's nested lambdas retain its lexical module.
use fortis_mir::build::LibIndex;

#[test]
fn hook_closures_inherit_the_enclosing_function_module() {
    std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(check).unwrap().join().unwrap();
}

fn check() {
    let root = fortis_names::library::repo_root();
    let dir = root.join("conformance/packages/exec.reveal.locations");
    let lib = LibIndex::load(&root);
    let program = fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib)
        .unwrap_or_else(|(records, errors)| panic!("{records:?} {errors:?}"));
    let hooks: Vec<_> = program.functions.iter()
        .filter(|f| f.label.contains("aspect watch before@"))
        .collect();
    assert!(!hooks.is_empty());
    let module = &hooks[0].module;
    assert!(module.ends_with(".hooks"), "{module}");
    let closures: Vec<_> = program.functions.iter()
        .filter(|f| f.label.contains("lambda@7:") || f.label.contains("lambda@8:"))
        .collect();
    assert!(closures.len() >= 4, "both nested closures at function and method applications");
    for closure in closures {
        assert_eq!(&closure.module, module, "{}", closure.label);
    }
}
