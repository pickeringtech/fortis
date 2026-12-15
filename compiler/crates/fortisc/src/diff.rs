//! `fortisc diff OLD NEW [--explain] [--format json|text]` (v0.9 R3; PROG-PRD-03): the guarantee records of a change,
//! in the shape of reference/schemas/review.schema.json (fortis_types::diff).
//!
//! OLD and NEW are two module files or two package directories. Each is checked as `fortisc check` checks it; when
//! either fails to check, its records are printed as `check` prints them and the status is 1. Otherwise the
//! command writes one `guarantee` record per change and then a `diff-summary` record, as JSON lines on a pipe and
//! as text on a terminal (PROG-DIA-07), and the status is 0 whether or not anything changed. An invalid invocation
//! (a missing or extra argument, an unknown option, a path that does not exist, a file against a directory) is
//! status 2 (Programme 9.2). `--explain` adds the checker's reason for each change.

use std::path::Path;
use std::process::ExitCode;

use fortis_diag::paths::shown;
use fortis_diag::Record;
use fortis_types::diff;

/// The command's options, or the reason the invocation is invalid.
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub old: String,
    pub new: String,
    pub explain: bool,
    /// `--format json|text` (`--json` is `--format json`); None follows the terminal
    pub json: Option<bool>,
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut paths = Vec::new();
    let (mut explain, mut json) = (false, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--explain" => explain = true,
            "--json" => json = Some(true),
            "--format" => {
                json = match args.get(i + 1).map(String::as_str) {
                    Some("json") => Some(true),
                    Some("text") => Some(false),
                    _ => return Err("--format takes json or text".into()),
                };
                i += 1;
            }
            a if a.starts_with("--") => return Err(format!("unknown option {a}")),
            a => paths.push(a.to_string()),
        }
        i += 1;
    }
    let [old, new]: [String; 2] = paths.try_into().map_err(|_| "expected two paths, OLD and NEW".to_string())?;
    for p in [&old, &new] {
        if !Path::new(p).exists() {
            return Err(format!("{p}: no such file or directory"));
        }
    }
    if Path::new(&old).is_dir() != Path::new(&new).is_dir() {
        return Err("OLD and NEW must both be files or both be package directories".into());
    }
    Ok(Options { old, new, explain, json })
}

/// The module name of a single file: its name without `.ft` (X-1200).
pub fn module_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// A file's package and its module path there, when it is a module of a package: a test-only module (`tests.check`)
/// too, which the package comparison reads and leaves out, so that comparing two of its files gives what comparing
/// the packages gives for it, under the name the walk gives it (D-2023).
fn package_module(path: &Path) -> Option<(std::path::PathBuf, String)> {
    crate::enclosing_package(path)
}

/// The module each side of a file comparison is named as (X-1200, X-1292): a module of a package is its path there,
/// so a file comparison names what a package comparison names; a file in no package takes the other side's module
/// when that one is a package's, else the new file's name, since the two are versions of one module.
pub fn side_modules(old: &Path, new: &Path) -> (String, String) {
    match (package_module(old).map(|p| p.1), package_module(new).map(|p| p.1)) {
        (Some(o), Some(n)) => (o, n),
        (Some(o), None) => (o.clone(), o),
        (None, Some(n)) => (n.clone(), n),
        (None, None) => (module_name(new), module_name(new)),
    }
}

/// The checked state of one side; `module` names a file's module. A module of a package is read from its
/// package's state (`diff::module_state`), so that a file comparison gives what the package comparison gives for it:
/// its module path, its layer and its package's identity without the version (X-1292).
fn state(path: &Path, module: &str) -> Result<diff::State, Vec<Record>> {
    let shown = shown(&path);
    if path.is_dir() {
        return diff::package_state(path, path);
    }
    if let Some((dir, path_in_package)) = package_module(path) {
        return diff::module_state(&dir, &path_in_package, &shown);
    }
    let src = crate::read_module(path);
    let parsed = fortis_syntax::parse_module(&src).map_err(|_| crate::check_file_in_context(&shown))?;
    let directory = crate::package_dir_of(path);
    let unit = directory.as_deref().map_or(fortis_types::check::Unit::Alone(&shown), |dir| fortis_types::check::Unit::Package { dir, file: path });
    diff::file_state(&parsed, &src, unit, module, &shown)
}

/// The records `fortisc check PATH` prints for one side.
fn check_records(path: &Path) -> Vec<Record> {
    if let Some(record) = crate::path_refusal(path).or_else(|| crate::source_refusal(path)) {
        return vec![record];
    }
    crate::EMITTED_WARNINGS.with(|seen| seen.borrow_mut().clear());
    let mut records = crate::command_records(path, &fortis_types::api::WarningOptions::default());
    crate::with_di_records(&mut records, path);
    records
}

