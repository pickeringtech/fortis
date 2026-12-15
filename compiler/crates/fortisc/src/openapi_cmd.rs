//! `fortisc openapi DIR|FILE.ft [--application NAME] [--out FILE | --check FILE]` (Platform 4.4; X-1409), which
//! `fortis openapi` runs: the OpenAPI 3.1.1 document of the program's `application` head (fortis-openapi).
//!
//! - The program is checked first, as `fortis build` checks it: a program with an error gets its records, exit status
//!   1 and no document. A module file under a package's `src/` is that package (D-327).
//! - It describes the head; a program whose modules declare several names one with `--application`, else the command
//!   lists them and exits 2 (an invalid invocation, Programme 9.2), as it does for one that declares none.
//! - The document goes to standard output, or to FILE with `--out`; with `--check FILE` it writes nothing and exits 0
//!   when FILE holds exactly its bytes, else 1 with a line naming the command that brings FILE up to date.
//! - What the document cannot describe is `E-HTTP-006`, with exit status 1 and no document. Records go to standard
//!   error, so that standard output only ever holds a document.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use fortis_diag::paths::shown;

const USAGE: &str = "usage: fortis openapi DIR|FILE.ft [--application NAME] [--out FILE | --check FILE]";

fn usage(problem: &str) -> ExitCode {
    eprintln!("fortis openapi: {problem}\n{USAGE}");
    ExitCode::from(2)
}

/// The command's options: the program, and each valued option's value.
struct Options {
    program: String,
    application: Option<String>,
    out: Option<String>,
    check: Option<String>,
}

fn options(args: &[String]) -> Result<Options, ExitCode> {
    let mut program = None;
    let (mut application, mut out, mut check) = (None, None, None);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--application" | "--out" | "--check" | "--format" => {
                let Some(v) = args.get(i + 1) else { return Err(usage(&format!("{a} needs a value"))) };
                match a {
                    "--application" => application = Some(v.clone()),
                    "--out" => out = Some(v.clone()),
                    "--check" => check = Some(v.clone()),
                    _ => {}
                }
                i += 2;
                continue;
            }
            _ if a.starts_with("--") => return Err(usage(&format!("unknown option {a}"))),
            _ if program.is_some() => return Err(usage("one program, a package directory or a file, is described at a time")),
            _ => program = Some(a.to_string()),
        }
        i += 1;
    }
    let Some(program) = program else { return Err(usage("a package directory or a file is required")) };
    if out.is_some() && check.is_some() {
        return Err(usage("--out and --check are each other's opposites: give one"));
    }
    Ok(Options { program, application, out, check })
}

/// The modules the document may read: every module of the package set, with its file and text; one file's own.
fn modules(p: &Path, operand: &str) -> (Vec<fortis_openapi::Module>, String, String) {
    if !p.is_dir() {
        let stem = Path::new(operand).file_stem().map_or("main".to_string(), |s| s.to_string_lossy().into_owned());
        // the text as written: its documentation, not the text a head's kit elaborates from it
        let text = std::fs::read_to_string(operand).unwrap_or_default();
        let m = fortis_openapi::Module { ir: "main".into(), shown: stem.clone(), file: operand.to_string(), text };
        return (vec![m], stem, "0.0.0".into());
    }
    let search = fortis_names::project::search_dir(p);
    let Ok(set) = fortis_names::resolve::PackageSet::load(p, &search) else { return (vec![], String::new(), "0.0.0".into()) };
    let mut out = Vec::new();
    for (_, pkg) in &set.packages {
        for m in pkg.modules.values() {
            let text = std::fs::read_to_string(&m.file).unwrap_or_default();
            // a module is named in the typed IR by its package's name and its path in the package
            let ir = format!("{}.{}", pkg.name, m.path);
            out.push(fortis_openapi::Module { ir: ir.clone(), shown: ir, file: fortis_names::resolve::rel(&m.file), text });
        }
    }
    let root = set.packages.iter().find(|(k, _)| *k == set.root_key).or_else(|| set.packages.first()).map(|(_, pkg)| pkg);
    let name = root.map_or(String::new(), |r| r.name.clone());
    let version = root.map(|r| r.version.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| "0.0.0".into());
    (out, name, version)
}

