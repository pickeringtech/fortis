//! D-1148: `fortisc native --tests` fails (exit 1) when a test stops the program on a defect, as `fortisc test` and
//! `fortis test` do; it reported the abort on its observed line and exited 0, so a CI step passed with tests unrun.
use std::path::Path;
use std::process::{Command, Output};

const DEFECT: &str = "func main() {\n}\n\ntest \"stops\" {\n  injectDefect(\"contract_violation\")\n}\n\ntest \"after it\" {\n  expect 1 == 1\n}\n";
const PASSING: &str = "func one() Int => 1\n\ntest \"one\" {\n  expect one() == 1\n}\n";

fn fortisc(args: &[&std::ffi::OsStr]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(args).output().unwrap()
}

#[test]
fn a_test_that_stops_on_a_defect_fails_the_native_run() {
    let dir = std::env::temp_dir().join(format!("fortis-native-test-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text, code) in [("stops.ft", DEFECT, 1), ("passes.ft", PASSING, 0)] {
        let program = dir.join(name);
        std::fs::write(&program, text).unwrap();
        let run = fortisc(&["native".as_ref(), program.as_os_str(), "--tests".as_ref()]);
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert_eq!(run.status.code(), Some(code), "{name}: {stdout}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
