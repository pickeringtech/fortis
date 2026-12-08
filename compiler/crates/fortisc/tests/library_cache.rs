//! D-2240: `fortisc run`, `vm`, `test` and `validate` read the core library's typed IR from build/library-mir when
//! this toolchain built it for this library (fortis_mir::cache). Each command gives the same output, byte for byte,
//! with the cache off, filling it, reading it and verifying it, from the repository and from another working
//! directory, and on a program that does not parse.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn run(args: &[&str], cwd: &Path, mode: Option<&str>, edition: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    cmd.args(args).current_dir(cwd).env_remove("FORTIS_FAULT").env_remove("FORTIS_TEST_EDITION");
    if edition {
        cmd.env("FORTIS_TEST_EDITION", "2");
    }
    match mode {
        Some(m) => cmd.env(fortis_mir::cache::ENV, m),
        None => cmd.env_remove(fortis_mir::cache::ENV),
    };
    cmd.output().unwrap()
}

fn same(a: &Output, b: &Output, what: &str) {
    assert_eq!(a.status.code(), b.status.code(), "{what}: the exit status");
    assert_eq!(String::from_utf8_lossy(&a.stdout), String::from_utf8_lossy(&b.stdout), "{what}: standard output");
    assert_eq!(String::from_utf8_lossy(&a.stderr), String::from_utf8_lossy(&b.stderr), "{what}: standard error");
}

#[test]
fn every_command_gives_the_same_output_with_and_without_the_cache() {
    let root = root();
    let other = std::env::temp_dir().join(format!("fortis-library-cache-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&other).unwrap();
    let broken = other.join("broken.ft");
    std::fs::write(&broken, "func main( {\n").unwrap();
    let hello = root.join("examples/01_hello.ft");
    let tests = root.join("examples/09_tests.ft");
    let corpus = root.join("conformance/corpus/LR-14-01.ft");
    let cases: Vec<Vec<String>> = vec![
        vec!["vm".into(), hello.display().to_string()],
        vec!["vm".into(), "--stdout".into(), hello.display().to_string(), "--".into(), "one".into()],
        vec!["run".into(), hello.display().to_string()],
        vec!["test".into(), tests.display().to_string()],
        vec!["test".into(), corpus.display().to_string()],
        vec!["validate".into(), tests.display().to_string()],
        vec!["vm".into(), broken.display().to_string()],
        vec!["test".into(), broken.display().to_string()],
    ];
    for args in &cases {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        for (cwd, edition) in [(root.as_path(), false), (other.as_path(), false), (root.as_path(), true)] {
            let what = format!("fortisc {} (in {}; test edition {edition})", args.join(" "), cwd.display());
            let fresh = run(&args, cwd, Some("off"), edition);
            // filling or reading the cache, then reading it, then checking it against a fresh build
            same(&fresh, &run(&args, cwd, None, edition), &what);
            same(&fresh, &run(&args, cwd, None, edition), &what);
            same(&fresh, &run(&args, cwd, Some("verify"), edition), &what);
        }
    }
    let _ = std::fs::remove_dir_all(&other);
}
