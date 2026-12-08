//! D-59.5 (Programme 9.3, X-130): `fmt` prints a module's inferred facts back in every module of a package, including
//! one whose imports resolve only in its package: a named contract's single-word modifiers after its name.
use fortis_fmt::{format_migrating_in, Unit};

fn package(tag: &str, main: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-k-facts-{tag}-{}", std::process::id())).join("facts.pkg");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "schema: fortis.project/v1\nname: facts.pkg\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n").unwrap();
    std::fs::write(dir.join("src").join("rules.ft"), "export contract Fast {\n  pure\n}\n").unwrap();
    std::fs::write(dir.join("src").join("main.ft"), main).unwrap();
    dir
}

const MAIN: &str = "import facts.pkg.rules { Fast }\n\nFast func double(n: Int) Int => Int.wrappingAdd(n, n)\n\nfunc main() {\n  discard double(2)\n}\n";

#[test]
fn a_module_whose_imports_resolve_in_its_package_gets_its_facts() {
    let dir = package("ok", MAIN);
    let file = dir.join("src").join("main.ft");
    let (text, facts, _) = format_migrating_in(MAIN, Unit::Package { dir: &dir, file: &file }).unwrap();
    // alone, the import does not resolve, so the module gets no facts
    let (alone, none, _) = format_migrating_in(MAIN, Unit::Alone("main.ft")).unwrap();
    std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    assert!(text.contains("Fast pure func double"), "{text}");
    assert_eq!(facts.len(), 1);
    assert_eq!(alone, MAIN);
    assert!(none.is_empty());
}

#[test]
fn a_package_that_does_not_check_gives_no_facts() {
    let bad = MAIN.replace("discard double(2)", "discard double(true)");
    let dir = package("bad", &bad);
    let file = dir.join("src").join("main.ft");
    let (text, facts, _) = format_migrating_in(&bad, Unit::Package { dir: &dir, file: &file }).unwrap();
    std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    assert_eq!(text, bad);
    assert!(facts.is_empty());
}

#[test]
fn a_written_fact_is_not_printed_twice() {
    let written = MAIN.replace("Fast func", "Fast pure func");
    let dir = package("written", &written);
    let file = dir.join("src").join("main.ft");
    let (text, facts, _) = format_migrating_in(&written, Unit::Package { dir: &dir, file: &file }).unwrap();
    std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    assert_eq!(text, written);
    assert!(facts.is_empty());
}
