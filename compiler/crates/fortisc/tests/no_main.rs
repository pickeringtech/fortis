//! D-885: a program with nothing to run is refused by `build` (and `--emit-only`), with the message the VM gives,
//! rather than producing an executable that does nothing and exits 0 (4.6). The native conformance harness
//! (`fortisc native`) still lowers and builds a library-only program: that is its check that the program lowers.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const LIBRARY_ONLY: &str = "import fortis.host { Console }\n\nfunc hello(out: Console) {\n    out.print(\"hi\")\n}\n";

fn fortisc(args: &[&std::ffi::OsStr]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(args).output().unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-no-main-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn refused(program: &Path, out: &Path, extra: &[&str], message: &str) {
    let mut args: Vec<&std::ffi::OsStr> = vec!["build".as_ref(), program.as_os_str(), "--out".as_ref(), out.as_os_str()];
    args.extend(extra.iter().map(|a| std::ffi::OsStr::new(*a)));
    let built = fortisc(&args);
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert_eq!(built.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(&format!("not built: {message}")), "{stderr}");
    assert!(!out.exists(), "a refused build leaves no executable");
}

#[test]
fn a_file_without_main_is_not_built() {
    let dir = scratch("file");
    let program = dir.join("library.ft");
    std::fs::write(&program, LIBRARY_ONLY).unwrap();
    refused(&program, &dir.join("library.bin"), &[], "no main");
    refused(&program, &dir.join("emitted.bin"), &["--emit-only"], "no main");
    let vm = fortisc(&["vm".as_ref(), program.as_os_str()]);
    assert!(String::from_utf8_lossy(&vm.stdout).contains("observed: dynamic:no main"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_package_without_an_entry_module_is_not_built() {
    let dir = scratch("package");
    let package = dir.join("noentry");
    std::fs::create_dir_all(package.join("src")).unwrap();
    std::fs::write(package.join("project.yaml"), "schema: fortis.project/v1\nname: noentry\nversion: 0.1.0\nexports: []\ndependencies:\n  fortis: \"1.0\"\n").unwrap();
    std::fs::write(package.join("src/app.ft"), LIBRARY_ONLY).unwrap();
    refused(&package, &dir.join("noentry.bin"), &[], "the manifest names no entry module");
    std::fs::remove_dir_all(&dir).unwrap();
}