/// `fortisc diff ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String]) -> ExitCode {
    use std::io::IsTerminal;
    let options = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("fortisc diff: {e}");
            eprintln!("usage: fortisc diff OLD NEW [--explain] [--format json|text]");
            return ExitCode::from(2);
        }
    };
    let json = options.json.unwrap_or_else(|| !std::io::stdout().is_terminal());
    let (old, new) = (Path::new(&options.old), Path::new(&options.new));
    // each side checks as `fortisc check` checks it, or its records are the answer
    let mut failed = false;
    for side in [old, new] {
        let records = check_records(side);
        if records.iter().any(|r| r.severity == "error") {
            crate::emit_records(&records, json);
            failed = true;
        }
    }
    if failed {
        return ExitCode::FAILURE;
    }
    let (old_module, new_module) = side_modules(old, new);
    let (before, after) = match (state(old, &old_module), state(new, &new_module)) {
        (Ok(b), Ok(a)) => (b, a),
        (b, a) => {
            for errors in [b.err(), a.err()].into_iter().flatten() {
                crate::emit_records(&errors, json);
            }
            return ExitCode::FAILURE;
        }
    };
    let records = diff::records(&diff::compare(&before, &after), &options.old, &options.new, options.explain);
    let out = if json { records.iter().map(|r| r.to_record_line() + "\n").collect() } else { diff::text(&records) };
    // a closed pipe ends the command quietly, as `outln!` does
    use std::io::Write;
    let _ = std::io::stdout().write_all(out.as_bytes());
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn invalid_invocations_are_refused() {
        assert!(parse(&[]).is_err());
        assert!(parse(&args(&["Cargo.toml"])).is_err());
        assert!(parse(&args(&["Cargo.toml", "Cargo.toml", "Cargo.toml"])).is_err());
        assert!(parse(&args(&["Cargo.toml", "no-such-file.ft"])).is_err());
        assert!(parse(&args(&["Cargo.toml", "src"])).is_err());
        assert!(parse(&args(&["Cargo.toml", "Cargo.toml", "--format", "yaml"])).is_err());
        assert!(parse(&args(&["Cargo.toml", "Cargo.toml", "--bogus"])).is_err());
        assert_eq!(main(&[]), ExitCode::from(2));
    }

    #[test]
    fn options_are_read_in_any_order() {
        let o = parse(&args(&["--explain", "Cargo.toml", "--format", "json", "src/main.rs"])).unwrap();
        assert_eq!(o, Options { old: "Cargo.toml".into(), new: "src/main.rs".into(), explain: true, json: Some(true) });
        assert_eq!(parse(&args(&["Cargo.toml", "src/main.rs", "--format", "text"])).unwrap().json, Some(false));
        assert_eq!(parse(&args(&["Cargo.toml", "src/main.rs"])).unwrap().json, None);
    }

    #[test]
    fn a_file_names_its_module() {
        assert_eq!(module_name(Path::new("new/prices.ft")), "prices");
        assert_eq!(module_name(Path::new("a/b.c.ft")), "b.c");
    }

    /// X-1292: a module of a package is its path there, on each side; a file in no package takes the other side's
    /// module when that one is a package's, else the new file's name (the paths are the repository's, from the crate).
    #[test]
    fn each_side_is_named_by_its_package() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let at = |p: &str| root.join(p);
        let (moved_old, moved_new) = (at("conformance/diff/renamed-module/old/src/pricing.ft"), at("conformance/diff/renamed-module/new/src/prices.ft"));
        assert_eq!(side_modules(&moved_old, &moved_new), ("pricing".to_string(), "prices".to_string()));
        let (lone_old, lone_new) = (at("conformance/diff/line-price/old/prices.ft"), at("conformance/diff/line-price/new/prices.ft"));
        assert_eq!(side_modules(&lone_old, &lone_new), ("prices".to_string(), "prices".to_string()));
        assert_eq!(side_modules(&lone_old, &moved_new), ("prices".to_string(), "prices".to_string()));
        assert_eq!(side_modules(&moved_old, &lone_new), ("pricing".to_string(), "pricing".to_string()));
        // a test-only module is its package's too, named as the walk names it, so that its file comparison is the
        // package comparison's for it (D-2023)
        let tests = package_module(&at("examples/showcase/v0.9.0-checkout/checkout/tests/orders.ft")).map(|(_, m)| m);
        assert_eq!(tests.as_deref(), Some("tests.orders"));
    }
}
