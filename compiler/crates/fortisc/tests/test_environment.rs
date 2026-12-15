//! `fortisc test --env NAME` (LR 14; the owner's decision of 9 December, P-Q4; X-1407): the variables the test
//! command names reach every test's `Environment`, on the VM and natively, and no other does; without `--env` a test's
//! `Environment` reads none, whatever the caller's environment holds (X-817).
use std::process::Command;

const PROGRAM: &str = "import fortis.host { Environment }\n\ntest \"a variable the test command names is read\" (environment: Environment) {\n  expect environment.get(\"FORTIS_ENV_PROBE_NAMED\") != null\n}\n\ntest \"a variable it does not name is absent\" (environment: Environment) {\n  expect environment.get(\"FORTIS_ENV_PROBE_OTHER\") == null\n}\n";

fn run(args: &[&str], path: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .args(args)
        .arg(path)
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .env("FORTIS_ENV_PROBE_NAMED", "named")
        .env("FORTIS_ENV_PROBE_OTHER", "other")
        .env("FORTIS_TEST_ENV", "FORTIS_ENV_PROBE_OTHER")
        .output()
        .expect("run fortisc");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn named_variables_reach_a_tests_environment_on_the_vm_and_natively() {
    let dir = std::env::temp_dir().join(format!("fortis-test-environment-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("environment.ft");
    std::fs::write(&path, PROGRAM).unwrap();
    // named: the first test reads it, the second still reads nothing (the caller's FORTIS_TEST_ENV is not the list)
    let vm = run(&["test", "--env", "FORTIS_ENV_PROBE_NAMED"], &path);
    assert!(vm.contains("{\"failed\":0,\"kind\":\"test-summary\",\"passed\":2,"), "vm, named: {vm}");
    let native = run(&["native", "--tests", "--env", "FORTIS_ENV_PROBE_NAMED"], &path);
    assert!(native.contains("observed: 2 passed, 0 failed"), "native, named: {native}");
    // not named: the first test reads absence
    let vm = run(&["test"], &path);
    assert!(vm.contains("{\"failed\":1,\"kind\":\"test-summary\",\"passed\":1,"), "vm, not named: {vm}");
    let native = run(&["native", "--tests"], &path);
    assert!(native.contains("observed: 1 passed, 1 failed"), "native, not named: {native}");
    // a name that is no variable's is refused before anything runs
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["test", "--env", "A=B"]).arg(&path).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--env takes a variable's name"));
    std::fs::remove_dir_all(&dir).unwrap();
}
