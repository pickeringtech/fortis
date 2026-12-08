//! X-1226, X-1297: every command reads a user's file through the one judgement `check` gives it, and refuses what it
//! refuses with `check`'s first record: `check`, `effects`, `summaries`, `ir`, `decls`, `cfg`, `elaborate` and `fmt`
//! in each of its modes (`fmt` without `--layout` writes the modifiers' canonical order first, the one refusal it
//! fixes). The judgement's first finding is the first in source order, and a correction inside a string's hole is
//! given only when the whole file holds it (X-1298) (tests/cases/syntax/command_reading.json, shared with the
//! reference's tests/python/syntax/test_command_reading.py).
use fortis_testkit::Json;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The first record a command writes, on either stream, as (code, line, column, whether it carries a correction).
fn first_record(args: &[&str], file: &str) -> (Option<Json>, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).arg(file).args(["--format", "json"]).output().unwrap();
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let record = text.lines().filter(|l| l.starts_with('{')).filter_map(|l| Json::parse(l).ok()).find(|j| j.get("code").is_some());
    let shown = record.map(|r| Json::obj([
        ("code", r.get("code").unwrap().clone()),
        ("line", r.get("line").unwrap().clone()),
        ("column", r.get("column").unwrap().clone()),
        ("correction", Json::Bool(r.get("correction").is_some_and(|c| !matches!(c, Json::Null)))),
    ]));
    (shown, out.status.code().unwrap_or(-1))
}

