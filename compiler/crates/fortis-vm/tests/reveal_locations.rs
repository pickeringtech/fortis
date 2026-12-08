//! D-1370: audit call sites carry the lexical module, even in closures and intrinsic adapters.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn reveals_use_qualified_function_method_and_closure_files() {
    let source = concat!(include_str!("../../../../conformance/packages/exec.reveal.locations/src/bbb.ft"), r#"
func main(environment: Environment, secretAccess: SecretAccess) {
  match environment.get("PATH") {
    present(s) => {
      show(s, secretAccess)
      parse(s, secretAccess)
      let box = Box()
      box.open(s, secretAccess)
      wrapped(s, secretAccess)
      indirect(s, secretAccess)
    }
    null => {}
  }
}
"#);
    let source = source.replace("{ Secret,", "{ Environment, Secret,");
    let program = fixture::build(&source);
    let files = std::collections::HashMap::from([("main::".into(), "src/bbb.ft".into()),
        ("main::function show".into(), "src/bbb.ft".into()),
        ("show".into(), "src/aaa.ft".into()), ("open".into(), "src/aaa.ft".into())]);
    let observed = fortis_vm::run_main(&program, "src/app.ft", &[], &files);
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    let sites: Vec<_> = observed.reports.iter().filter(|r| r.iter().any(|(k, v)| k == "kind" && v == "audit"))
        .map(|r| r.iter().find(|(k, _)| k == "at").unwrap().1.as_str()).collect();
    assert_eq!(sites, ["src/bbb.ft:3", "src/bbb.ft:6", "src/bbb.ft:10", "src/bbb.ft:14", "src/bbb.ft:19"]);
}
