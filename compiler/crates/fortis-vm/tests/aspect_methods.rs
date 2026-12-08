//! Shared runtime regressions: type facts reach MIR and survive VM execution.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/aspect_methods.json", check; order, edit, owned, handler, generic, default, needs_receiver, owned_failure, kinds);

#[test]
fn a_hook_audit_uses_the_aspects_declaration_file() {
    let notes = include_str!("../../../../conformance/packages/exec.aspect.methods/src/notes.ft");
    let app = include_str!("../../../../conformance/packages/exec.aspect.methods/src/app.ft")
        .replace("import exec.aspect.methods.notes { logged }", "");
    let bodies = format!("{notes}\n{app}").lines().filter(|line| !line.starts_with("import ")).collect::<Vec<_>>().join("\n");
    let source = format!("import fortis.host {{ Console, Environment, Secret, SecretAccess, reveal }}\n{bodies}");
    let program = fixture::build(&source);
    let files = std::collections::HashMap::from([("logged".into(), "src/notes.ft".into())]);
    let observed = fortis_vm::run_main(&program, "src/app.ft", &[], &files);
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    let audits: Vec<_> = observed.reports.iter().filter(|r| r.iter().any(|(k, v)| k == "kind" && v == "audit")).collect();
    assert_eq!(audits.len(), 1);
    assert!(audits[0].iter().any(|(k, v)| k == "at" && v == "src/notes.ft:7"), "{audits:?}");
}
