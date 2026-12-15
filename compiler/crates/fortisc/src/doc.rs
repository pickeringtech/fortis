//! `fortisc doc --model [DIR|FILE] [--private] [--lint-level baseline|strict]` (P16; X-1411): the documentation model
//! of a package, the JSON lines `fortis doc` renders its pages from, in the shape of reference/schemas/doc.schema.json
//! (fortis_view::model). It writes nothing else.
//!
//! DIR is a package directory (default `.`); FILE a `.ft` file, which documents its package when it is a module of
//! one, and itself as a one-module package otherwise. The package is checked first, as `fortisc check` checks it:
//! when the check has an error, the command prints `check`'s records, as JSON lines, and the status is 1. Otherwise
//! it prints the model, its `E-DOC` warnings last, and the status is 0 whatever they say. An invalid invocation is
//! status 2 (Programme 9.2).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fortis_diag::paths::shown;
use fortis_diag::Record;
use fortis_view::model::{self, Model, Options};

/// What the command was asked.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub path: String,
    pub options: Options,
}

/// The arguments after `doc`, or why they are invalid.
pub fn parse(args: &[String]) -> Result<Request, String> {
    let (mut path, mut model, mut options) = (None, false, Options::default());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--model" => model = true,
            "--private" => options.private = true,
            "--lint-level" => {
                options.strict = match args.get(i + 1).map(String::as_str) {
                    Some("strict") => true,
                    Some("baseline") => false,
                    _ => return Err("--lint-level takes baseline or strict".into()),
                };
                i += 1;
            }
            a if a.starts_with("--") => return Err(format!("unknown option {a}")),
            a if path.is_none() => path = Some(a.to_string()),
            _ => return Err("expected one package directory or file".into()),
        }
        i += 1;
    }
    if !model {
        return Err("`fortisc doc` prints the documentation model: give --model (`fortis doc` writes the pages)".into());
    }
    let path = path.unwrap_or_else(|| ".".into());
    let p = Path::new(&path);
    if !p.exists() {
        return Err(format!("{path}: no such file or directory"));
    }
    if p.is_dir() && !p.join("project.yaml").is_file() {
        return Err(format!("{path} is not a package directory: it has no project.yaml"));
    }
    if p.is_file() && p.extension().is_none_or(|x| x != "ft") {
        return Err(format!("{path} is not a .ft file"));
    }
    Ok(Request { path, options })
}

/// The package a path documents: its directory, or None for a file in no package.
fn package_of(p: &Path) -> Option<PathBuf> {
    if p.is_dir() {
        return Some(p.to_path_buf());
    }
    crate::enclosing_package(p).map(|(dir, _)| dir)
}

/// The model of a path, from one check; Err holds `fortisc check`'s records when the package or file does not check.
pub fn model_of(p: &Path, options: Options) -> Result<Model, Vec<Record>> {
    let refused = |p: &Path| {
        crate::EMITTED_WARNINGS.with(|seen| seen.borrow_mut().clear());
        let mut records = crate::command_records(p, &fortis_types::api::WarningOptions::default());
        crate::with_di_records(&mut records, p);
        records.retain(|r| r.severity == "error");
        records
    };
    match package_of(p) {
        Some(dir) => {
            let shown_dir = shown(&dir);
            let first = refused(&dir);
            if !first.is_empty() {
                return Err(first);
            }
            model::package(&dir, &shown_dir, options).map_err(|_| refused(&dir))
        }
        None => {
            let first = refused(p);
            if !first.is_empty() {
                return Err(first);
            }
            let shown_file = shown(&p);
            let text = crate::read_module(p);
            let directory = crate::package_dir_of(p);
            let unit = directory.as_deref().map_or(fortis_types::check::Unit::Alone(&shown_file), |dir| fortis_types::check::Unit::Package { dir, file: p });
            model::file(p, &shown_file, &text, unit, options).map_err(|_| refused(p))
        }
    }
}

/// The model hover reads (the language server; X-1411): every declaration an entry, with `text` as the source of the
/// module at `path`, and that module's name in the model. None when the package or the file does not check.
pub fn model_with(path: &Path, text: &str) -> Option<(Model, String)> {
    let options = Options { private: true, strict: false };
    match crate::enclosing_package(path) {
        Some((dir, module)) => model::package_with(&dir, &shown(&dir), options, Some((path, text))).ok().map(|m| (m, module)),
        None => {
            let shown_file = shown(&path);
            let module = path.file_stem()?.to_string_lossy().to_string();
            let directory = crate::package_dir_of(path);
            let unit = directory.as_deref().map_or(fortis_types::check::Unit::Alone(&shown_file), |dir| fortis_types::check::Unit::Package { dir, file: path });
            model::file(path, &shown_file, text, unit, options).ok().map(|m| (m, module))
        }
    }
}

/// `fortisc doc ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String]) -> ExitCode {
    let request = match parse(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("fortisc doc: {e}");
            eprintln!("usage: fortisc doc --model [DIR|FILE] [--private] [--lint-level baseline|strict]");
            return ExitCode::from(2);
        }
    };
    match model_of(Path::new(&request.path), request.options) {
        Ok(m) => {
            let mut out = String::new();
            for line in m.lines() {
                out.push_str(&line);
                out.push('\n');
            }
            // a closed pipe ends the command quietly, as `outln!` does
            use std::io::Write;
            let _ = std::io::stdout().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Err(records) => {
            crate::emit_records(&records, true);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn invalid_invocations_are_refused() {
        let root = fortis_names::library::repo_root();
        let drift = root.join("conformance/doc/drift").display().to_string();
        assert!(parse(&args(&[&drift])).is_err(), "--model is required");
        assert!(parse(&args(&["--model", "no/such/dir"])).is_err());
        assert!(parse(&args(&["--model", &drift, &drift])).is_err());
        assert!(parse(&args(&["--model", &drift, "--lint-level", "loud"])).is_err());
        assert!(parse(&args(&["--model", &drift, "--bogus"])).is_err());
        assert!(parse(&args(&["--model", &root.join("compiler").display().to_string()])).is_err(), "not a package");
        assert_eq!(main(&args(&["--bogus"])), ExitCode::from(2));
        let ok = parse(&args(&["--lint-level", "strict", "--model", &drift, "--private"])).unwrap();
        assert_eq!(ok.options, Options { private: true, strict: true });
    }

    /// The drift package's model: its entries, their references and cards, and the records the design names.
    #[test]
    fn the_drift_package_reports_its_stale_comments() {
        let root = fortis_names::library::repo_root();
        let m = model_of(&root.join("conformance/doc/drift"), Options::default()).unwrap_or_else(|e| panic!("{e:?}"));
        let codes: Vec<(&str, usize)> = m.records.iter().map(|r| (r.code.as_str(), r.line)).collect();
        assert_eq!(codes, vec![("E-DOC-001", 1), ("E-DOC-001", 15), ("E-DOC-002", 27), ("E-DOC-001", 35), ("E-DOC-003", 37)]);
        let strict = model_of(&root.join("conformance/doc/drift"), Options { private: false, strict: true }).unwrap();
        let fours: Vec<&str> = strict.records.iter().filter(|r| r.code == "E-DOC-004").map(|r| r.fields["reference"].as_str().unwrap_or("")).collect();
        assert_eq!(fours, vec!["percent", "out"]);
        let checked = model_of(&root.join("conformance/doc/drift-checked"), Options::default()).unwrap();
        assert!(checked.records.is_empty(), "{:?}", checked.records.iter().map(|r| r.to_json_line()).collect::<Vec<_>>());
    }
}
