//! R24 and D-854: a package runner roots only the selected package's tests.
use fortis_mir::build::LibIndex;
#[test]
fn dependency_tests_are_checked_but_are_not_runner_roots() {
    let root = fortis_names::library::repo_root();
    let dir = root.join("conformance/testing/t3.dependencies/app");
    let lib = LibIndex::load(&root);
    let program = fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib).unwrap_or_else(|(rs, es)| panic!("{:?} {:?}", rs, es));
    assert_eq!(program.tests.len(), 1);
    assert!(program.tests[0].title.contains("root package"));
}
