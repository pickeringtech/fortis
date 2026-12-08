//! v0.9 S0 (R2): the workspace's records are `fortisc check DIR`'s, line for line, on three corpus packages: one with
//! package dependencies (which today's incremental database refuses), one with an architecture record (which it does
//! not yet give) and one with project lint settings.
use std::path::Path;
use std::process::Command;

use fortis_query_db::workspace::Workspace;

#[test]
fn workspace_records_equal_the_check_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    for package in ["acme.app", "architecture.application-adapter", "t6.lint.strict"] {
        let dir = root.join("conformance/packages").join(package);
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(&dir).output().unwrap();
        let printed: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect();
        let ws = Workspace::open(&dir).unwrap();
        let held: Vec<String> = ws.records().iter().map(|r| r.to_json_line()).collect();
        assert!(!printed.is_empty(), "{package}: the command printed no records");
        assert_eq!(held, printed, "{package}");
        // the exit status follows the records, as the command's does
        assert_eq!(out.status.code(), Some(if ws.records().iter().any(|r| r.severity == "error") { 1 } else { 0 }), "{package}");
    }
}

/// v0.9 stream D (R2, D-1695): a file outside every package is a workspace of its own, whose records are
/// `fortisc check FILE`'s; and a package the incremental queries answer gives the command's records too.
#[test]
fn a_standalone_file_and_an_incremental_package_equal_the_check_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let check = |target: &Path| -> Vec<String> {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(target).output().unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
    };
    for file in ["examples/01_hello.ft", "conformance/programs/callback_consume_effects_bad.ft"] {
        let target = root.join(file);
        let ws = Workspace::open(&target).unwrap();
        assert_eq!(ws.mode(), "file", "{file}");
        let held: Vec<String> = ws.records().iter().map(|r| r.to_json_line()).collect();
        assert_eq!(held, check(&target), "{file}");
    }
    for package in ["bad.bare.variant.scope", "g4.identity"] {
        let dir = root.join("conformance/packages").join(package);
        let ws = Workspace::open(&dir).unwrap();
        assert_eq!(ws.mode(), "incremental", "{package}");
        let held: Vec<String> = ws.records().iter().map(|r| r.to_json_line()).collect();
        assert!(!held.is_empty(), "{package}");
        assert_eq!(held, check(&dir), "{package}");
    }
}

/// D-1742: `Workspace::module_records` (what `fortis mcp` and `fortis lsp` give for one module) is `fortisc check
/// FILE`'s output, line for line: for every module of corpus packages, and for the two fallbacks (a sibling that
/// does not parse; a sibling with a name error), in scratch packages under the build directory.
#[test]
fn module_records_equal_the_check_command_for_one_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let check = |target: &Path| -> Vec<String> {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(target).output().unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
    };
    let modules = |dir: &Path| -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.join("src"), dir.join("tests")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default() {
                if e.is_dir() { stack.push(e) } else if e.extension().is_some_and(|x| x == "ft") { out.push(e) }
            }
        }
        out.sort();
        out
    };
    let mut compared = 0;
    for package in ["acme.app", "architecture.application-adapter", "t6.lint.strict", "bad.bare.variant.scope", "g4.identity", "t3.ignored", "bad.imported.const"] {
        let dir = root.join("conformance/packages").join(package);
        let ws = Workspace::open(&dir).unwrap();
        for file in modules(&dir) {
            let held: Vec<String> = ws.module_records(&file, &fortis_diag::paths::shown(&file)).unwrap().iter().map(|r| r.to_json_line()).collect();
            assert_eq!(held, check(&file), "{}", file.display());
            compared += 1;
        }
    }
    assert!(compared >= 10, "{compared}");
    // the fallbacks, in scratch packages
    let scratch = root.join("build").join(format!("workspace-module-records-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let manifest = "schema: fortis.project/v1\nname: probe\nversion: 0.1.0\nentry: app\nexports: []\ndependencies:\n  fortis: \"1.0\"\n";
    let app = "import fortis.host { Console }\nimport probe.lib { double }\n\nfunc main(console: Console) {\n  console.print(\"${double(200)}\")\n}\n";
    for (name, lib) in [("unparsed", "export func double(x: Int<0..100>) Int => x * 2\nexport func oops() Int => \n"), ("unnamed", "import probe.nothere { zed }\nexport func double(x: Int<0..100>) Int => x * 2\n"), ("clean", "export func double(x: Int<0..100>) Int => x * 2\n")] {
        let dir = scratch.join(name);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("project.yaml"), manifest).unwrap();
        std::fs::write(dir.join("src/app.ft"), app).unwrap();
        std::fs::write(dir.join("src/lib.ft"), lib).unwrap();
        let ws = Workspace::open(&dir).unwrap();
        for file in [dir.join("src/app.ft"), dir.join("src/lib.ft")] {
            let held: Vec<String> = ws.module_records(&file, &fortis_diag::paths::shown(&file)).unwrap().iter().map(|r| r.to_json_line()).collect();
            let printed = check(&file);
            assert_eq!(held, printed, "{name}: {}", file.display());
            if name != "clean" && file.ends_with("src/app.ft") {
                assert!(!printed.is_empty(), "{name}: the batch check reports the module");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
