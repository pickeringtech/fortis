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

/// D-2362: a warning on the manifest or the lockfile judges no module. A lockfile that pins another compiler of its
/// compatibility set warns on every check (X-1326), as each one written by the release before does, and the module is
/// still type-checked: by `fortisc check FILE`, and by the language server and the agent protocol.
#[test]
fn a_lockfile_warning_does_not_stop_the_check_of_one_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let scratch = root.join("build").join(format!("workspace-lock-warning-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let dir = scratch.join("shop");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\n").unwrap();
    let file = dir.join("src/main.ft");
    std::fs::write(&file, "func main() {\n  let n: Int = \"a\"\n}\n").unwrap();
    let (mut lock, _) = fortis_names::lock::Lock::compute(&dir, &scratch).unwrap();
    lock.compiler = "stale".into();
    std::fs::write(dir.join("fortis.lock"), lock.render()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(&file).output().unwrap();
    let held = Workspace::open(&dir).unwrap().module_records(&file, &fortis_diag::paths::shown(&file)).unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(held.iter().map(|r| (r.code.as_str(), r.severity)).collect::<Vec<_>>(), [("E-NAM-021", "warning"), ("E-TYP-040", "error")]);
    // the lockfile's record names the digest of the binary that read it, this test's or the command's; the module's is one
    let printed: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect();
    assert_eq!((printed.len(), printed.last()), (2, held.last().map(|r| r.to_json_line()).as_ref()));
    assert_eq!(out.status.code(), Some(1));
}

/// D-2363: a package named relative to the working directory gives the records it gives by its whole path, the
/// unused import's file included, which was named as the command spelt it.
#[test]
fn a_package_named_from_the_working_directory_gives_the_same_records() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let scratch = root.join("build").join(format!("workspace-relative-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("shop/src")).unwrap();
    std::fs::write(scratch.join("shop/project.yaml"), "name: shop\nversion: 1.0.0\nexports: [api]\n").unwrap();
    std::fs::write(scratch.join("shop/src/api.ft"), "import fortis.host { Clock }\n\nexport pure func one() Int => 1\n").unwrap();
    let check = |target: &Path| -> Vec<String> {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(target).current_dir(&scratch).output().unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
    };
    let (whole, named, module) = (check(&scratch.join("shop")), check(Path::new("shop")), check(Path::new("shop/src/api.ft")));
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(whole.len() == 1 && whole[0].contains("E-NAM-007"), "{whole:?}");
    assert_eq!((&named, &module), (&whole, &whole));
}

/// D-2364: a module that a kit's head elaborates, checked on its own from another directory, has the records that its
/// package's check gives it: at the source's lines, and the kit's finding alone when the head is malformed. The core's
/// records name the module as the package does and the command as it was spelt, and the two were not matched.
#[test]
fn a_kit_module_checked_on_its_own_has_its_packages_records() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let scratch = root.join("build").join(format!("workspace-kit-module-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("shop/src")).unwrap();
    std::fs::write(scratch.join("shop/project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\n").unwrap();
    let source = std::fs::read_to_string(root.join("conformance/programs/app_head_ok.ft")).unwrap();
    let file = scratch.join("shop/src/main.ft");
    let check = |target: &Path| -> Vec<(String, usize)> {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["check", "--format", "json"]).arg(target).current_dir(&scratch).output().unwrap();
        records(String::from_utf8(out.stdout).unwrap().lines().map(|l| fortis_diag::Record::from_json(&fortis_diag::Json::parse(l).unwrap()).unwrap()).collect())
    };
    fn records(found: Vec<fortis_diag::Record>) -> Vec<(String, usize)> {
        found.into_iter().map(|r| (r.code, r.line)).collect()
    }
    let wrong = format!("{source}\nfunc wrong() {{\n  let n: Int = \"a\"\n}}\n");
    let at = wrong.lines().position(|l| l.contains("let n: Int")).unwrap() + 1;
    let head = source.lines().position(|l| l.contains("application ")).unwrap();
    let malformed: String = wrong.lines().enumerate().map(|(i, l)| if i == head { format!("{l}\n  nonsense: 3\n") } else { format!("{l}\n") }).collect();
    let mut seen = Vec::new();
    for text in [&wrong, &malformed] {
        std::fs::write(&file, text).unwrap();
        let held = Workspace::open(&scratch.join("shop")).unwrap().module_records(&file, &fortis_diag::paths::shown(&file)).unwrap();
        seen.push((check(Path::new("shop")), check(Path::new("shop/src/main.ft")), records(held)));
    }
    let _ = std::fs::remove_dir_all(&scratch);
    let [typed, refused] = &seen[..] else { unreachable!() };
    assert_eq!(typed.0, [("E-TYP-040".to_string(), at)]);
    assert!(refused.0.len() == 1 && refused.0[0].0.starts_with("E-APP-"), "{refused:?}");
    for (package, file, held) in &seen {
        assert_eq!((file, held), (package, package));
    }
}
