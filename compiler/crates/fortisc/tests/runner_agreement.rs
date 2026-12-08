//! Program commands keep stdout for the program (D-906), pass arguments after `--` untouched and never read an
//! option there (D-910, D-924), test summaries have the interpreter's shape and name their target when there are
//! several (D-911, D-925), and a refusal gives its check records before the harness line (D-929).
use std::process::Command;

fn fortisc() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    c
}

#[test]
fn lint_records_stay_off_program_stdout_and_arguments_follow_double_dash() {
    let dir = std::env::temp_dir().join(format!("fortis-runner-agreement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("warn.ft");
    let program = "import fortis.host { Console }\n\nexport pure func one() Int => 1\n\nfunc main(console: Console, args: List[String]) {\n  console.print(\"${one()}\")\n  for a in args {\n    console.print(\"[${a}]\")\n  }\n}\n\ntest \"one\" { expect one() == 1 }\n";
    std::fs::write(&path, program).unwrap();
    let words = ["extra", "--tests", "--help", "--format"];
    let out = fortisc().args(["vm", "--stdout", "--lint-level", "strict"]).arg(&path).arg("--").args(words).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1\n[extra]\n[--tests]\n[--help]\n[--format]\n", "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("E-EFF-070"));
    assert_eq!(out.status.code(), Some(0));
    // `--tests` after `--` is the program's argument, never the test projection, whose ill-typed example would refuse
    let examples = dir.join("examples.ft");
    std::fs::write(&examples, program.replace("=> 1\n", "=> 1\nexamples {\n  test \"ill-typed\" { expect one() == \"x\" }\n}\n")).unwrap();
    let out = fortisc().args(["vm", "--stdout"]).arg(&examples).arg("--").args(words).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1\n[extra]\n[--tests]\n[--help]\n[--format]\n", "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D-939: a program command judges a single file's warnings without its test syntax, as `fortis run` does, so an
/// ill-typed `examples` block does not hide the strict warning for a claim an exported function supports.
#[test]
fn an_ill_typed_example_does_not_hide_a_strict_warning() {
    let dir = std::env::temp_dir().join(format!("fortis-runner-strict-examples-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("examples.ft");
    let program = "import fortis.host { Console }\n\nexport pure func one() Int => 1\nexamples {\n  test \"ill-typed\" {\n    expect one() == \"x\"\n  }\n}\n\nfunc main(console: Console) {\n  console.print(\"${one()}\")\n}\n";
    std::fs::write(&path, program).unwrap();
    let out = fortisc().args(["vm", "--stdout", "--lint-level", "strict"]).arg(&path).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1\n", "{err}");
    assert!(err.contains("E-EFF-070") && err.contains("supports `noalloc`"), "{err}");
    assert_eq!(out.status.code(), Some(0));
    // `check` keeps the test syntax, so the example's own error is reported there
    let out = fortisc().args(["check", "--lint-level", "strict"]).arg(&path).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("E-TYP-040"), "{}", String::from_utf8_lossy(&out.stdout));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn several_test_targets_name_their_totals() {
    let dir = std::env::temp_dir().join(format!("fortis-runner-targets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pass = dir.join("pass.ft");
    let fail = dir.join("fail.ft");
    std::fs::write(&pass, "pure func one() Int => 1\n\ntest \"one\" { expect one() == 1 }\n").unwrap();
    std::fs::write(&fail, "pure func one() Int => 1\n\ntest \"two\" { expect one() == 2 }\n").unwrap();
    let one = fortisc().args(["test", "--format", "text"]).arg(&pass).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&one.stdout), "1 passed, 0 failed\n");
    let both = fortisc().args(["test", "--format", "text"]).arg(&pass).arg(&fail).output().unwrap();
    let text = String::from_utf8_lossy(&both.stdout);
    assert!(text.contains(&format!("{}: 1 passed, 0 failed\n", pass.display())), "{text}");
    assert!(text.contains(&format!("{}: 0 passed, 1 failed\n", fail.display())), "{text}");
    assert_eq!(both.status.code(), Some(1));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_refused_program_gives_its_records_first() {
    let dir = std::env::temp_dir().join(format!("fortis-runner-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bad.ft");
    std::fs::write(&path, "import fortis.host { Console }\n\nfunc main(console: Console) {\n  let n: Int = \"x\"\n  console.print(\"${n}\")\n}\n").unwrap();
    for (command, stdout_flag) in [("vm", Some("--stdout")), ("run", None)] {
        let mut c = fortisc();
        c.args([command, "--format", "text"]);
        if let Some(f) = stdout_flag { c.arg(f); }
        let out = c.arg(&path).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let at = err.find("E-TYP-040").unwrap_or_else(|| panic!("{command}: {err}"));
        assert!(err[..at].contains("bad.ft:4:"), "{command}: {err}");
        let harness = format!("{}{}", out.stdout.iter().map(|b| *b as char).collect::<String>(), err);
        assert!(harness.contains("observed: refused:E-TYP-040"), "{command}: {harness}");
        assert!(err.find("observed:").map_or(true, |o| o > at), "{command}: the records come first: {err}");
        assert_eq!(out.status.code(), Some(1));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// D-1965: `fortisc test` of a target the check refuses ends its records with the line `fortis test` writes, on standard
/// error, naming the target as given or a module's package by its directory; a target that runs has no such line, and a
/// manifest that does not load is its own record alone.
#[test]
fn a_refused_test_target_says_nothing_ran() {
    let dir = std::env::temp_dir().join(format!("fortis-runner-not-run-{}", std::process::id()));
    let (one, two, ok) = (dir.join("one.ft"), dir.join("two.ft"), dir.join("ok.ft"));
    let (package, strict, broken) = (dir.join("package"), dir.join("strict"), dir.join("broken"));
    for d in [&package, &strict, &broken] {
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/one.ft"), "pure func f() Int => \"a\"\n\ntest \"t\" {\n  expect f() == 1\n}\n").unwrap();
    }
    let manifest = "schema: fortis.project/v1\nname: not.run\nversion: 0.1.0\nexports: []\ndependencies:\n  fortis: \"1.0\"\n";
    std::fs::write(package.join("project.yaml"), manifest).unwrap();
    std::fs::write(strict.join("project.yaml"), format!("{manifest}lint:\n  level: strict\n")).unwrap();
    std::fs::write(broken.join("project.yaml"), format!("{manifest}unknown: 1\n")).unwrap();
    std::fs::write(&one, "pure func f() Int => \"a\"\n\ntest \"t\" {\n  expect f() == 1\n}\n").unwrap();
    std::fs::write(&two, "pure func f() Int => \"a\"\n\npure func g() Int => \"b\"\n\ntest \"t\" {\n  expect f() == 1\n}\n").unwrap();
    std::fs::write(&ok, "pure func f() Int => 1\n\ntest \"t\" {\n  expect f() == 1\n}\n").unwrap();
    let module = package.join("src/one.ft");
    let cases = [
        (&one, Some((&one, "1 finding"))),
        (&two, Some((&two, "2 findings"))),
        (&package, Some((&package, "1 finding"))),
        (&module, Some((&package, "1 finding"))),
        (&strict, Some((&strict, "1 finding"))),
        (&broken, None),
    ];
    for format in ["text", "json"] {
        for (target, line) in &cases {
            let out = fortisc().args(["test", "--format", format]).arg(target).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(err, line.map_or(String::new(), |(named, n)| format!("{}: {n}; not run\n", named.display())), "{}", target.display());
            assert!(String::from_utf8_lossy(&out.stdout).contains("E-"), "{}", target.display());
            assert_eq!(out.status.code(), Some(1));
        }
    }
    let out = fortisc().args(["test", "--format", "text"]).arg(&ok).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("not run"));
    assert_eq!(out.status.code(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}
