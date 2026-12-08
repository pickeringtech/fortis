//! Editions (LR 4.8): the two-edition fixture on the VM and natively (X-1245; the interpreter runs it in
//! tests/python/edition_rules), and `fortisc migrate` and `fortis migrate` on copies of packages (X-1246).
//!
//! The test-only edition reaches a process only through a build with debug assertions, which reads
//! FORTIS_TEST_EDITION=2, and the reference toolchain's test launcher (X-1328). A debug test run (`cargo test`) runs
//! its own `fortisc`; a release one (`--release`) uses the debug build beside it (`target/debug/fortisc`, which the gate's
//! cargo-build-debug makes) and leaves those tests out, saying so, when there is none. A release `fortisc` refuses
//! edition 2 whatever its environment.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures/editions").join(name)
}

fn run(mut command: Command, test_edition: bool) -> Output {
    command.current_dir(root()).env_remove("FORTIS_TEST_EDITION");
    if test_edition {
        command.env("FORTIS_TEST_EDITION", "2");
    }
    command.output().unwrap()
}

/// The `fortisc` that knows the test-only edition: this test run's own in a debug test run, else the debug build
/// beside it, if there is one (X-1328).
fn test_edition_fortisc() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return Some(PathBuf::from(env!("CARGO_BIN_EXE_fortisc")));
    }
    let debug = root().join("compiler/target/debug").join(format!("fortisc{}", std::env::consts::EXE_SUFFIX));
    if debug.is_file() {
        Some(debug)
    } else {
        eprintln!("no debug build of fortisc (cargo build --manifest-path compiler/Cargo.toml): the test-only edition's process tests are left out");
        None
    }
}

fn fortisc(args: &[&std::ffi::OsStr], test_edition: bool) -> Output {
    let program = if test_edition { test_edition_fortisc().expect("a fortisc that knows the test-only edition") } else { PathBuf::from(env!("CARGO_BIN_EXE_fortisc")) };
    let mut c = Command::new(program);
    c.args(args);
    run(c, test_edition)
}

fn reference(args: &[&std::ffi::OsStr], test_edition: bool) -> Output {
    let mut c = Command::new(fortis_testkit::process::python());
    let script = if test_edition { "tests/python/edition_rules/fortis_test_edition.py" } else { "bin/fortis" };
    c.arg("-I").arg(root().join(script)).args(args);
    run(c, test_edition)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// A scratch directory holding copies of the named packages, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn with(packages: &[PathBuf]) -> Scratch {
        let dir = std::env::temp_dir().join(format!("fortis-editions-cli-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        for p in packages {
            copy(p, &dir.join(p.file_name().unwrap()));
        }
        Scratch(dir)
    }
    fn package(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.path().is_dir() {
            copy(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            if entry.path().is_dir() { stack.push(entry.path()); } else { out.push((entry.path(), std::fs::read(entry.path()).unwrap())); }
        }
    }
    out.sort();
    out
}

#[test]
fn the_two_edition_program_runs_on_the_vm_and_natively() {
    if test_edition_fortisc().is_none() {
        return;
    }
    let app = fixture("edition2.app");
    let checked = fortisc(&["check".as_ref(), app.as_os_str()], true);
    assert_eq!(checked.status.code(), Some(0), "{}", text(&checked.stdout));
    let vm = fortisc(&["vm".as_ref(), app.as_os_str()], true);
    assert!(text(&vm.stdout).contains("observed: edition 2!"), "{}{}", text(&vm.stdout), text(&vm.stderr));
    let tests = fortisc(&["test".as_ref(), "--format".as_ref(), "json".as_ref(), app.as_os_str()], true);
    assert_eq!(tests.status.code(), Some(0), "{}", text(&tests.stdout));
    let native = fortisc(&["native".as_ref(), app.as_os_str()], true);
    assert!(text(&native.stdout).contains("observed: edition 2!"), "{}{}", text(&native.stdout), text(&native.stderr));
}

#[test]
fn a_release_fortisc_refuses_edition_two_whatever_its_environment() {
    // the switch is compiled only into a build with debug assertions (X-1328)
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.args(["check", "--format", "json"]).arg(fixture("edition2.app")).current_dir(root()).env("FORTIS_TEST_EDITION", "2");
    let out = c.output().unwrap();
    if cfg!(debug_assertions) {
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    } else {
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stdout).contains("`edition: 2` is not an edition this toolchain knows; it knows edition 1"), "{}", text(&out.stdout));
    }
}

