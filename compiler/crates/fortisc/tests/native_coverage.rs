//! D-872: native code measures no coverage (Programme 8.1: `fortis test` and `fortisc test` do), so `fortisc native`
//! refuses the coverage options loudly, naming the runners that measure, rather than building and running the tests
//! without them and exiting 0.
use std::path::Path;
use std::process::{Command, Output};

const TESTED: &str = "func one() Int => 1\n\ntest \"one\" {\n  expect one() == 1\n}\n";

fn fortisc(args: &[&std::ffi::OsStr]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(args).output().unwrap()
}

#[test]
fn native_tests_refuse_each_coverage_option() {
    let dir = std::env::temp_dir().join(format!("fortis-native-coverage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("tested.ft");
    std::fs::write(&program, TESTED).unwrap();
    for option in [&["--coverage"][..], &["--coverage-min", "90"], &["--coverage-out", "cover.lcov"]] {
        let mut args: Vec<&std::ffi::OsStr> = vec!["native".as_ref(), program.as_os_str(), "--tests".as_ref()];
        args.extend(option.iter().map(|a| std::ffi::OsStr::new(*a)));
        let run = fortisc(&args);
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(2), "{option:?}: {stderr}");
        assert!(stderr.contains(option[0]) && stderr.contains("fortis test") && stderr.contains("fortisc test"), "{stderr}");
        // refused before anything is lowered, built or run
        assert!(!String::from_utf8_lossy(&run.stdout).contains("observed:"), "{option:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