fn check(input: &Json, expect: &Json) {
    let dir = std::env::temp_dir().join(format!("fortisc-reading-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("probe.ft");
    std::fs::write(&file, input.get("source").unwrap().as_str().unwrap()).unwrap();
    let file = file.display().to_string();
    let (checked, formatted) = (expect.get("check").unwrap(), expect.get("fmt").unwrap());
    let refused = !matches!(checked, Json::Null);
    for args in [&["check"][..], &["effects"], &["summaries"], &["ir"], &["decls"], &["cfg"], &["elaborate"], &["fmt", "--layout", "--check"], &["fmt", "--claims", "--check"]] {
        let (record, status) = first_record(args, &file);
        if refused {
            assert_eq!(record.as_ref(), Some(checked), "{args:?}");
            assert_eq!(status, 1, "{args:?}");
        } else {
            assert!(record.is_none() && status == 0, "{args:?}: {record:?} exit {status}");
        }
    }
    // `fmt` writes the modifiers' canonical order, the one refusal it fixes, and then refuses what `check` refuses
    let (record, status) = first_record(&["fmt", "--no-migrate"], &file);
    if !matches!(formatted, Json::Null) {
        assert_eq!(record.as_ref(), Some(formatted));
        assert_eq!(status, 1);
    } else {
        assert!(record.is_none() && status == 0, "fmt: {record:?} exit {status}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

fortis_testkit::case_tests!("syntax/command_reading.json", check;
    modifier_order, operator_families, hole_modifiers, statements_alone, statement_with_lambda,
    statement_after_a_declaration, hole_modifiers_before_tree_modifiers, tree_modifiers_before_hole_modifiers,
    hole_modifiers_before_tree_operators, tree_operators_before_hole_modifiers, semicolon_in_a_hole_block,
    semicolon_ending_a_hole, semicolon_between_statements, clean_module, unexpected_character
);

/// X-1297: `trace` reads each module as `check` does: a module the judgement refuses is not traced, and the trace fails.
#[test]
fn trace_fails_on_a_module_check_refuses() {
    let dir = std::env::temp_dir().join(format!("fortisc-reading-trace-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("specs")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\nspecs: [specs]\nfeatures:\n  core: { spec: specs/core.md, modules: [main] }\n").unwrap();
    std::fs::write(dir.join("specs/core.md"), "# Core\n\n## SHOP-CORE-01 One\n").unwrap();
    let trace = |main: &str| {
        std::fs::write(dir.join("src/main.ft"), main).unwrap();
        Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["trace", dir.to_str().unwrap(), "--format", "json"]).output().unwrap().status.code()
    };
    assert_eq!(trace("// implements SHOP-CORE-01\nexport pure noalloc func one() Int => 1\n\nfunc main() {\n  discard one()\n}\n"), Some(0));
    assert_eq!(trace("// implements SHOP-CORE-01\nexport noalloc pure func one() Int => 1\n\nfunc main() {\n  discard one()\n}\n"), Some(1));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A command's run: (exit status, standard output, standard error).
fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(args).output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A package directory under the system's temporary directory, with these files.
fn package(tag: &str, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fortisc-reading-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

const ANALYSIS: [&str; 5] = ["summaries", "ir", "decls", "cfg", "elaborate"];

/// X-1297, D-2038, D-2040: a module of a package is read in its package by every analysis command, `elaborate`
/// included, and a refused reading writes its records to standard error and nothing to standard output.
#[test]
fn a_module_is_read_in_its_package_and_a_refusal_writes_no_output() {
    let dir = package("sibling", &[
        ("project.yaml", b"name: shop\nversion: 1.0.0\nentry: main\n"),
        ("src/util.ft", b"export noalloc pure func one() Int => 1\n"),
        ("src/main.ft", b"import shop.util { one }\n\nfunc main() {\n  discard one()\n}\n"),
        ("alone.ft", b"func main() {\n  let s = \"caf\xe9\"\n}\n"),
    ]);
    let main = dir.join("src/main.ft").display().to_string();
    for command in ANALYSIS.iter().chain(&["effects"]) {
        let (status, out, err) = run(&[command, &main, "--format", "json"]);
        assert_eq!(status, 1, "{command}: {out}{err}");
        let text = if *command == "effects" { &out } else { assert_eq!(out, "", "{command}"); &err };
        assert!(text.contains("E-SYN-014"), "{command}: {text}");
    }
    // a file that is not UTF-8: the read failure's record is on standard error too
    let alone = dir.join("alone.ft").display().to_string();
    for command in ANALYSIS {
        let (status, out, err) = run(&[command, &alone, "--format", "json"]);
        assert_eq!((status, out.as_str()), (1, ""), "{command}");
        assert!(err.contains("not UTF-8"), "{command}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// X-1297, D-2039: a lockfile whose text cannot be read stops every reading; its pins stop none, though `check` still
/// verifies them.
#[test]
fn a_lockfile_s_text_stops_every_reading_and_its_pins_none() {
    let source: &[(&str, &[u8])] = &[("project.yaml", b"name: shop\nversion: 1.0.0\nentry: main\n"), ("src/main.ft", b"func main() {\n}\n")];
    let repeated = package("lock-text", &[source[0], source[1], ("fortis.lock", b"schema: fortis.lock/v1\nroot: shop@1.0.0\nroot: shop@1.0.0\ncompiler: c\nstdlib: s\nrust: r\npackages:\n")]);
    let stale = package("lock-pins", &[source[0], source[1], ("fortis.lock", b"schema: fortis.lock/v1\nroot: shop@1.0.0\ncompiler: c\nstdlib: s\nrust: r\npackages:\n")]);
    for dir in [&repeated, &stale] {
        let pins = dir == &stale;
        for target in [dir.display().to_string(), dir.join("src/main.ft").display().to_string()] {
            for command in ANALYSIS.iter().chain(&["effects"]) {
                let (status, out, err) = run(&[command, &target, "--format", "json"]);
                assert_eq!(status, if pins { 0 } else { 1 }, "{command} {target}: {out}{err}");
                assert_eq!(format!("{out}{err}").contains("E-NAM-02"), !pins, "{command} {target}: {out}{err}");
            }
            let (status, out, err) = run(&["fmt", "--layout", "--check", &target]);
            assert_eq!(status, if pins { 0 } else { 1 }, "fmt {target}: {out}{err}");
        }
        let (status, out, _) = run(&["check", &dir.display().to_string(), "--format", "json"]);
        assert_eq!(status, 1);
        assert!(out.contains(if pins { "E-NAM-021" } else { "the lockfile cannot be read" }), "{out}");
    }
    std::fs::remove_dir_all(&repeated).unwrap();
    std::fs::remove_dir_all(&stale).unwrap();
}