#[test]
fn edition_two_is_refused_without_the_test_edition_and_its_retired_form_with_it() {
    let refused = fortisc(&["check".as_ref(), "--format".as_ref(), "json".as_ref(), fixture("edition2.app").as_os_str()], false);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stdout).contains("`edition: 2` is not an edition this toolchain knows; it knows edition 1"));
    if test_edition_fortisc().is_none() {
        return;
    }
    let retired = fortisc(&["check".as_ref(), "--format".as_ref(), "json".as_ref(), fixture("edition2.retired").as_os_str()], true);
    assert_eq!(retired.status.code(), Some(1));
    let out = text(&retired.stdout);
    assert!(out.contains("\"line\": 4") && out.contains("edition 2 does not accept `export` on the entry `main`"), "{out}");
}

#[test]
fn migrate_moves_an_edition_one_package_to_edition_two_and_both_toolchains_agree() {
    if test_edition_fortisc().is_none() {
        return;
    }
    let scratch = Scratch::with(&[fixture("edition1.tool")]);
    let tool = scratch.package("edition1.tool");
    let before = snapshot(&tool);
    let listed = fortisc(&["migrate".as_ref(), tool.as_os_str(), "--check".as_ref()], true);
    let reference_listed = reference(&["migrate".as_ref(), tool.as_os_str(), "--check".as_ref()], true);
    let shown = tool.display().to_string();
    let want = format!("{shown}: edition 1; migrating to edition 2\n  src/cli.ft: rewritten by fmt\n  project.yaml: edition: 2\n{shown}: 2 edits; nothing written\n");
    assert_eq!((listed.status.code(), text(&listed.stdout)), (Some(1), want.clone()), "{}", text(&listed.stderr));
    assert_eq!((reference_listed.status.code(), text(&reference_listed.stdout)), (Some(1), want), "{}", text(&reference_listed.stderr));
    assert_eq!(snapshot(&tool), before, "--check writes nothing");

    let migrated = fortisc(&["migrate".as_ref(), tool.as_os_str()], true);
    let out = text(&migrated.stdout);
    assert_eq!(migrated.status.code(), Some(0), "{out}{}", text(&migrated.stderr));
    assert!(out.contains("  before: check passed; 1 test passed (vm)\n") && out.contains("  after: check passed; 1 test passed (vm)\n"), "{out}");
    assert!(out.ends_with(&format!("{shown}: migrated to edition 2\n")), "{out}");
    let cli = std::fs::read_to_string(tool.join("src/cli.ft")).unwrap();
    assert!(cli.contains("\nfunc main(console: Console) {") && !cli.contains("export func main"), "{cli}");
    assert!(std::fs::read_to_string(tool.join("project.yaml")).unwrap().contains("\nedition: 2\n"));
    let again = fortisc(&["migrate".as_ref(), tool.as_os_str()], true);
    assert_eq!((again.status.code(), text(&again.stdout)), (Some(0), format!("{shown}: edition 2 is the latest; nothing to do\n")));
}

#[test]
fn migrate_moves_a_package_without_an_edition_to_edition_one_on_every_backend() {
    let scratch = Scratch::with(&[root().join("conformance/packages/edition.unstated")]);
    let package = scratch.package("edition.unstated");
    let shown = package.display().to_string();
    let migrated = reference(&["migrate".as_ref(), package.as_os_str(), "--backends".as_ref(), "interpreter,vm,native".as_ref()], false);
    let out = text(&migrated.stdout);
    assert_eq!(migrated.status.code(), Some(0), "{out}{}", text(&migrated.stderr));
    let runs = "check passed; 1 test passed (interpreter); 1 test passed (vm); 1 test passed (native); built natively";
    assert_eq!(out, format!("{shown}: no edition stated; migrating to edition 1\n  before: {runs}\n  src/tool.ft: rewritten by fmt\n  project.yaml: edition: 1\n  after: {runs}\n{shown}: migrated to edition 1\n"));
    let manifest = std::fs::read_to_string(package.join("project.yaml")).unwrap();
    assert_eq!(manifest, "schema: fortis.project/v1\nname: edition.unstated\nversion: 1.0.0\nedition: 1\nentry: tool\nexports: [greeting]\ndependencies:\n  fortis: \"1.0\"\n");
}

