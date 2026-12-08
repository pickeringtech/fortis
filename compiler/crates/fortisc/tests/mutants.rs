//! Mutation testing agrees on both runners (R29): `fortisc test --mutants` (the VM) and `fortis test --mutants` (the
//! interpreter) list the same mutants with the same verdicts, records, report and exit status, on a module, a
//! package and one module of a package (conformance/testing/mutants). The cases run one after another, so the two
//! runners' time limits are measured on an unshared machine.
use std::ffi::OsStr;
use std::process::Command;
use std::time::Duration;

use fortis_testkit::process::{output_within, python};

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn run(program: impl AsRef<OsStr>, prefix: &[&str], args: &[&str]) -> (Option<i32>, String, String) {
    let out = output_within(
        Command::new(program).args(prefix).args(["test", "--mutants"]).args(args).current_dir(root()),
        Duration::from_secs(600),
    );
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn both_runners_give_the_same_mutants_verdicts_and_report() {
    let fortis = root().join("bin/fortis");
    let cases: [(&[&str], i32); 7] = [
        (&["conformance/testing/mutants/grade.ft", "--format", "json"], 0),
        (&["conformance/testing/mutants/implicit.ft", "--format", "json"], 0),
        (&["conformance/testing/mutants/loop_in_equals.ft", "--format", "json"], 0),
        (&["conformance/testing/mutants/acme.mutants", "--format", "json"], 0),
        (&["conformance/testing/mutants/acme.mutants", "--format", "text", "--mutants-limit", "6", "--mutants-min", "90"], 1),
        (&["conformance/testing/mutants/acme.mutants/src/notes.ft", "--format", "json"], 0),
        (&["conformance/testing/mutants/grade.ft", "--coverage"], 2),
    ];
    for (args, code) in cases {
        let vm = run(env!("CARGO_BIN_EXE_fortisc"), &[], args);
        let interpreter = run(python(), &["-I", fortis.to_str().unwrap()], args);
        assert_eq!(vm.0, Some(code), "fortisc {args:?}: {}", vm.2);
        assert_eq!(interpreter.0, Some(code), "fortis {args:?}: {}", interpreter.2);
        assert_eq!(vm.1, interpreter.1, "{args:?}: the runners disagree");
        if code == 0 {
            assert!(vm.1.contains("mutation-summary"), "{args:?}: {}", vm.1);
        }
    }
}

#[test]
fn a_mutant_doing_the_programs_work_in_an_implicit_equals_survives() {
    // X-874: the mutants' allowance (2N + 10,000) bounds only the run; the implicit `equals` has its own ceiling (2R + 10,000, X-879)
    let (code, out, err) = run(env!("CARGO_BIN_EXE_fortisc"), &[], &["conformance/testing/mutants/implicit.ft", "--format", "json"]);
    assert_eq!(code, Some(0), "{err}");
    for id in ["7:17:integer-constant", "17:21:integer-constant", "17:28:relational-boundary", "17:31:integer-constant", "17:33:boolean"] {
        let line = out.lines().find(|l| l.contains(&format!("implicit.ft:{id}\""))).unwrap_or_else(|| panic!("{id}: {out}"));
        assert!(line.contains("\"status\": \"survived\""), "{id}: {line}");
    }
    assert!(out.contains("\"killed\": 2") && out.contains("\"survived\": 5"), "{out}");
}

#[test]
fn a_mutant_that_never_ends_in_an_implicit_equals_is_killed_by_the_count() {
    // X-879: the mutants' regions get 2R + 10,000 steps, R the unchanged run's largest, so none times out
    let (code, out, err) = run(env!("CARGO_BIN_EXE_fortisc"), &[], &["conformance/testing/mutants/loop_in_equals.ft", "--format", "json"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("\"killed\": 8") && out.contains("\"timeout\": 0"), "{out}");
}

#[test]
fn the_package_has_every_kind_of_verdict_but_timeout() {
    let (code, out, err) = run(env!("CARGO_BIN_EXE_fortisc"), &[], &["conformance/testing/mutants/acme.mutants", "--format", "json"]);
    assert_eq!(code, Some(0), "{err}");
    for status in ["killed", "survived", "no-coverage", "stillborn"] {
        assert!(out.contains(&format!("\"status\": \"{status}\"")), "{status}: {out}");
    }
    // the tests/ module is test code: it is never mutated
    assert!(!out.contains("tests/prices.ft"), "{out}");
    // a removed call statement is killed by the test that reads what it printed
    assert!(out.contains("\"id\": \"src/notes.ft:4:3:statement-removal\""), "{out}");
}