pub fn main(args: &[String], as_json: bool) -> ExitCode {
    let o = match options(args) {
        Ok(o) => o,
        Err(code) => return code,
    };
    let path = Path::new(&o.program);
    if let Some(record) = crate::path_refusal(path).or_else(|| crate::source_refusal(path)) {
        crate::emit_records_to(&[record], as_json, true);
        return ExitCode::FAILURE;
    }
    // the operand named once, as every command names it (D-2030, X-1275)
    let named = crate::normal_operands(&["openapi".to_string(), o.program.clone()], &[]);
    let operand = named.get(1).cloned().unwrap_or_else(|| o.program.clone());
    if std::fs::metadata(&operand).is_err() {
        eprintln!("fortis openapi: {operand}: no such file or directory");
        return ExitCode::from(2);
    }
    // 1. the check, as `fortis build` makes it
    let unit = crate::run_unit(&operand);
    let p = unit.root.as_path();
    let checked = || if p.is_dir() { fortis_types::check::check_package_dir(p, &fortis_names::project::search_dir(&p)) } else { crate::check_file(&operand) };
    let mut recs = if crate::lint_policy_applies(p, &fortis_types::api::run_options()) { crate::with_module_import_lints(checked, || crate::program_files(p)) } else { checked() };
    crate::with_di_records(&mut recs, p);
    if !recs.iter().any(|r| r.severity == "error") {
        recs.extend(crate::plan_records(p));
    }
    crate::emit_records_to(&recs, as_json, true);
    if recs.iter().any(|r| r.severity == "error") {
        return ExitCode::FAILURE;
    }
    // 2. the typed IR, linked with the library, whose data kit declares the errors behind its failure codes
    let root = fortis_names::library::repo_root();
    let (lib, core) = fortis_mir::cache::library(&root);
    let src = if p.is_dir() { String::new() } else { crate::read_module(p) };
    let build_at = if p.is_dir() { shown(&p) } else { operand.clone() };
    let prog = match crate::build_target(&build_at, &src, &lib) {
        Ok(prog) => fortis_mir::link(prog, &core),
        Err((recs, errs)) => {
            crate::emit_records_to(&recs, as_json, true);
            for e in errs {
                eprintln!("{operand}:{}: not built: {}", e.line, e.message);
            }
            return ExitCode::FAILURE;
        }
    };
    // 3. the head
    let apps: Vec<&fortis_mir::model::HttpApp> = prog.applications().collect();
    let names = || apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let app = match (&o.application, apps.len()) {
        (_, 0) => {
            eprintln!("fortis openapi: {operand} declares no application head, so it has no HTTP interface to describe");
            return ExitCode::from(2);
        }
        (Some(name), _) => match apps.iter().find(|a| a.name == *name) {
            Some(a) => *a,
            None => {
                eprintln!("fortis openapi: {operand} declares no application {name}; its heads are {}", names());
                return ExitCode::from(2);
            }
        },
        (None, 1) => apps[0],
        (None, _) => {
            eprintln!("fortis openapi: {operand} declares several application heads ({}): name one with --application NAME", names());
            return ExitCode::from(2);
        }
    };
    // 4. the document
    let (modules, package, version) = modules(p, &operand);
    let input = fortis_openapi::Input { program: &prog, app, package, version, modules };
    let text = match fortis_openapi::document(&input) {
        Ok(text) => text,
        Err(refused) => {
            crate::emit_records_to(&refused, as_json, true);
            return ExitCode::FAILURE;
        }
    };
    if let Some(check) = &o.check {
        if std::fs::read(check).is_ok_and(|held| held == text.as_bytes()) {
            return ExitCode::SUCCESS;
        }
        eprintln!("{check} is not the OpenAPI document of {}: run `fortis openapi {} --out {check}`", app.name, o.program);
        return ExitCode::FAILURE;
    }
    if let Some(out) = &o.out {
        if let Err(e) = std::fs::write(out, text.as_bytes()) {
            eprintln!("fortis openapi: cannot write {out}: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    if std::io::stdout().write_all(text.as_bytes()).and_then(|_| std::io::stdout().flush()).is_err() {
        return ExitCode::SUCCESS;
    }
    ExitCode::SUCCESS
}