#[test]
fn migrate_writes_nothing_when_a_test_fails() {
    let scratch = Scratch::with(&[root().join("conformance/packages/edition.unstated")]);
    let package = scratch.package("edition.unstated");
    let greeting = package.join("src/greeting.ft");
    let source = std::fs::read_to_string(&greeting).unwrap().replace("== \"hello, edition\"", "== \"goodbye\"");
    std::fs::write(&greeting, source).unwrap();
    let before = snapshot(&package);
    let refused = fortisc(&["migrate".as_ref(), package.as_os_str()], false);
    assert_eq!(refused.status.code(), Some(1));
    let shown = package.display().to_string();
    assert_eq!(text(&refused.stdout), format!("{shown}: no edition stated; migrating to edition 1\n{shown}: not migrated, nothing written: before: 1 test failed (vm)\n"));
    assert_eq!(snapshot(&package), before);
}

#[test]
fn migrate_refuses_an_unknown_edition_and_an_invalid_invocation() {
    let refused = fortisc(&["migrate".as_ref(), root().join("conformance/packages/edition.unknown").as_os_str(), "--format".as_ref(), "json".as_ref()], false);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stdout).contains("\"rule\": \"LANG-04-11\""), "{}", text(&refused.stdout));
    let reference_refused = reference(&["migrate".as_ref(), root().join("conformance/packages/edition.unknown").as_os_str(), "--format".as_ref(), "json".as_ref()], false);
    assert_eq!((reference_refused.status.code(), text(&reference_refused.stdout)), (Some(1), text(&refused.stdout)));
    for args in [&["migrate", "--backends", "jit"][..], &["migrate", "a", "b"], &["migrate", "--write"]] {
        let os: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_ref()).collect();
        assert_eq!(fortisc(&os, false).status.code(), Some(2), "{args:?}");
        assert_eq!(reference(&os, false).status.code(), Some(2), "{args:?}");
    }
}

