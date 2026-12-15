//! `fortisc trace [DIR] [FEATURE...]` (v0.9 R11; X-349; PROG-PRD-45; LR 4.1): feature tracing, with
//! `fortisc view --spec ID [DIR]` and `fortisc view --why FILE:LINE` (fortis-trace).
//!
//! An argument holding a `/` or a `.` is the package directory (a feature's name holds neither); the others name
//! features (X-1209). Exit status (Programme 9.2): 0 when nothing is wrong, warnings included; 1 when a record is an
//! error, the manifest is refused, or a module does not pass the syntax judgement, whose records are then all the
//! command writes, as `fortis check` writes them (X-1297; D-2025); 2 for an invalid invocation (an unknown flag or
//! feature, an item ID no spec holds, a file outside every package).

use std::io::IsTerminal;
use std::process::ExitCode;

use fortis_trace::{render_spec, render_trace, render_why, Traced};

macro_rules! outln {
    ($($a:tt)*) => {{
        use std::io::Write;
        if writeln!(std::io::stdout(), $($a)*).is_err() {
            std::process::exit(0);
        }
    }};
}

fn invalid(what: &str) -> ExitCode {
    eprintln!("{what}");
    ExitCode::from(2)
}

/// Whether an argument names the package directory rather than a feature.
fn is_directory(arg: &str) -> bool {
    arg.contains('/') || arg.contains('.')
}

fn load(dir: &str, json: bool) -> Result<Traced, ExitCode> {
    Traced::load(dir).map_err(|record| {
        outln!("{}", if json { record.to_json_line() } else { crate::coloured(record.render_text(), false) });
        ExitCode::from(1)
    })
}

/// A package whose reading refuses a module (X-1297): the judgement's records, as `check` writes them (JSON lines on a
/// pipe, text on a terminal), and no trace and no view (D-2025); None when every module reads.
fn refused(t: &Traced, json: bool) -> Option<ExitCode> {
    if t.unparsed.is_empty() {
        return None;
    }
    for r in &t.refused {
        outln!("{}", if json { r.to_json_line() } else { crate::coloured(r.render_text(), false) });
    }
    for u in t.unparsed.iter().filter(|u| !t.refused.iter().any(|r| r.file == **u)) {
        eprintln!("{u}: does not pass the syntax check; `fortis check` reports why");
    }
    Some(ExitCode::from(1))
}

