//! D-2030 (X-1275): a package directory is named once, for every command, so that its dependencies are found in the
//! directory that holds it (LR 4.1), however the operand is spelt: `.` from inside it, `..` from its `src`, `../NAME`
//! from inside it, and its absolute path all give the same records, and the VM runs it the same way. Before, `.` made
//! the package its own search directory, so a dependency beside it was `E-NAM-001` at the manifest.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()
}

fn run(cwd: &Path, args: &[&str]) -> (Vec<String>, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).current_dir(cwd).output().unwrap();
    (String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect(), out.status.code())
}

#[test]
fn every_spelling_of_a_package_checks_alike() {
    for package in ["acme.app", "exec.aliastypes"] {
        let dir = root().join("conformance/packages").join(package);
        let absolute = dir.display().to_string();
        let named = run(&root(), &["check", "--format", "json", &absolute]);
        assert!(!named.0.iter().any(|l| l.contains("E-NAM-001")), "{package}: {:?}", named.0);
        let sibling = format!("../{package}");
        for (cwd, operand) in [(dir.clone(), "."), (dir.clone(), "./"), (dir.join("src"), ".."), (dir.clone(), sibling.as_str())] {
            assert_eq!(run(&cwd, &["check", "--format", "json", operand]), named, "{package}: `{operand}` from {}", cwd.display());
        }
    }
}

#[test]
fn the_vm_runs_a_package_named_dot_with_its_dependencies() {
    let dir = root().join("conformance/packages/exec.aliastypes");
    let (lines, status) = run(&dir, &["vm", "."]);
    assert_eq!(status, Some(0), "{lines:?}");
    assert!(lines.iter().any(|l| l == "observed: right 2 9|kept|none|2 items, via right 3 1"), "{lines:?}");
}

/// D-2119 (X-1108): a `..` after a link resolves as the operating system resolves it, for a package directory and for
/// a module file named through one. `alias/link/../app`, `alias/link` a link to `real/sub`, is the package `real/app`,
/// whose dependencies are beside it in `real/`; `alias/app`, a link to `real/app` with no `..`, keeps its spelling and
/// searches `alias/`, whose `value` gives a `Bool` (tests/python/diagnostic_records/test_search_dir.py alike).
#[cfg(unix)]
#[test]
fn a_parent_after_a_link_searches_beside_the_resolved_package() {
    let base = std::env::temp_dir().join(format!("fortisc-link-parent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let write = |path: &str, text: &str| {
        let path = base.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    for (folder, value) in [("real", "Int => 1"), ("alias", "Bool => true")] {
        write(&format!("{folder}/dep/project.yaml"), "name: dep\nversion: 1.0.0\nexports: [value]\n");
        write(&format!("{folder}/dep/src/value.ft"), &format!("export pure func value() {value}\n"));
    }
    write("real/app/project.yaml", "name: app\nversion: 1.0.0\nentry: main\ndependencies:\n  dep: 1.0.0\n");
    write("real/app/src/main.ft", "import dep.value { value }\n\nfunc main() {\n  let n: Int = value()\n}\n");
    std::fs::create_dir_all(base.join("real/sub")).unwrap();
    std::os::unix::fs::symlink(base.join("real/sub"), base.join("alias/link")).unwrap();
    std::os::unix::fs::symlink(base.join("real/app"), base.join("alias/app")).unwrap();
    let codes = |path: &Path, action: &str| {
        let (lines, status) = run(&root(), &[action, "--format", "json", &path.display().to_string()]);
        (lines.iter().filter(|l| l.starts_with('{')).map(|l| l.split("\"code\": \"").nth(1).unwrap_or("").split('"').next().unwrap().to_string()).collect::<Vec<_>>(), status)
    };
    let resolved = base.join("alias/link/../app");
    let lexical = base.join("alias/app");
    for path in [resolved.clone(), resolved.join("src/main.ft")] {
        assert_eq!(codes(&path, "check"), (vec![], Some(0)), "{}", path.display());
        assert_eq!(run(&root(), &["vm", &path.display().to_string()]).1, Some(0), "{}", path.display());
    }
    for path in [lexical.clone(), lexical.join("src/main.ft")] {
        assert_eq!(codes(&path, "check"), (vec!["E-TYP-040".to_string()], Some(1)), "{}", path.display());
    }
    std::fs::remove_dir_all(&base).unwrap();
}