/// A scratch directory of packages written here, removed when the test ends.
fn written(files: &[(&str, &str)]) -> Scratch {
    let scratch = Scratch::with(&[]);
    for (path, text) in files {
        let file = scratch.0.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    scratch
}

const LIB: &[(&str, &str)] = &[
    ("lib/project.yaml", "schema: fortis.project/v1\nname: lib\nversion: 1.0.0\nexports: [util]\ndependencies:\n  fortis: \"1.0\"\n"),
    ("lib/src/util.ft", "export pure func twice(n: Int<0..1000>) Int {\n  return n*2\n}\n"),
    ("app/project.yaml", "schema: fortis.project/v1\nname: app\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: \"1.0\"\n  lib: \"1.0.0\"\n"),
    ("app/src/main.ft", "import fortis.host { Console }\nimport lib.util { twice }\n\nfunc main(console: Console) {\n  console.print(\"twice ${twice(3)}\")\n}\n"),
    ("app/tests/main_test.ft", "import lib.util { twice }\n\ntest \"app uses twice\" {\n  expect twice(5) == 10\n}\n"),
];

/// The two toolchains' lines for one invocation, which must be the same (X-1327).
fn both(args: &[&std::ffi::OsStr]) -> (Option<i32>, String) {
    let ours = fortisc(args, false);
    let theirs = reference(args, false);
    assert_eq!((ours.status.code(), text(&ours.stdout)), (theirs.status.code(), text(&theirs.stdout)), "fortisc: {}\nfortis: {}", text(&ours.stderr), text(&theirs.stderr));
    (ours.status.code(), text(&ours.stdout))
}

#[test]
#[cfg(unix)]
fn migrate_never_writes_through_a_link_into_a_dependency_and_both_toolchains_say_so() {
    let scratch = written(LIB);
    let app = scratch.package("app");
    std::os::unix::fs::symlink(scratch.package("lib").join("src/util.ft"), app.join("src/shared.ft")).unwrap();
    let before = (snapshot(&scratch.package("lib")), snapshot(&app));
    for toolchain in ["fortisc", "fortis"] {
        let ran = if toolchain == "fortisc" { fortisc(&["migrate".as_ref(), app.as_os_str()], false) } else { reference(&["migrate".as_ref(), app.as_os_str()], false) };
        let out = text(&ran.stdout);
        assert_eq!(ran.status.code(), Some(1), "{toolchain}: {out}{}", text(&ran.stderr));
        assert!(out.ends_with(&format!("{}: not migrated, nothing written: src/shared.ft: reached through a link (src/shared.ft); migrate writes only regular files inside the package\n", app.display())), "{toolchain}: {out}");
        assert_eq!((snapshot(&scratch.package("lib")), snapshot(&app)), before, "{toolchain} wrote");
    }
}

#[test]
#[cfg(unix)]
fn migrate_never_writes_a_file_another_name_shares_and_both_toolchains_say_so() {
    // the round-2 reproductions (X-1336): a module hard-linked to a dependency's module, and a manifest and a lockfile
    // hard-linked to files outside the package. Both toolchains refuse before writing, and nothing changes.
    let cases: [(&str, &str, fn(&Scratch)); 3] = [
        ("src/shared.ft", "src/shared.ft: a dependency's file; migrate never rewrites a dependency", |s| {
            std::fs::hard_link(s.package("lib").join("src/util.ft"), s.package("app").join("src/shared.ft")).unwrap();
        }),
        ("project.yaml", "project.yaml: a file with 2 names (a hard link); migrate writes only files the package alone names", |s| {
            std::fs::rename(s.package("app").join("project.yaml"), s.0.join("outside.yaml")).unwrap();
            std::fs::hard_link(s.0.join("outside.yaml"), s.package("app").join("project.yaml")).unwrap();
        }),
        ("fortis.lock", "fortis.lock: a file with 2 names (a hard link); migrate writes only files the package alone names", |s| {
            let lock = fortisc(&["lock".as_ref(), s.package("app").as_os_str()], false);
            assert_eq!(lock.status.code(), Some(0));
            let pinned = std::fs::read_to_string(s.package("app").join("fortis.lock")).unwrap();
            let this = concat!("\ncompiler: fortisc ", env!("CARGO_PKG_VERSION"), " sha256:");
            assert!(pinned.contains(this), "{pinned}");
            let pinned = pinned.replace(this, "\ncompiler: fortisc 0.9.0 sha256:");
            std::fs::remove_file(s.package("app").join("fortis.lock")).unwrap();
            std::fs::write(s.0.join("outside.lock"), pinned).unwrap();
            std::fs::hard_link(s.0.join("outside.lock"), s.package("app").join("fortis.lock")).unwrap();
        }),
    ];
    for (path, why, link) in cases {
        let scratch = written(LIB);
        link(&scratch);
        let app = scratch.package("app");
        let before = snapshot(&scratch.0);
        for toolchain in ["fortisc", "fortis"] {
            let ran = if toolchain == "fortisc" { fortisc(&["migrate".as_ref(), app.as_os_str()], false) } else { reference(&["migrate".as_ref(), app.as_os_str()], false) };
            let out = text(&ran.stdout);
            assert_eq!(ran.status.code(), Some(1), "{path} {toolchain}: {out}{}", text(&ran.stderr));
            assert!(out.ends_with(&format!("{}: not migrated, nothing written: {why}\n", app.display())), "{path} {toolchain}: {out}");
            assert_eq!(snapshot(&scratch.0), before, "{path}: {toolchain} wrote");
        }
    }
}

#[test]
fn migrate_prints_records_as_json_lines_and_both_toolchains_agree() {
    // X-1338: `--format json` prints each line as a record; the two toolchains print the same bytes
    let scratch = written(LIB);
    let app = scratch.package("app");
    let (code, out) = both(&["migrate".as_ref(), app.as_os_str(), "--check".as_ref(), "--format".as_ref(), "json".as_ref()]);
    assert_eq!(code, Some(1), "{out}");
    let shown = app.display().to_string();
    let lines: Vec<fortis_diag::Json> = out.lines().map(|l| fortis_diag::Json::parse(l).unwrap()).collect();
    let kinds: Vec<&str> = lines.iter().map(|r| r.get("kind").and_then(fortis_diag::Json::as_str).unwrap()).collect();
    assert_eq!(kinds, ["migrate-plan", "migrate-edit", "migrate-result"], "{out}");
    assert_eq!(out.lines().next().unwrap(), format!("{{\"edition\": null, \"kind\": \"migrate-plan\", \"message\": \"no edition stated; migrating to edition 1\", \"package\": {:?}, \"target\": 1}}", shown));
    let migrated = fortisc(&["migrate".as_ref(), app.as_os_str(), "--format".as_ref(), "json".as_ref()], false);
    let out = text(&migrated.stdout);
    assert_eq!(migrated.status.code(), Some(0), "{out}{}", text(&migrated.stderr));
    let last = fortis_diag::Json::parse(out.lines().last().unwrap()).unwrap();
    assert_eq!((last.get("status").and_then(fortis_diag::Json::as_str), last.get("message").and_then(fortis_diag::Json::as_str)), (Some("migrated"), Some("migrated to edition 1")));
    let run = out.lines().map(|l| fortis_diag::Json::parse(l).unwrap()).find(|r| r.get("kind").and_then(fortis_diag::Json::as_str) == Some("migrate-run")).unwrap();
    assert_eq!(run.get("tests").unwrap().to_line(), r#"{"vm": 1}"#);
    // without a format named, the lines stay text whatever the output is
    let (_, text_lines) = both(&["migrate".as_ref(), app.as_os_str(), "--check".as_ref()]);
    assert_eq!(text_lines, format!("{shown}: edition 1 is the latest; nothing to do\n"));
}

#[test]
fn migrate_takes_a_format_never_a_directory_after_format() {
    let scratch = written(LIB);
    let app = scratch.package("app");
    let before = snapshot(&app);
    for format in [app.as_os_str(), "yaml".as_ref()] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
        c.arg("migrate").arg("--format").arg(format).current_dir(&app);
        assert_eq!(c.output().unwrap().status.code(), Some(2));
        let mut c = Command::new(fortis_testkit::process::python());
        c.arg("-I").arg(root().join("bin/fortis")).arg("migrate").arg("--format").arg(format).current_dir(&app);
        assert_eq!(c.output().unwrap().status.code(), Some(2));
    }
    assert_eq!(snapshot(&app), before);
}

#[test]
fn migrate_finds_dependencies_beside_the_package_however_it_is_named_and_both_toolchains_agree() {
    let scratch = written(LIB);
    let app = scratch.package("app");
    for spelt in [app.join("src").join(".."), app.clone()] {
        let (code, out) = both(&["migrate".as_ref(), spelt.as_os_str(), "--check".as_ref()]);
        assert_eq!(code, Some(1), "{out}");
        let shown = app.display();
        assert_eq!(out, format!("{shown}: no edition stated; migrating to edition 1\n  project.yaml: edition: 1\n{shown}: 1 edit; nothing written\n"));
    }
}

#[test]
fn migrate_relocks_a_v0_package_whose_lockfile_names_another_toolchain_of_the_set() {
    // the v0.6.0 showcase's own lockfile, written by fortisc 0.3.1 (X-1326): it checks with a warning, and migrate
    // writes this toolchain's lockfile with the edition
    let showcase = root().join("examples/showcase/v0.6.0-orders");
    let scratch = Scratch::with(&[showcase.join("orders"), showcase.join("pricing@1.0.0")]);
    let orders = scratch.package("orders");
    assert!(std::fs::read_to_string(orders.join("fortis.lock")).unwrap().contains("\ncompiler: fortisc 0.3.1 sha256:"));
    for toolchain in ["fortisc", "fortis"] {
        let args = ["check".as_ref(), "--format".as_ref(), "json".as_ref(), orders.as_os_str()];
        let checked = if toolchain == "fortisc" { fortisc(&args, false) } else { reference(&args, false) };
        let out = text(&checked.stdout);
        assert_eq!(checked.status.code(), Some(0), "{toolchain}: {out}");
        assert_eq!(out.matches("\"code\": \"E-NAM-021\"").count(), 2, "{toolchain}: {out}");
        assert_eq!(out.matches("\"severity\": \"warning\"").count(), 2, "{toolchain}: {out}");
    }
    let locked = fortisc(&["lock".as_ref(), "--check".as_ref(), orders.as_os_str()], false);
    assert_eq!(locked.status.code(), Some(1), "lock --check still refuses: {}", text(&locked.stdout));
    let (code, out) = both(&["migrate".as_ref(), orders.as_os_str(), "--check".as_ref()]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("\n  project.yaml: edition: 1\n  fortis.lock: locked to this toolchain\n"), "{out}");
    let migrated = fortisc(&["migrate".as_ref(), orders.as_os_str()], false);
    assert_eq!(migrated.status.code(), Some(0), "{}{}", text(&migrated.stdout), text(&migrated.stderr));
    let held = fortisc(&["lock".as_ref(), "--check".as_ref(), orders.as_os_str()], false);
    assert_eq!(held.status.code(), Some(0), "{}", text(&held.stdout));
}

/// Every command that reads a package's lockfile reports its records the same way (LR 4.1; X-1326, X-1337): a
/// compiler pin of the lockfile's own compatibility set is one `E-NAM-021` warning on `check`, `run` and `test` on the
/// interpreter, the VM and natively, and an error for a release build and `lock --check`
/// (tests/cases/editions/lock_runners.json, which tests/python/edition_rules/test_editions.py also reads).
mod lock_runners {
    use super::*;
    use fortis_diag::Json;

    /// The package of LIB, locked by this toolchain and then given another compiler pin of the same set, in a directory
    /// of the row's own (a native build's crate is named by it).
    fn locked(row: &str) -> (Scratch, PathBuf) {
        let scratch = written(LIB);
        let app = scratch.0.join(format!("app_{row}_rs"));
        std::fs::rename(scratch.package("app"), &app).unwrap();
        let lock = fortisc(&["lock".as_ref(), app.as_os_str()], false);
        assert_eq!(lock.status.code(), Some(0), "{}{}", text(&lock.stdout), text(&lock.stderr));
        let file = app.join("fortis.lock");
        let pinned: String = std::fs::read_to_string(&file).unwrap().lines()
            .map(|l| if l.starts_with("compiler: ") { format!("compiler: fortisc 1.0.0 sha256:{}\n", "0".repeat(64)) } else { format!("{l}\n") }).collect();
        std::fs::write(&file, pinned).unwrap();
        (scratch, app)
    }

    /// The records a run wrote, JSON lines on either stream (a native run's `record: ` lines too): code, severity
    /// and the name of what differs.
    fn records(out: &str) -> Json {
        Json::Arr(out.lines().filter_map(|l| {
            let l = l.trim();
            let r = Json::parse(l.strip_prefix("record: ").unwrap_or(l)).ok()?;
            let code = r.get("code")?.clone();
            let name = r.get("fields").and_then(|f| f.get("name")).cloned().unwrap_or(Json::Null);
            Some(Json::Arr(vec![code, r.get("severity").cloned().unwrap_or(Json::Null), name]))
        }).collect())
    }

    fn runner(input: &Json, expect: &Json) {
        let row = input.get("command").and_then(Json::as_str).unwrap().to_string()
            + &input.get("args").and_then(Json::as_arr).unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect::<Vec<_>>().join("_");
        let tag: String = row.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let (scratch, app) = locked(&tag);
        let args: Vec<String> = input.get("args").and_then(Json::as_arr).unwrap().iter().map(|a| a.as_str().unwrap()
            .replace("{app}", &app.display().to_string())
            .replace("{module}", &app.join("src/main.ft").display().to_string())
            .replace("{out}", &scratch.0.join("program").display().to_string())).collect();
        let os: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_ref()).collect();
        let ran = if input.get("command").and_then(Json::as_str) == Some("fortis") { reference(&os, false) } else { fortisc(&os, false) };
        let (stdout, stderr) = (text(&ran.stdout), text(&ran.stderr));
        let shown = format!("{args:?}\nstdout: {stdout}\nstderr: {stderr}");
        assert_eq!(ran.status.code().map(|c| c as i64), expect.get("exit").and_then(Json::as_i64), "{shown}");
        assert_eq!(&records(&format!("{stdout}\n{stderr}")), expect.get("records").unwrap(), "{shown}");
        if let Some(output) = expect.get("output").and_then(Json::as_str) {
            assert!(stdout.lines().any(|l| l == output), "{shown}");
        }
        if let Some(line) = expect.get("text").and_then(Json::as_str) {
            assert_eq!(stderr.matches(line).count(), 1, "{shown}");
            assert!(!stdout.contains("E-NAM-021"), "{shown}");
        }
    }

    fortis_testkit::case_tests!("editions/lock_runners.json", runner;
        reference_check, reference_run, reference_run_module, reference_test, reference_run_on_the_vm,
        reference_run_on_the_vm_as_text, vm_check, vm_run_stdout, vm_run_harness_lines, vm_run_as_text, vm_run_module,
        vm_run_command, vm_tests, vm_test, native_run, native_tests, release_build_refuses, lock_check_refuses
    );
}