/// `fortisc trace ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String]) -> ExitCode {
    let (mut format, mut dir, mut features): (Option<String>, Option<String>, Vec<String>) = (None, None, Vec::new());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--format" => {
                let Some(v) = args.get(i + 1) else { return invalid("fortisc trace: --format needs json or text") };
                format = Some(v.clone());
                i += 1;
            }
            "--json" => format = Some("json".into()),
            _ if a.starts_with('-') => return invalid(&format!("fortisc trace: unknown flag `{a}`; usage: fortisc trace [--format json|text] [DIR] [FEATURE...]")),
            _ if is_directory(a) => {
                if dir.replace(a.to_string()).is_some() {
                    return invalid("fortisc trace: name one package directory");
                }
            }
            _ => {
                if !features.contains(&a.to_string()) {
                    features.push(a.to_string());
                }
            }
        }
        i += 1;
    }
    let json = match format.as_deref() {
        Some("json") => true,
        Some("text") => false,
        Some(other) => return invalid(&format!("fortisc trace: --format {other}: expected json or text")),
        None => !std::io::stdout().is_terminal(),
    };
    let dir = dir.unwrap_or_else(|| ".".into());
    let traced = match load(&dir, json) {
        Ok(t) => t,
        Err(status) => return status,
    };
    if let Some(status) = refused(&traced, json) {
        return status;
    }
    let unknown = traced.unknown(&features);
    if let Some(name) = unknown.first() {
        let known: Vec<&str> = traced.settings.features.iter().map(|f| f.name.as_str()).collect();
        return invalid(&format!("fortisc trace: {} has no feature `{name}` (it has: {}); a package directory is written with a `/`, as `{name}/`", traced.manifest, if known.is_empty() { "none".to_string() } else { known.join(", ") }));
    }
    let (rows, records) = traced.trace(&features);
    if json {
        for r in &rows {
            outln!("{}", r.to_record_line());
        }
        for r in &records {
            outln!("{}", r.to_json_line());
        }
    } else {
        outln!("{}", render_trace(&traced.manifest, &rows, &records));
    }
    if records.iter().any(|r| r.severity == "error") {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `fortisc view --spec ID [DIR]` and `fortisc view --why FILE:LINE`: a spec item with its code and tests, or the
/// declaration at a line with its items and feature; `args` are the view's arguments, the flag among them.
pub fn view(args: &[String]) -> ExitCode {
    let json = args.iter().any(|a| a == "--json");
    let (mut spec, mut why, mut rest): (Option<String>, Option<String>, Vec<String>) = (None, None, Vec::new());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec" | "--why" => {
                let Some(v) = args.get(i + 1) else { return invalid(&format!("fortisc view {}: expected a value", args[i])) };
                let slot = if args[i] == "--spec" { &mut spec } else { &mut why };
                if slot.replace(v.clone()).is_some() {
                    return invalid(&format!("fortisc view {}: given twice", args[i]));
                }
                i += 1;
            }
            "--json" | "--plain" => {}
            a if a.starts_with('-') => return invalid(&format!("fortisc view: `{a}` does not combine with --spec or --why")),
            a => rest.push(a.to_string()),
        }
        i += 1;
    }
    match (spec, why) {
        (Some(id), None) => {
            if rest.len() > 1 {
                return invalid("fortisc view --spec ID [DIR]: name one package directory");
            }
            let dir = rest.pop().unwrap_or_else(|| ".".into());
            let traced = match load(&dir, json) {
                Ok(t) => t,
                Err(status) => return status,
            };
            if let Some(status) = refused(&traced, json) {
                return status;
            }
            let Some(view) = traced.spec_view(&id) else {
                return invalid(&format!("fortisc view --spec: no spec of the package at {dir} has an item {id}"));
            };
            outln!("{}", if json { view.to_record_line() } else { render_spec(&view) });
            ExitCode::SUCCESS
        }
        (None, Some(at)) => {
            if !rest.is_empty() {
                return invalid("fortisc view --why FILE:LINE: the package is the file's own");
            }
            let Some((file, line)) = at.rsplit_once(':').and_then(|(f, l)| Some((f.to_string(), l.parse::<usize>().ok().filter(|n| *n > 0)?))) else {
                return invalid(&format!("fortisc view --why: `{at}` is not FILE:LINE"));
            };
            let Some(dir) = package_of(&file) else {
                return invalid(&format!("fortisc view --why: {file} is in no package (no project.yaml above it)"));
            };
            let traced = match load(&dir, json) {
                Ok(t) => t,
                Err(status) => return status,
            };
            let file = fortis_trace::normal(&fortis_diag::paths::shown(&file));
            if !traced.has_module_file(&file) {
                return invalid(&format!("fortisc view --why: {file} is not a module of the package at {dir}"));
            }
            if let Some(status) = refused(&traced, json) {
                return status;
            }
            let Some(view) = traced.why(&file, line) else {
                eprintln!("{file}:{line}: no declaration");
                return ExitCode::from(1);
            };
            outln!("{}", if json { view.to_record_line() } else { render_why(&view) });
            ExitCode::SUCCESS
        }
        _ => invalid("fortisc view: give one of --spec ID or --why FILE:LINE"),
    }
}

/// The nearest directory at or above a file's own that holds `project.yaml`, written as the file's path writes it.
fn package_of(file: &str) -> Option<String> {
    let mut dir = std::path::Path::new(file).parent();
    while let Some(d) = dir {
        let shown = if d.as_os_str().is_empty() { ".".to_string() } else { fortis_diag::paths::shown(d) };
        if std::path::Path::new(&shown).join("project.yaml").is_file() {
            return Some(shown);
        }
        dir = d.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_are_written_with_a_slash_or_a_dot() {
        for a in [".", "..", "shop/", "./shop", "a/b", "shop.v2"] {
            assert!(is_directory(a), "{a}");
        }
        for a in ["checkout", "order-history", "returns_2"] {
            assert!(!is_directory(a), "{a}");
        }
    }

    #[test]
    fn invalid_invocations_exit_two() {
        let strings = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(main(&strings(&["--bogus"])), ExitCode::from(2));
        assert_eq!(main(&strings(&["--format", "yaml"])), ExitCode::from(2));
        assert_eq!(main(&strings(&["a/", "b/"])), ExitCode::from(2));
        assert_eq!(view(&strings(&["--spec"])), ExitCode::from(2));
        assert_eq!(view(&strings(&["--why", "src/main.ft"])), ExitCode::from(2));
        assert_eq!(view(&strings(&["--why", "src/main.ft:0"])), ExitCode::from(2));
        assert_eq!(view(&strings(&["--spec", "A-1", "--why", "x.ft:1"])), ExitCode::from(2));
        assert_eq!(view(&strings(&["--json"])), ExitCode::from(2));
    }

    #[test]
    fn the_package_of_a_file_is_found_above_it() {
        let root = std::env::temp_dir().join(format!("fortisc-trace-package-of-{}", std::process::id()));
        std::fs::create_dir_all(root.join("shop/src/domain")).unwrap();
        std::fs::write(root.join("shop/project.yaml"), "name: shop\nversion: 1.0.0\n").unwrap();
        let file = root.join("shop/src/domain/orders.ft");
        assert_eq!(package_of(&file.display().to_string()), Some(fortis_diag::paths::shown(root.join("shop"))));
        assert_eq!(package_of(&root.join("elsewhere.ft").display().to_string()), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
