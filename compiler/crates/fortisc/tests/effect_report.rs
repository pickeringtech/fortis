//! R30: `fortisc effects` and `fortis effects` give the same records, text and verdict on the shared case table's
//! programs (tests/cases/effects/report.json), and `fmt --claims` keeps its `--check` and `--write` contract.
//! conformance/tools/frontend_check.py compares the two reports on the whole corpus and the pilot.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn fortisc() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.current_dir(root());
    c
}

/// The reference toolchain, through the found interpreter (`python3` on Unix; D-1770).
fn fortis() -> Command {
    let mut c = Command::new(fortis_testkit::process::python());
    c.arg("-I").arg(root().join("bin/fortis")).current_dir(root());
    c
}

fn programs(dir: &Path) -> Vec<PathBuf> {
    let table = std::fs::read_to_string(root().join("tests/cases/effects/report.json")).unwrap();
    let cases = fortis_diag::Json::parse(&table).unwrap();
    std::fs::create_dir_all(dir).unwrap();
    cases.as_arr().unwrap().iter().map(|case| {
        let path = dir.join(format!("{}.ft", case.get("name").unwrap().as_str().unwrap()));
        std::fs::write(&path, case.get("input").unwrap().get("source").unwrap().as_str().unwrap()).unwrap();
        path
    }).collect()
}

fn rows(stdout: &[u8]) -> Vec<fortis_diag::Json> {
    String::from_utf8_lossy(stdout).lines().filter(|l| l.starts_with('{'))
        .map(|l| fortis_diag::Json::parse(l).unwrap())
        .filter(|j| j.get("kind").and_then(|k| k.as_str()) == Some("effects")).collect()
}

#[test]
fn both_commands_give_the_same_report() {
    let dir = std::env::temp_dir().join(format!("fortis-effect-report-{}", std::process::id()));
    let files = programs(&dir);
    for format in ["json", "text"] {
        let production = fortisc().args(["effects", "--format", format]).args(&files).output().unwrap();
        let reference = fortis().args(["effects", "--format", format]).args(&files).output().unwrap();
        // one program is rejected: its records are shown, and the verdict is 1
        assert_eq!(production.status.code(), Some(1), "{}", String::from_utf8_lossy(&production.stderr));
        assert_eq!(reference.status.code(), Some(1), "{}", String::from_utf8_lossy(&reference.stderr));
        if format == "json" {
            let (p, r) = (rows(&production.stdout), rows(&reference.stdout));
            assert!(p.len() > 20, "{p:?}");
            assert_eq!(p, r);
        } else {
            // the report's lines and its file headings (the rejected program's records are rendered as `check` renders them)
            let text = |o: &[u8]| String::from_utf8_lossy(o).lines().filter(|l| l.contains("inferred {") || l.ends_with(".ft")).map(String::from).collect::<Vec<_>>();
            let (p, r) = (text(&production.stdout), text(&reference.stdout));
            assert!(p.iter().any(|l| l.contains("could be: pure try")), "{p:?}");
            assert_eq!(p, r);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_target_is_an_invalid_invocation() {
    let production = fortisc().args(["effects", "no/such/file.ft"]).output().unwrap();
    let reference = fortis().args(["effects", "no/such/file.ft"]).output().unwrap();
    assert_eq!((production.status.code(), reference.status.code()), (Some(2), Some(2)));
}

#[test]
fn claims_check_lists_and_write_counts() {
    let dir = std::env::temp_dir().join(format!("fortis-claims-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("model.ft");
    std::fs::write(&path, "func total(a: Int, b: Int) Int => Int.wrappingAdd(a, b)\n\nexport func twice(x: Int) Int => Int.wrappingMul(x, 2)\n").unwrap();
    let check = fortisc().args(["fmt", "--claims", "--check"]).arg(&path).output().unwrap();
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&check.stdout), format!("{}:1:1: total: add pure noalloc\n", fortis_diag::paths::shown(&path)));
    let write = fortisc().args(["fmt", "--claims=all", "--write"]).arg(&path).output().unwrap();
    assert_eq!((write.status.code(), String::from_utf8_lossy(&write.stdout).to_string()), (Some(0), "4 claims added\n".to_string()));
    let again = fortisc().args(["fmt", "--claims=all", "--check"]).arg(&path).output().unwrap();
    assert_eq!((again.status.code(), again.stdout.len()), (Some(0), 0));
    // (`fortis fmt` runs the release build of this formatter, which a test run need not have built)
    let bad = fortisc().args(["fmt", "--claims=some"]).arg(&path).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    std::fs::remove_dir_all(&dir).unwrap();
}
