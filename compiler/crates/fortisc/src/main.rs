//! fortisc: the production frontend's command (DEL-31 onwards).
//!
//!   fortisc check FILE.ft|DIR [--format json|text] [--api-baseline OLD] [--lint-level strict] [--lint no-local-mutation]
//!                                         syntax, names, declarations and the typed walk; records to stdout as JSON
//!                                         lines when stdout is not a terminal, text on one (PROG-DIA-07); `--json`
//!                                         is the conformance harness's form (records grouped under `=== FILE`);
//!                                         a package's modules on up to eight threads, at most FORTIS_JOBS, with the
//!                                         one-thread check's records in its order (fortis_types::check)
//!   fortisc build FILE.ft|DIR [--target TRIPLE] [--out PATH] [--format json|text]
//!                                         check with the target's feature set, then lower and build a native
//!                                         executable offline, with a build manifest (PATH.build.json); PATH
//!                                         defaults to build/bin/NAME in the package's folder, or beside a file
//!                                         in no package (D-2410)
//!   fortisc test FILE.ft|DIR [--test T] [--case C] [--seed S] [--cases N] [--fuzz [--budget N] [--corpus DIR]]
//!                [--replay FILE] [--update-snapshots] [--format json|text]
//!                                         check, then every test, table row and property on the VM; `--fuzz`
//!                                         fuzzes each property (fortis_vm::testing); `--update-snapshots` writes
//!                                         each snapshot assertion's value to its file and passes it (14, X-861:
//!                                         snapshots/STEM.NAME.txt beside a file, tests/snapshots/MODULE.NAME.txt
//!                                         in a package); a FILE.ft that is a module
//!                                         of a package (the nearest project.yaml whose src/ holds it) is checked
//!                                         and built as that package's module, and only its tests run (D-54)
//!   fortisc elaborate FILE... [--plan]    the module as the core reads it: the Dependency injection kit's
//!                                         elaboration (SP-08); `--plan` prints each context's resolved plan
//!   fortisc syntax FILE...                the syntax runner's judgement per file
//!   fortisc parse FILE...                 each module's concrete syntax tree
//!   fortisc vm FILE... [--stdout]         run main on the development VM (DEL-35). Exit is the program's:
//!                                         0 success, 1 a failing main or a refusal, 2 a dynamic check, 3 a defect.
//!                                         --stdout prints console output verbatim, with harness metadata on stderr;
//!                                         --program (`fortis run --vm`) prints only the program's output on stdout
//!                                         and its records on stderr, as `fortis run` does (D-59.3).
//!                                         A file under a package's src/ runs that package's program (D-327).
//!   fortisc mir [--json] FILE...           the typed IR every backend consumes (Programme 5.2)
//!   fortisc ir FILE...                    the function IR (CFG, loans, obligations, effects, observation, cleanup)
//!   fortisc decls FILE...                 the declaration IR of each module
//!   fortisc cfg FILE...                   the control-flow graph of each block-bodied function
mod build;
mod deadline;
mod diff;
mod agents_cmd;
mod doc;
mod lsp;
mod mcp;
mod migrate_cmd;
mod mutants;
mod native_prod;
mod new;
mod openapi_cmd;
mod review;
mod runtime_store;
mod trace;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fortis_diag::paths::{canonical, shown};
use fortis_diag::{Json, Record};

/// A line to standard output; a reader that has gone away (`fortisc view … | head`) ends the run quietly.
macro_rules! outln {
    ($($a:tt)*) => {{
        use std::io::Write;
        if writeln!(std::io::stdout(), $($a)*).is_err() {
            std::process::exit(0);
        }
    }};
}

/// A module as the core reads it: elaborated when it uses the Dependency injection kit's heads (fortis-di).
fn read_module(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    // Package callers load their module set separately; there is no standalone source text.
    if path.is_dir() {
        return String::new();
    }
    fortis_di::source_text(path, read_source_or_exit(path))
}

/// One immutable source input snapshot per command (D-714, D-1545).
/// Diagnostic recovery, plan checking and execution must all see the same bytes.
fn source_inputs() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, String>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SOURCES: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    SOURCES.get_or_init(|| Mutex::new(HashMap::new()))
}

const MAX_STREAM_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

fn source_kind_allowed(kind: std::fs::FileType) -> bool {
    #[cfg(unix)]
    { use std::os::unix::fs::FileTypeExt; kind.is_file() || kind.is_fifo() }
    #[cfg(not(unix))]
    { kind.is_file() }
}

/// This process's own standard input, for the path that names it on macOS, whose `/dev/fd` answers a look-up or an open with no
/// file, or one of another kind, while other processes ask too (D-2357): the open descriptor is what the path means.
#[cfg(target_os = "macos")]
fn standard_input(path: &Path) -> Option<std::io::Result<std::fs::File>> {
    use std::os::fd::AsFd;
    ["/dev/stdin", "/dev/fd/0"].iter().any(|p| path == Path::new(p)).then(|| std::io::stdin().as_fd().try_clone_to_owned().map(std::fs::File::from))
}
#[cfg(not(target_os = "macos"))]
fn standard_input(_: &Path) -> Option<std::io::Result<std::fs::File>> {
    None
}

fn source_metadata(path: &Path) -> std::io::Result<std::fs::Metadata> {
    standard_input(path).map_or_else(|| std::fs::metadata(path), |input| input?.metadata())
}

fn read_source_stream(reader: impl std::io::Read) -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader.take(MAX_STREAM_SOURCE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_STREAM_SOURCE_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput,
            format!("source is too large (limit {MAX_STREAM_SOURCE_BYTES} bytes)")));
    }
    fortis_syntax::characters::decode(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))
}

fn read_source(path: &Path) -> std::io::Result<String> {
    let mut sources = source_inputs().lock().unwrap();
    let key = fortis_names::project::absolute_path(path);
    if let Some(source) = sources.get(&key) { return Ok(source.clone()); }
    let metadata = source_metadata(path)?;
    if !source_kind_allowed(metadata.file_type()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    // the bytes as text, by the one wording of where they are not UTF-8 (fortis_syntax::characters; X-1298)
    let mut file = standard_input(path).unwrap_or_else(|| std::fs::File::open(path))?;
    let source = if metadata.is_file() {
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        fortis_syntax::characters::decode(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))?
    } else { read_source_stream(file)? };
    sources.insert(key, source.clone());
    Ok(source)
}

/// Why a source cannot be read, worded as bin/fortis's `read_error_text` words it, never in the host's own text (X-1298):
/// the place that is not UTF-8, a limit or kind this command names, no such file, permission denied, or that it cannot
/// be read.
fn read_error_text(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput => error.to_string(),
        std::io::ErrorKind::NotFound => "no such file".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => "the file cannot be read".into(),
    }
}

fn source_read_record(path: &Path, error: &std::io::Error) -> Record {
    Record::new("E-NAM-001", &format!("cannot read source: {}", read_error_text(error)), "LANG-04-01",
        &fortis_names::resolve::rel(path), 1, 1,
        Json::obj([("name", Json::str("")), ("candidates", Json::strs(Vec::<String>::new()))]))
}

/// A source operand may be a package directory, but a `.ft` directory is not source.
fn source_refusal(path: &Path) -> Option<Record> {
    let metadata = source_metadata(path).ok()?;
    if source_kind_allowed(metadata.file_type()) || (metadata.is_dir() && path.extension().is_none_or(|ext| ext != "ft")) {
        return None;
    }
    Some(source_read_record(path, &std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file")))
}

/// The source guard for paths the user wrote: development-session script paths here, command operands before the
/// command runs. A `..` after a symbolic link that selects another file than its lexical spelling is refused (D-1484).
fn guarded_source(path: &Path) -> Result<String, Record> {
    if let Some(record) = path_refusal(path) {
        return Err(record);
    }
    module_source(path)
}

/// Every source read. It judges no path by its spelling: the operands were judged before the command ran, and a module
/// the command derived from them (a dependency the manifest names, a file of a package walk) is read where the
/// operating system resolves it, as `fortis` reads it (D-1606).
fn module_source(path: &Path) -> Result<String, Record> {
    if let Some(record) = source_refusal(path) {
        return Err(record);
    }
    read_source(path).map_err(|error| source_read_record(path, &error))
}

fn read_source_or_exit(path: &Path) -> String {
    module_source(path).unwrap_or_else(|record| {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        emit_records_to(&[record], json_output(&args), analysis_command(&args));
        std::process::exit(1);
    })
}

/// The OS threads this process has, for `fortisc vm --probe`'s sample: Linux lists them in /proc/self/task. Other
/// hosts (Windows and macOS among them) have no such list, so they have no sample, and the probe says so rather than
/// count none (D-1771's search, X-1230).
fn os_threads() -> Option<usize> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        std::fs::read_dir("/proc/self/task").ok().map(|d| d.count())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

/// `--probe`'s line: the sample (its baseline and peak) where the host has one, then the counts the VM keeps itself
/// on every host, which decide (conformance/tools/vm_probe.py).
fn probe_line(sample: Option<(usize, usize)>, launches: usize, threads: usize) -> String {
    let sample = sample.map_or("baseline unavailable peak unavailable".to_string(), |(baseline, peak)| format!("baseline {baseline} peak {}", peak.max(baseline)));
    format!("probe: {sample} launches {launches} threads {threads}")
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn the_probe_line_states_a_missing_sample() {
        assert_eq!(probe_line(Some((2, 1)), 0, 0), "probe: baseline 2 peak 2 launches 0 threads 0");
        assert_eq!(probe_line(Some((2, 3)), 1, 1), "probe: baseline 2 peak 3 launches 1 threads 1");
        assert_eq!(probe_line(None, 1, 1), "probe: baseline unavailable peak unavailable launches 1 threads 1");
    }

    #[test]
    fn only_linux_lists_the_threads() {
        let threads = os_threads();
        if cfg!(any(target_os = "linux", target_os = "android")) {
            assert!(threads.is_some_and(|n| n >= 1), "{threads:?}");
        } else {
            assert_eq!(threads, None);
        }
    }
}

/// Whether the command reports the checker's facts about its input (`summaries`, `ir`, `decls`, `cfg`, `elaborate`):
/// its standard output is those facts, so every record that refuses its input, a read failure's included, goes to
/// standard error (X-1297; D-2040).
fn analysis_command(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("summaries" | "ir" | "decls" | "cfg" | "elaborate"))
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn source_operands_refuse_devices_before_reading() {
        let base = std::env::temp_dir().join(format!("fortis-k-sources-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        for kind in ["null", "zero", "tty", "socket", "directory"] {
            let path = base.join(format!("{kind}.ft"));
            match kind {
                "directory" => std::fs::create_dir(&path).unwrap(),
                "socket" => {
                    // The gate's private temporary directory may exceed AF_UNIX's path limit.
                    assert!(std::process::Command::new(fortis_testkit::process::python()).args(["-c",
                        "import socket; socket.socket(socket.AF_UNIX).bind('socket.ft')"])
                        .current_dir(&base).status().unwrap().success());
                },
                _ => std::os::unix::fs::symlink(format!("/dev/{kind}"), &path).unwrap(),
            }
            let record = source_refusal(&path).unwrap();
            assert_eq!(record.code, "E-NAM-001");
            assert_eq!(record.message, "cannot read source: not a regular file");
            assert_eq!(read_source(&path).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(guarded_source(&path).unwrap_err().to_json(), record.to_json());
            assert!(di_files(&path).is_empty());
        }
        let regular = base.join("main.ft");
        std::fs::write(&regular, "func main() {}\n").unwrap();
        assert!(source_refusal(&regular).is_none());
        assert!(source_refusal(&base).is_none());
        assert!(source_refusal(&base.join("missing.ft")).is_none());
        assert_eq!(di_files(&regular), vec![regular.clone()]);
        assert_eq!(read_source(&regular).unwrap(), "func main() {}\n");
        assert_eq!(guarded_source(&regular).unwrap(), "func main() {}\n");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn source_stream_limit_is_in_bytes_and_inclusive() {
        let bytes = vec![b' '; MAX_STREAM_SOURCE_BYTES as usize];
        assert_eq!(read_source_stream(bytes.as_slice()).unwrap().len(), bytes.len());
        assert_eq!(read_source_stream(std::io::repeat(b' ')).unwrap_err().to_string(),
            "source is too large (limit 16777216 bytes)");
        assert_eq!(read_source_stream(&[0xff][..]).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_source_uses_one_snapshot() {
        for linked in [false, true] {
            let pipe = std::env::temp_dir().join(format!("fortis-k-fifo-{}-{linked}.ft", std::process::id()));
            let path = if linked { pipe.with_extension("link.ft") } else { pipe.clone() };
            assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
            if linked { std::os::unix::fs::symlink(&pipe, &path).unwrap(); }
            assert!(source_refusal(&path).is_none());
            // One write, with the pipe removed before EOF: a second read cannot silently supply a new snapshot.
            let mut writer = fortis_testkit::process::bounded(std::process::Command::new(fortis_testkit::process::python()).args(["-c",
                "import os,sys; f=open(sys.argv[1], 'w'); f.write('func main() {}\\n'); f.flush(); os.unlink(sys.argv[1]); f.close()"])
                .arg(&pipe)).spawn().unwrap();
            let first = guarded_source(&path);
            let status = fortis_testkit::process::wait_within(&mut writer, std::time::Duration::from_secs(10));
            assert!(status.is_some_and(|s| s.success()), "{status:?}");
            assert_eq!(first.unwrap(), "func main() {}\n");
            assert!(!pipe.exists());
            assert_eq!(guarded_source(&path).unwrap(), "func main() {}\n");
            if linked { std::fs::remove_file(path).unwrap(); }
        }
    }

    #[cfg(unix)]
    #[test]
    fn round_three_path_identity_guard_reads_neither_file() {
        let base = std::env::temp_dir().join(format!("fortis-h-identity-{}", std::process::id()));
        std::fs::create_dir_all(base.join("real/sub")).unwrap();
        std::fs::create_dir_all(base.join("alias")).unwrap();
        std::os::unix::fs::symlink(base.join("real/sub"), base.join("alias/link")).unwrap();
        for folder in ["real", "alias"] { std::fs::write(base.join(folder).join("main.ft"), "func main() {}\n").unwrap(); }
        let path = base.join("alias/link/../main.ft");
        let record = path_refusal(&path).unwrap();
        assert_eq!(record.code, "E-NAM-001");
        assert!(record.message.contains(&path.display().to_string()));
        assert_eq!(guarded_source(&path).unwrap_err().to_json(), record.to_json());
        std::fs::remove_file(base.join("alias/main.ft")).unwrap();
        std::os::unix::fs::symlink(base.join("real/main.ft"), base.join("alias/main.ft")).unwrap();
        assert!(path_refusal(&path).is_none());
        std::fs::remove_dir_all(base).unwrap();
    }

    /// D-1606: the user wrote `alias/link/../app`, which names `real/app` both ways. Its dependency is found beside
    /// it, in the search directory `real/` (`search_dir` resolves a `..` after a link as the operating system does,
    /// D-2119), so at `real/dep`; `alias/link/../dep` reaches that file too, and its lexical spelling `alias/dep` is
    /// another package. The checker reads `real/dep`, as `fortis` and the backends do, and refuses nothing, since the
    /// user never wrote the dependency's path.
    #[cfg(unix)]
    #[test]
    fn dependency_found_after_a_link_is_read_where_the_os_resolves_it() {
        let base = std::env::temp_dir().join(format!("fortis-d1606-{}", std::process::id()));
        let (real, alias) = (base.join("real"), base.join("alias"));
        for (folder, value) in [(&real, 1), (&alias, 2)] {
            std::fs::create_dir_all(folder.join("dep/src/build")).unwrap();
            std::fs::write(folder.join("dep/project.yaml"), "name: dep\nversion: 1.0.0\nexports: [build.value]\n").unwrap();
            std::fs::write(folder.join("dep/src/build/value.ft"), format!("export pure func value() Int => {value}\n")).unwrap();
        }
        std::fs::create_dir_all(real.join("app/src")).unwrap();
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::fs::write(real.join("app/project.yaml"), "name: app\nversion: 1.0.0\nentry: main\ndependencies:\n  dep: \"1.0.0\"\n").unwrap();
        std::fs::write(real.join("app/src/main.ft"), "import dep.build.value { value }\n\nfunc main() {\n  let v = value()\n}\n").unwrap();
        std::os::unix::fs::symlink(real.join("app"), alias.join("app")).unwrap();
        std::os::unix::fs::symlink(real.join("sub"), alias.join("link")).unwrap();
        let app = base.join("alias/link/../app");
        let dep = base.join("alias/link/../dep/src/build/value.ft");
        assert!(path_refusal(&app).is_none());
        assert_eq!(path_refusal(&dep).map(|r| r.code), Some("E-NAM-001".to_string()));
        let found = real.canonicalize().unwrap().join("dep/src/build/value.ft");
        assert!(di_files(&app).contains(&found), "{:?}", di_files(&app));
        assert_eq!(module_source(&dep).unwrap(), "export pure func value() Int => 1\n");
        assert_eq!(read_module(&dep), "export pure func value() Int => 1\n");
        assert!(di_records(&app).is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_three_migration_checks_both_package_roles() {
        let base = std::env::temp_dir().join(format!("fortis-h-migrate-{}", std::process::id()));
        let app = base.join("app");
        let trap = base.join("trap");
        for (p, name, entry, exports) in [(&app, "app", "lib", "lib"), (&trap, "trap", "link", "")] {
            std::fs::create_dir_all(p.join("src")).unwrap();
            std::fs::write(p.join("project.yaml"), format!("name: {name}\nversion: 1\nentry: {entry}\nexports: [{exports}]\n")).unwrap();
        }
        std::fs::write(app.join("src/lib.ft"), "export func main(args: List[String]) {}\n").unwrap();
        std::os::unix::fs::symlink("src", app.join("mirror")).unwrap();
        std::os::unix::fs::symlink("src/lib.ft", app.join("tool.ft")).unwrap();
        std::os::unix::fs::symlink(app.join("src/lib.ft"), trap.join("src/link.ft")).unwrap();
        for p in [app.join("src/lib.ft"), app.join("mirror/lib.ft"), app.join("tool.ft"), trap.join("src/link.ft")] {
            assert!(!migratable_path(&p), "{}", p.display());
        }
        std::fs::write(app.join("project.yaml"), "name: app\nversion: 1\nentry: lib\n").unwrap();
        assert!(migratable_path(&app.join("src/lib.ft")));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_three_enclosing_module_collapses_parent_components() {
        let base = std::env::temp_dir().join(format!("fortis-h-parent-{}", std::process::id()));
        std::fs::create_dir_all(base.join("src/sub")).unwrap();
        std::fs::write(base.join("project.yaml"), "name: app\nversion: 1\nentry: main\n").unwrap();
        std::fs::write(base.join("src/main.ft"), "func main() {}\n").unwrap();
        assert_eq!(enclosing_package(&base.join("src/sub/../main.ft")), Some((base.clone(), "main".into())));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_three_directory_files_ignore_mirrors_and_duplicates() {
        let base = std::env::temp_dir().join(format!("fortis-h-walk-{}", std::process::id()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
        std::fs::write(base.join("src/lib.ft"), "func main() {}\n").unwrap();
        std::os::unix::fs::symlink("src", base.join("mirror")).unwrap();
        std::os::unix::fs::symlink("src/lib.ft", base.join("tool.ft")).unwrap();
        let mut files = Vec::new();
        ft_files(&base, &mut files);
        assert_eq!(files, vec![base.join("src/lib.ft")]);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_two_enclosing_package_keeps_linked_source_and_file() {
        let base = std::env::temp_dir().join(format!("fortis-enclosing-links-{}", std::process::id()));
        let p = base.join("app");
        let source = base.join("source");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\nentry: lib\nexports: [lib]\n").unwrap();
        std::fs::write(source.join("lib.ft"), "export func main(args: List[String]) {}\n").unwrap();
        std::os::unix::fs::symlink(&source, p.join("src")).unwrap();
        assert_eq!(enclosing_package(&p.join("src/lib.ft")), Some((p.clone(), "lib".into())));
        std::fs::remove_file(p.join("src")).unwrap();
        std::fs::create_dir(p.join("src")).unwrap();
        std::os::unix::fs::symlink(source.join("lib.ft"), p.join("src/lib.ft")).unwrap();
        assert_eq!(enclosing_package(&p.join("src/lib.ft")), Some((p.clone(), "lib".into())));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// D-2022: a file below a directory link under `src/` is no module of the package, as the walk reads it: the
    /// file is judged alone.
    #[cfg(unix)]
    #[test]
    fn a_file_below_a_directory_link_has_no_enclosing_package() {
        let base = std::env::temp_dir().join(format!("fortis-enclosing-dir-link-{}", std::process::id()));
        let p = base.join("app");
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(base.join("extra")).unwrap();
        std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
        std::fs::write(base.join("extra/z.ft"), "export func z() Int => 1\n").unwrap();
        std::os::unix::fs::symlink("../../extra", p.join("src/link")).unwrap();
        assert_eq!(enclosing_package(&p.join("src/link/z.ft")), None);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_two_enclosing_package_uses_target_only_without_manifest() {
        let base = std::env::temp_dir().join(format!("fortis-enclosing-target-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        // the package a link leads to is named by its real path, and macOS's temporary directory is behind a link
        // (/var is /private/var), so the expectation is spelt from the real path too (D-2227)
        let base = base.canonicalize().unwrap();
        let p = base.join("app");
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
        std::fs::write(p.join("src/lib.ft"), "export func value() Int => 1\n").unwrap();
        std::os::unix::fs::symlink(p.join("src/lib.ft"), base.join("link.ft")).unwrap();
        assert_eq!(enclosing_package(&base.join("link.ft")), Some((p.clone(), "lib".into())));
        std::os::unix::fs::symlink(p.join("src/lib.ft"), p.join("tool.ft")).unwrap();
        assert_eq!(enclosing_package(&p.join("tool.ft")), None);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_two_file_check_keeps_records_after_link_then_parent() {
        let base = std::env::temp_dir().join(format!("fortis-file-parent-{}", std::process::id()));
        std::fs::create_dir_all(base.join("real/sub")).unwrap();
        std::fs::create_dir_all(base.join("alias")).unwrap();
        std::os::unix::fs::symlink(base.join("real/sub"), base.join("alias/link")).unwrap();
        let p = base.join("real/app");
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
        std::fs::write(p.join("src/value.ft"), "export func value() Int => false\n").unwrap();
        let arg = base.join("alias/link/../app/src/value.ft");
        assert_eq!(package_dir_of(&arg), Some(base.join("alias/link/../app")));
        let records = check_file_in_context(arg.to_str().unwrap());
        assert_eq!(records.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), ["E-TYP-040"]);
        assert_eq!(records[0].file, fortis_names::resolve::rel(&arg));
        assert_eq!(records_for_file(&records, &Some(arg.clone()), &fortis_names::library::repo_root()).len(), 1);
        let warning = Record::new("E-NAM-007", "unused", "LANG-04-03", &fortis_names::resolve::rel(&arg), 1, 1,
            Json::obj([("name", Json::str("Console")), ("candidates", Json::strs(Vec::<String>::new()))]));
        fortis_names::project::with_test_modules(false, || {
            assert_eq!(with_module_import_lints(|| vec![warning.clone()], || vec![arg]).len(), 1);
        });
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn round_two_source_snapshots_keep_parent_components() {
        let base = std::env::temp_dir().join(format!("fortis-snapshot-parent-{}", std::process::id()));
        std::fs::create_dir_all(base.join("real/sub")).unwrap();
        std::fs::create_dir_all(base.join("alias")).unwrap();
        std::os::unix::fs::symlink(base.join("real/sub"), base.join("alias/link")).unwrap();
        std::fs::write(base.join("real/file.ft"), "// physical\n").unwrap();
        std::fs::write(base.join("alias/file.ft"), "// lexical\n").unwrap();
        assert_eq!(read_source(&base.join("alias/link/../file.ft")).unwrap(), "// physical\n");
        assert_eq!(read_source(&base.join("alias/file.ft")).unwrap(), "// lexical\n");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn module_checks_keep_lockfile_refusals() {
        let root = fortis_names::library::repo_root();
        let lock = Record::new("E-NAM-020", "stale", "PROG-ARC-04", "fortis.lock", 1, 1,
            Json::obj([("name", Json::str("fortis.lock")), ("candidates", Json::strs(Vec::<String>::new()))]));
        assert_eq!(records_for_file(&[lock], &Some(root.join("src/main.ft")), &root).len(), 1);
    }

    #[test]
    fn package_command_records_use_repository_paths() {
        let path = fortis_names::library::repo_root().join("conformance/packages/acme.app");
        let records = command_records(&path, &fortis_types::api::WarningOptions::default());
        assert!(!records.is_empty());
        assert!(records.iter().all(|r| !Path::new(&r.file).is_absolute()));
    }


    #[test]
    fn runtime_features_follow_imports_including_dependency_packages() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for (path, expected) in [
            ("conformance/build/plain.ft", vec![]),
            ("conformance/build/http.ft", vec!["http"]),
            ("conformance/build/data.ft", vec!["data"]),
            ("conformance/build/http_data.ft", vec!["http", "data"]),
            ("conformance/build/data.dependency", vec!["data"]),
        ] {
            assert_eq!(runtime_features(&root.join(path)), expected, "{path}");
        }
    }

    #[test]
    fn reveal_files_keep_module_and_class_identity_including_entry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (fallback, pairs) = report_files(root.join("conformance/packages/exec.reveal.locations").to_str().unwrap());
        let files: std::collections::HashMap<_, _> = pairs.into_iter().collect();
        assert_eq!(fallback, "src/app.ft");
        for (key, file) in [
            ("exec.reveal.locations.aaa::function show", "src/aaa.ft"),
            ("exec.reveal.locations.bbb::function show", "src/bbb.ft"),
            ("exec.reveal.locations.app::function show", "src/app.ft"),
            ("exec.reveal.locations.aaa::method Dummy.open", "src/aaa.ft"),
            ("exec.reveal.locations.bbb::method Box.open", "src/bbb.ft"),
            ("exec.reveal.locations.bbb::", "src/bbb.ft"),
        ] {
            assert_eq!(files.get(key).map(String::as_str), Some(file), "{key}");
        }
    }

    /// X-1298: a source that is not UTF-8, or cannot be read, is worded by its place or its kind, as bin/fortis words
    /// it, never in the host's own text.
    #[cfg(unix)]
    #[test]
    fn a_source_read_failure_is_worded_one_way() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("fortisc-a3-read-{}.ft", std::process::id()));
        std::fs::write(&path, b"func main() {\n  let a = 1\xff\n}\n").unwrap();
        assert_eq!(check_file(path.to_str().unwrap())[0].message, "cannot read source: not UTF-8 at line 2, column 12");
        source_inputs().lock().unwrap().remove(&python_abspath(&path));
        std::fs::write(&path, "func main() {}\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_err() {
            assert_eq!(check_file(path.to_str().unwrap())[0].message, "cannot read source: permission denied");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_error_text(&std::io::Error::from(std::io::ErrorKind::NotFound)), "no such file");
        assert_eq!(read_error_text(&std::io::Error::from(std::io::ErrorKind::Interrupted)), "the file cannot be read");
    }

    /// X-1297: an analysis command reads a file as `check` does, and refuses what it refuses with its records.
    #[test]
    fn analysis_reading_refuses_what_check_refuses() {
        let path = std::env::temp_dir().join(format!("fortisc-a3-reading-{}.ft", std::process::id()));
        for (src, code) in [("noalloc pure func f() Int => 1\n", Some("E-SYN-014")), ("let x = 1\n", Some("E-SYN-000")), ("pure noalloc func f() Int => 1\n", None)] {
            std::fs::write(&path, src).unwrap();
            source_inputs().lock().unwrap().remove(&python_abspath(&path));
            let first = reading(&path).err().map(|r| r[0].code.clone());
            assert_eq!(first.as_deref(), code, "{src}");
            assert_eq!(check_file(path.to_str().unwrap()).first().map(|r| r.code.as_str()), code, "{src}");
            source_inputs().lock().unwrap().remove(&python_abspath(&path));
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn package_directory_has_no_standalone_source() {
        assert_eq!(read_module(std::env::temp_dir()), "");
    }

    #[test]
    fn source_read_failure_is_returned_and_not_cached() {
        let path = std::env::temp_dir().join(format!("fortisc-source-error-{}.ft", std::process::id()));
        assert!(read_source(&path).is_err());
        assert!(!source_inputs().lock().unwrap().contains_key(&fortis_names::project::absolute_path(&path)));
        let records = check_file(path.to_str().unwrap());
        assert_eq!(records.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), ["E-NAM-001"]);
        std::fs::write(&path, "// recovered\n").unwrap();
        assert_eq!(read_source(&path).unwrap(), "// recovered\n");
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn di_does_not_read_modules_after_a_failed_package_walk() {
        let base = std::env::temp_dir().join(format!("fortisc-di-walk-{}", std::process::id()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
        std::os::unix::fs::symlink("loop.ft", base.join("src/loop.ft")).unwrap();
        assert!(di_files(&base).is_empty());
        assert!(di_records(&base).is_empty());
        let mut records = command_records(&base, &fortis_types::api::WarningOptions::default());
        with_di_records(&mut records, &base);
        assert_eq!(records.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(), ["E-NAM-001"]);
        assert_eq!(records[0].file, fortis_names::resolve::rel(&base.join("project.yaml")));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_snapshot_is_retained_until_the_next_compilation() {
        let path = std::env::temp_dir().join(format!("fortisc-input-{}.ft", std::process::id()));
        std::fs::write(&path, "first").unwrap();
        assert_eq!(read_source(&path).unwrap(), "first");
        std::fs::write(&path, "second").unwrap();
        assert_eq!(read_source(&path).unwrap(), "first");
        source_inputs().lock().unwrap().remove(&python_abspath(&path));
        assert_eq!(read_source(&path).unwrap(), "second");
        source_inputs().lock().unwrap().remove(&python_abspath(&path));
        std::fs::remove_file(path).unwrap();
    }

    /// D-2030: a directory operand spelt with `.` or `..` is named once by its normal absolute path, whose parent holds
    /// it, for every command; a plain spelling, a file, a flag and a flag's value are kept as written.
    #[test]
    fn a_dotted_directory_operand_is_named_by_its_normal_path() {
        let here = std::env::current_dir().unwrap();
        let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let valued = ["--search", "--format"];
        let named = normal_operands(&s(&["check", ".", "--format", "json"]), &valued);
        assert_eq!(named, s(&["check", &fortis_diag::paths::shown(&here), "--format", "json"]));
        assert_eq!(Path::new(&named[1]).parent(), here.parent());
        let up = format!("../{}", here.file_name().unwrap().to_string_lossy());
        assert_eq!(normal_operands(&s(&["vm", &up]), &valued), s(&["vm", &fortis_diag::paths::shown(&here)]));
        assert_eq!(normal_operands(&s(&["check", "src", "--search", ".."]), &valued), s(&["check", "src", "--search", ".."]));
        assert_eq!(normal_operands(&s(&["check", "./Cargo.toml"]), &valued), s(&["check", "./Cargo.toml"]));
        assert_eq!(normal_operands(&s(&["mcp", ".."]), &valued)[1], fortis_diag::paths::shown(here.parent().unwrap()));
    }

    /// D-2228: a link above a dotted operand (macOS's `/tmp` is `/private/tmp`, its temporary directory is below
    /// `/var`, which is `/private/var`) leaves it named by its normal path, as `fortis` names it: the lexical and the
    /// resolved spelling name one package directory and one search directory. A `..` after a link below it names
    /// other directories, and the operand is kept as written (D-2119), even where the lexical package is a link to the
    /// resolved one.
    #[cfg(unix)] // links made with std::os::unix::fs::symlink; Windows resolves a `..` in the path's text (D-2119)
    #[test]
    fn a_link_above_a_dotted_operand_leaves_it_named_by_its_normal_path() {
        let base = std::env::temp_dir().join(format!("fortis-d2228-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let (real, above) = (base.join("real"), base.join("above"));
        std::fs::create_dir_all(real.join("repro/app/src")).unwrap();
        std::fs::create_dir_all(real.join("repro/sub")).unwrap();
        std::os::unix::fs::symlink(&real, &above).unwrap();
        let s = |v: &[&Path]| v.iter().map(|a| a.display().to_string()).collect::<Vec<_>>();
        let dotted = above.join("repro/app/src/..");
        let named = normal_operands(&s(&[Path::new("check"), &dotted]), &[]);
        assert_eq!(named, s(&[Path::new("check"), &above.join("repro/app")]));
        // `alias/link/../app` with alias/link a link to real/repro/sub: real/repro/app; alias/app, a link to it, is
        // in another search directory
        let alias = base.join("alias");
        std::fs::create_dir_all(&alias).unwrap();
        std::os::unix::fs::symlink(real.join("repro/sub"), alias.join("link")).unwrap();
        let after = alias.join("link/../app");
        assert_eq!(normal_operands(&s(&[Path::new("check"), &after]), &[]), s(&[Path::new("check"), &after]));
        std::os::unix::fs::symlink(real.join("repro/app"), alias.join("app")).unwrap();
        assert_eq!(normal_operands(&s(&[Path::new("check"), &after]), &[]), s(&[Path::new("check"), &after]));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// D-2213: macOS's `/dev/stdin` is a link to `/dev/fd/0`, a name that exists, so following it named a piped
    /// program `0`. A link to a named pipe is the same case on every POSIX host: the source is named by the link.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_stream_that_exists_is_named_by_itself() {
        let base = std::env::temp_dir().join(format!("fortis-d2213-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap(); // macOS's temporary directory is behind a link (/var, /private/var)
        let fifo = base.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(made.success(), "mkfifo: {made:?}");
        std::os::unix::fs::symlink(&fifo, base.join("stdin")).unwrap();
        std::fs::write(base.join("real.ft"), "").unwrap();
        std::os::unix::fs::symlink(base.join("real.ft"), base.join("alias.ft")).unwrap();
        assert_eq!(shown_path(&base.join("stdin"), Some(&base)), "stdin");
        assert_eq!(shown_path(&base.join("alias.ft"), Some(&base)), "real.ft");
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// A package's lockfile warnings, for a command that runs or tests it: the records of its toolchain pins within the
/// lockfile's compatibility set (LR 4.1; X-1326). Every command that reads the lockfile reports them as `fortis run`,
/// `fortis test` and `fortisc test` do: `vm`, `run` and `native` write them on standard error before the program
/// runs (X-1337). An error stops the build, which gives its records itself.
fn lock_warnings(root: &Path) -> Vec<Record> {
    if !root.is_dir() || !root.join("project.yaml").is_file() {
        return Vec::new();
    }
    let search = &fortis_names::project::search_dir(&root);
    fortis_names::lock::load_records(root, search, fortis_names::lock::Pins::InProcess, false).into_iter().filter(|r| r.severity == "warning").collect()
}

/// `fortisc vm --program --held`, a round of `fortis run --vm --watch` (X-1370): the program is checked and built, and
/// says so on its standard input, a socket whose other end the watcher holds. It starts when it reads one byte there,
/// and never once the watcher has gone. The reference toolchain's program waits the same way (conformance/tools/watch.py,
/// `hold`).
#[cfg(unix)]
fn told_to_start() -> bool {
    use std::io::{Read, Write};
    use std::os::fd::AsFd;
    let Ok(line) = std::io::stdin().as_fd().try_clone_to_owned() else { return false };
    let mut line = std::fs::File::from(line);
    line.write_all(b"ready\n").is_ok() && matches!(line.read(&mut [0u8; 1]), Ok(1))
}

/// `--watch` needs Linux or macOS.
#[cfg(not(unix))]
fn told_to_start() -> bool {
    false
}

fn plan_records(path: &Path) -> Vec<Record> {
    if path.is_dir() {
        fortis_types::plans::check_path(path)
    } else {
        fortis_syntax::parse_module(&read_module(path)).map(|parsed| fortis_types::plans::check(&parsed, &shown(&path))).unwrap_or_default()
    }
}

/// The kit's records joined to the core's (fortis_di::report), for a module or every module of a package.
fn with_di_records(recs: &mut Vec<Record>, p: &Path) {
    let files = di_files(p);
    for f in &files {
        let _ = read_module(f);
    }
    // the kit's records name a file as the core's do: a package's modules relative to the repository
    // (fortis_names::resolve::rel), a single module as the command named it (D-139)
    if p.is_dir() {
        fortis_di::report_with(recs, &files, &|f: &Path| fortis_names::resolve::rel(f));
    } else {
        fortis_di::report_with(recs, &files, &|f: &Path| shown(&f));
    }
}

/// The modules whose Dependency injection findings belong to a check or a run of `p`: the module itself, or every
/// module of the package set a package directory loads, its dependencies' too, since they are checked, elaborated,
/// lowered and run with it (D-139).
fn di_files(p: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    if source_refusal(p).is_some() { return files; }
    if p.is_dir() {
        let search = &fortis_names::project::search_dir(&p);
        match fortis_names::resolve::PackageSet::load(p, search) {
            Ok(ps) => {
                for (_, pkg) in ps.packages.iter() {
                    files.extend(pkg.modules.values().map(|m| m.file.clone()));
                }
            }
            Err(_) => (), // The package check owns this refusal; do not read a failed walk again.
        }
    } else if source_metadata(p).is_ok_and(|m| source_kind_allowed(m.file_type())) {
        files.push(p.to_path_buf());
    }
    files
}

/// The Dependency injection kit's findings for a module or for every module of a package set (`di_files`).
fn di_records(p: &Path) -> Vec<Record> {
    let mut out = Vec::new();
    for f in di_files(p) {
        let _ = read_module(&f);
        out.extend(fortis_di::records(&f));
    }
    out
}

/// The check of one file, contained (E-INT, Programme 7.1): a defect inside the checker is an `E-INT-001` record
/// with a minimised reproduction, never a crash of the batch command.
fn check_file(path: &str) -> Vec<Record> {
    let raw = match read_source(Path::new(path)) {
        Ok(raw) => raw,
        Err(error) => return vec![source_read_record(Path::new(path), &error)],
    };
    let src = fortis_di::source_text(Path::new(path), raw);
    match contained(|| check_source(path, &src)) {
        Ok(r) => r,
        Err(message) => vec![internal_fault(path, &src, &message)],
    }
}

/// The package a file is a module of (LR 4.2): the nearest directory above it holding a `project.yaml`, when the
/// file lies under that package's `src/`; else None (a standalone module).
fn package_dir_of(f: &Path) -> Option<PathBuf> {
    enclosing_package(f).map(|(directory, _)| directory)
}

/// The package check's records for one module, plus manifest-level records (`project.yaml`): the workspace's
/// `records_for_file`, which the language server and the MCP subset use too.
fn records_for_file(recs: &[Record], want: &Option<PathBuf>, root: &Path) -> Vec<Record> {
    fortis_query_db::workspace::records_for_file(recs, want.as_deref(), root)
}

/// `fortisc check FILE.ft` where FILE.ft is one module of a package: the package context decides, so the file's
/// findings are the package check's findings for it, plus the manifest-level records, without which the module
/// cannot be judged at all. Checking the file alone would resolve its imports against nothing and accept an
/// import of a member the imported module does not declare (D-51.8); `fortis check` agrees (bin/fortis).
fn check_file_in_context(f: &str) -> Vec<Record> {
    check_file_in_context_options(f, None)
}

/// The package's module check, with its two fallbacks (a sibling that does not parse; a sibling's name error), is
/// the workspace's `module_check`: one per-module path for this command, `fortis lsp` and `fortis mcp` (D-1742).
fn check_file_in_context_options(f: &str, options: Option<&fortis_types::api::WarningOptions>) -> Vec<Record> {
    let p = Path::new(f);
    let Some(dir) = package_dir_of(p) else { return check_file(f) };
    let search = &fortis_names::project::search_dir(&dir);
    fortis_query_db::workspace::module_check(fortis_names::resolve::PackageSet::load(&dir, search), &dir, p, options)
}

thread_local! {
    /// The message of a panic on this thread while `contained` runs here (None outside it).
    static CONTAINED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Run `f`, turning a panic into its message (the default report on standard error is suppressed meanwhile). The
/// panic hook is installed once and keeps each thread's message apart, so that the files `check` judges on several
/// threads at once each keep their own (D-2245); a panic on a thread outside `contained` is reported as before.
fn contained<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let text = info.payload().downcast_ref::<String>().cloned().or_else(|| info.payload().downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "a panic".into());
            let at = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
            let caught = CONTAINED.try_with(|slot| match slot.borrow_mut().as_mut() {
                Some(message) => {
                    *message = format!("{text}{at}");
                    true
                }
                None => false,
            });
            if !caught.unwrap_or(false) {
                previous(info);
            }
        }));
    });
    let outer = CONTAINED.with(|slot| slot.replace(Some(String::new())));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let message = CONTAINED.with(|slot| slot.replace(outer)).unwrap_or_default();
    r.map_err(|_| message)
}

/// `work` for each of `files`, in their order. Distinct module files that are no module of a package (the corpus a
/// batch `check` is given) are judged on up to eight threads at once (D-2245): such a file's records depend only on
/// it and the standard library, and the caller writes them in the files' order once all are known. Anything else (a
/// package, a module of one, a file named twice, a single target) is judged in turn on this thread, as before.
fn per_target<T: Send>(files: &[&String], work: impl Fn(&str) -> T + Sync) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    let apart = files.len() > 1
        && files.iter().all(|f| {
            let p = Path::new(f.as_str());
            source_metadata(p).is_ok_and(|m| m.is_file()) && package_dir_of(p).is_none() && seen.insert(fortis_names::project::absolute_path(p))
        });
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(files.len());
    if !apart || jobs < 2 {
        return files.iter().map(|f| work(f)).collect();
    }
    let tests = fortis_names::project::test_modules_enabled();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<Option<T>>> = std::sync::Mutex::new((0..files.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..jobs {
            std::thread::Builder::new()
                .stack_size(fortis_types::CHECK_STACK)
                .spawn_scoped(s, || {
                    fortis_names::project::with_test_modules(tests, || loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let Some(f) = files.get(i) else { break };
                        let r = work(f);
                        out.lock().unwrap()[i] = Some(r);
                    })
                })
                .expect("start a checking thread");
        }
    });
    out.into_inner().unwrap().into_iter().map(|r| r.expect("every target is judged")).collect()
}

#[cfg(test)]
mod per_target_tests {
    use super::*;

    /// D-2245: threads that contain panics at once each get their own message, and a value passes through.
    #[test]
    fn contained_keeps_each_threads_panic_apart() {
        std::thread::scope(|s| {
            for i in 0..8 {
                s.spawn(move || {
                    for round in 0..50 {
                        let got = contained(|| -> u32 { panic!("thread {i} round {round}") });
                        let message = got.unwrap_err();
                        assert!(message.starts_with(&format!("thread {i} round {round} at ")), "{message}");
                        assert_eq!(contained(|| i * 10 + round), Ok(i * 10 + round));
                    }
                });
            }
        });
        assert_eq!(contained(|| contained(|| -> u8 { panic!("inner") }).unwrap_err().split(" at ").next().map(str::to_string)), Ok(Some("inner".to_string())));
    }

    /// D-2245: the corpus judged on several threads gives each file the records one thread gives, in the files'
    /// order; a package, a module of one and a file named twice are judged in turn.
    #[test]
    fn per_target_judges_as_one_thread_does() {
        let root = fortis_names::library::repo_root();
        let mut corpus: Vec<String> = std::fs::read_dir(root.join("conformance/corpus")).unwrap().flatten().map(|e| e.path().display().to_string()).filter(|p| p.ends_with(".ft")).collect();
        corpus.sort();
        let options = fortis_types::api::WarningOptions::default();
        let judge = |f: &str| {
            let p = Path::new(f);
            let mut recs = command_records(p, &options);
            with_di_records(&mut recs, p);
            recs.iter().map(|r| r.to_json_line()).collect::<Vec<_>>()
        };
        let files: Vec<&String> = corpus.iter().collect();
        let (parallel, sequential) = std::thread::scope(|s| {
            let a = std::thread::Builder::new().stack_size(fortis_types::CHECK_STACK).spawn_scoped(s, || per_target(&files, &judge)).unwrap();
            let b = std::thread::Builder::new().stack_size(fortis_types::CHECK_STACK).spawn_scoped(s, || files.iter().map(|f| judge(f)).collect::<Vec<_>>()).unwrap();
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(sequential.iter().any(|r| !r.is_empty()), "the corpus has records");
        assert_eq!(parallel, sequential);
        let order: Vec<String> = per_target(&files, |f| f.to_string());
        assert_eq!(order, corpus);
        let twice: Vec<&String> = vec![&corpus[0], &corpus[1], &corpus[0]];
        assert_eq!(per_target(&twice, |f| f.to_string()), vec![corpus[0].clone(), corpus[1].clone(), corpus[0].clone()]);
    }
}

/// `E-INT-001` for a checker defect: the input is minimised to the smallest module that still fails the same way
/// (whole declarations, then single lines, removed while the failure persists), saved with the command that
/// reproduces it, and the record points at it.
fn internal_fault(path: &str, src: &str, message: &str) -> Record {
    let failure = message.rsplit_once(" at ").map_or(message, |x| x.0).to_string();
    let fails = |text: &str| -> bool {
        let Ok(parsed) = fortis_syntax::parse_module(text) else { return false };
        matches!(contained(|| fortis_types::check::check_parsed(&parsed, path)), Err(m) if m.rsplit_once(" at ").map_or(m.as_str(), |x| x.0) == failure)
    };
    let mut lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    // declarations first: a declaration's lines run from its first token to the line before the next one's
    if let Ok(parsed) = fortis_syntax::parse_module(src) {
        let root = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
        let starts: Vec<usize> = root.kids().into_iter().filter_map(|c| c.node()).filter_map(|n| n.first_token().map(|t| t.line)).collect();
        let mut spans: Vec<(usize, usize)> = starts.iter().enumerate().map(|(i, s)| (*s, starts.get(i + 1).map_or(lines.len() + 1, |n| *n))).collect();
        spans.reverse();
        for (a, b) in spans {
            let trial: Vec<String> = lines.iter().enumerate().filter(|(i, _)| !(a <= i + 1 && i + 1 < b)).map(|(_, l)| l.clone()).collect();
            if trial.len() < lines.len() && fails(&trial.join("\n")) {
                lines = trial;
            }
        }
    }
    let mut i = lines.len();
    while i > 0 {
        i -= 1;
        let mut trial = lines.clone();
        trial.remove(i);
        if fails(&trial.join("\n")) {
            lines = trial;
        }
    }
    let minimal = format!("{}\n", lines.join("\n"));
    let root = fortis_names::library::repo_root();
    let digest = fortis_names::sha256::sha256(minimal.as_bytes());
    let dir = root.join("build").join("fortis-int").join(&digest[..12]);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("input.ft"), &minimal);
    let fault = std::env::var("FORTIS_FAULT").map(|v| format!("FORTIS_FAULT={v} ")).unwrap_or_default();
    let _ = std::fs::write(
        dir.join("README"),
        format!("{fault}fortisc check input.ft\n\nfailure: {message}\noriginal: {path} ({} lines; minimal: {} lines)\ncompiler: {}\n", src.lines().count(), lines.len(), fortis_names::lock::compiler_digest()),
    );
    internal_defect(path, 1, &format!("the checker failed ({failure}); minimal reproduction: {} lines of {}", lines.len(), src.lines().count()), &shown(&dir))
}

/// A user's file as every command reads it (X-1226, X-1297): its text as the core reads it (`read_module`: a kit's
/// heads elaborated), read as a module and judged by fortis-syntax's `judge_module`, the judgement `check` gives a
/// file (its grammar, the operator families, the modifiers' order and each interpolation hole). `check` reads a file
/// through this, and so does every command that reports the checker's facts about a file or rewrites it (`effects`,
/// `summaries`, `ir`, `decls`, `cfg`, `elaborate`; `fmt` through fortis-fmt's `judged`, the same judgement): what it
/// refuses, each refuses, with `check`'s records. `syntax` and `parse` are the grammar's own tools (the corpus
/// judgement and the concrete tree), and `view` shows a file's text as written.
fn judged(path: &str, src: &str) -> Result<fortis_syntax::Parsed, Vec<Record>> {
    let o = fortis_syntax::check::judge_module(path, src);
    match o.parsed {
        Some(parsed) if o.ok => Ok(parsed),
        _ => Err(o.records),
    }
}

/// A package directory as every command reads it (X-1297): its manifests loaded and each module judged as a lone file
/// is (`PackageSet::opening_records`, the records `check DIR` gives before anything else), or the load's refusal. The
/// lockfile's pins verify the build, not the text, and are `check`'s to judge: a pin a fresh compiler build changes
/// never stops a reading, and a lockfile whose text cannot be read stops every one (`lock::is_pin`; D-2039; fortis-fmt's
/// `read` alike).
fn package_reading(dir: &Path) -> Result<(), Vec<Record>> {
    let search = &fortis_names::project::search_dir(&dir);
    let records = match fortis_names::resolve::PackageSet::load(dir, search) {
        Ok(mut ps) => ps.opening_records(),
        Err(_) => fortis_types::check::check_package_dir(dir, search),
    };
    let errors: Vec<Record> = records.into_iter().filter(|r| r.severity == "error" && !fortis_names::lock::is_pin(r)).map(|mut r| {
        if Path::new(&r.file).is_absolute() { r.file = fortis_names::resolve::rel(Path::new(&r.file)); }
        r
    }).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// A target of an analysis command, read as `check` reads it: a file's judged parse (`judged`), or None for a package
/// directory whose reading holds (`package_reading`); otherwise the records that refuse it. A module of a package is
/// read in its package, as `check FILE` and `effects FILE` read it: a refused manifest or module of the package
/// refuses it too.
fn reading(path: &Path) -> Result<Option<fortis_syntax::Parsed>, Vec<Record>> {
    if path.is_dir() {
        return package_reading(path).map(|()| None);
    }
    if let Some(dir) = package_dir_of(path) {
        package_reading(&dir)?;
    }
    judged(&shown(&path), &read_module(path)).map(Some)
}

fn check_source(path: &str, src: &str) -> Vec<Record> {
    // a file is a module, as `fortis check` reads it: statements alone are E-SYN-000 (D-1731, D-1756)
    let mut parsed = match judged(path, src) {
        Ok(parsed) => parsed,
        Err(records) => return records,
    };
    // a single file under a program command is judged as a package module is, without its test syntax (R13)
    if !fortis_names::project::test_modules_enabled() { fortis_names::project::program_tree(&mut parsed.root); }
    // `--units`: the same result computed unit by unit (the query database's decomposition, DEL-46)
    if std::env::args().take_while(|a| a != "--").any(|a| a == "--units") {
        return fortis_types::incremental::from_scratch(&parsed, path, "main");
    }
    fortis_types::check::check_parsed(&parsed, path)
}

/// A file is one module (`main`); a directory is a package (project.yaml and src/), every module built.
fn build_target(f: &str, src: &str, lib: &fortis_mir::build::LibIndex) -> Result<fortis_mir::model::Program, (Vec<fortis_diag::Record>, Vec<fortis_mir::build::BuildError>)> {
    let p = Path::new(f);
    // a module or package set whose Dependency injection elaboration failed is never lowered: it is refused on the
    // kit's findings, as `check` refuses it (D-139)
    let di = di_records(p);
    if !di.is_empty() {
        return Err((di, vec![]));
    }
    // User expressions need the same bounded build stack as library expressions (D-1336).
    let include_tests = fortis_names::project::test_modules_included();
    let built = std::thread::scope(|scope| {
        std::thread::Builder::new().name("fortis-mir-target".into())
            .stack_size(fortis_mir::LIBRARY_STACK).spawn_scoped(scope, || fortis_names::project::with_test_modules(include_tests, || {
                if p.is_dir() {
                    let search = &fortis_names::project::search_dir(&p);
                    fortis_mir::build_package(p, search, lib)
                } else {
                    fortis_mir::build_source(src, f, lib)
                }
            })).expect("spawn the target build thread").join().expect("the target build thread")
    });
    built.map_err(|(mut records, errors)| {
        // The MIR check sees elaborated lines; refusals must name the same source as `check`.
        with_di_records(&mut records, p);
        (records, errors)
    })
}

/// The package a module file belongs to: the nearest ancestor directory holding a project.yaml, when its src/ holds
/// the file; the package's directory and the module's dotted path. A file the nearest package's src/ does not hold,
/// or holds below a directory link the walk does not follow (`module_of_file`; D-2022), is no module of it and
/// stays standalone.
fn enclosing_package(f: &Path) -> Option<(std::path::PathBuf, String)> {
    // The supplied package role wins; an external alias can still name a package module.
    for abs in std::iter::once(fortis_names::project::absolute_path(f)).chain(canonical(&f).ok()) {
        let mut dir = abs.parent()?;
        loop {
            if dir.join("project.yaml").is_file() {
                let (rel, prefix) = abs.strip_prefix(dir.join("src")).map(|r| (r, "")).or_else(|_| abs.strip_prefix(dir.join("tests")).map(|r| (r, "tests."))).ok()?;
                if rel.extension().map_or(false, |e| e == "ft") {
                    let root = if prefix.is_empty() { "src" } else { "tests" };
                    let written: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
                    if fortis_names::project::below_directory_link(dir, &format!("{root}/{}", written.join("/"))) {
                        return None;
                    }
                    let normal = python_abspath(&dir.join(if prefix.is_empty() { "src" } else { "tests" }).join(rel));
                    let root = python_abspath(&dir.join(if prefix.is_empty() { "src" } else { "tests" }));
                    let rel = normal.strip_prefix(root).ok()?;
                    let module = rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join(".");
                    return Some((dir.to_path_buf(), format!("{prefix}{module}")));
                }
                return None;
            }
            match dir.parent() { Some(parent) => dir = parent, None => break }
        }
    }
    None
}

/// Both the written location and the resolved file must permit entry migration.
fn migratable_path(path: &Path) -> bool {
    let supplied = enclosing_package(path);
    let resolved = canonical(&path).ok().and_then(|p| enclosing_package(&p));
    match (supplied, resolved) {
        (None, None) => true,
        (Some((a, am)), Some((b, bm))) => canonical(&a).ok() == canonical(&b).ok()
            && fortis_names::project::Package::load(&a).is_ok_and(|p| p.migratable_entry(&am))
            && fortis_names::project::Package::load(&b).is_ok_and(|p| p.migratable_entry(&bm)),
        _ => false,
    }
}

/// Comparing metadata never reads either source file or changes the path used for I/O.
fn path_refusal(path: &Path) -> Option<Record> {
    let supplied = fortis_names::project::absolute_path(path);
    let normal = python_abspath(path);
    if supplied == normal { return None; }
    let (a, b) = (std::fs::metadata(&supplied).ok()?, std::fs::metadata(&normal).ok()?);
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    };
    #[cfg(not(unix))]
    let same = { let _ = (a, b); canonical(&supplied).ok()? == canonical(&normal).ok()? };
    if same { return None; }
    Some(Record::new("E-NAM-001", format!("path `{}` and lexical path `{}` name different files", shown(&supplied), shown(&normal)),
        "LANG-04-01", &fortis_names::resolve::rel(path), 1, 1,
        Json::obj([("name", Json::str(shown(&supplied))), ("candidates", Json::strs([shown(&normal)]))])))
}

/// The unit `run`, `vm`, `build` and `native` judge. A file under a package's `src/` is that package (LR 4.2), as
/// `check` and `test` already judge it (D-327). A directory is itself. A file the nearest package's `src/` does not
/// hold stays a standalone module.
struct RunUnit {
    root: PathBuf,
    /// set when the user named a module file of `root`
    module: Option<String>,
}

/// A package's name, as its manifest's `name:` line gives it (empty when it has none).
fn manifest_name(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("project.yaml")).ok().and_then(|text| {
        text.lines().find_map(|l| l.strip_prefix("name:").map(|n| n.trim().trim_matches('"').to_string()))
    }).unwrap_or_default()
}

fn run_unit(f: &str) -> RunUnit {
    let p = Path::new(f);
    if !p.is_dir() {
        if let Some((dir, module)) = enclosing_package(p) {
            return RunUnit { root: dir, module: Some(module) };
        }
    }
    RunUnit { root: p.to_path_buf(), module: None }
}

/// The exit status of several programs: a defect (3) outranks a dynamic check (2), which outranks a failing main
/// or a refusal (1). A program's statuses are its own, the same on every backend (D-59.2).
fn worse_exit(a: i32, b: i32) -> i32 {
    fn rank(c: i32) -> i32 {
        match c {
            fortis_runtime::failure::EXIT_DEFECT => 4,
            2 => 3,
            1 => 2,
            0 => 0,
            c if c > 0 => 1,
            _ => 0,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}

/// The command's arguments with each directory operand named once, as `fortis` names it (4.1): one spelt with a `.`
/// or `..` component (`.`, `..`, `../pkg`) becomes its normal absolute path, as `fortis` and the workspace name it
/// (D-2024, D-2030, X-1275), so its records name its files as `fortis` names them. One whose `..` follows a link is
/// kept as written: its lexical normal path is another directory's spelling, and `search_dir` finds its dependencies
/// beside the package the operating system resolves, as `fortis` does (D-2119). Every other argument, and a
/// directory spelt without either, is kept as written.
fn normal_operands(args: &[String], valued: &[&str]) -> Vec<String> {
    args.iter()
        .enumerate()
        .map(|(i, a)| {
            let operand = i > 0 && !a.starts_with("--") && !valued.contains(&args[i - 1].as_str());
            let p = Path::new(a);
            let dotted = p.components().any(|c| matches!(c, std::path::Component::CurDir | std::path::Component::ParentDir));
            let normal = fortis_query_db::db::normal(p);
            if operand && dotted && p.is_dir() && lexical_is_resolved(p, &normal) { shown(&normal) } else { a.clone() }
        })
        .collect()
}

/// Whether a dotted directory operand's lexical normal path is the one the operating system resolves: the package
/// directory and the directory its dependencies are found in (`search_dir`) are the same either way. `resolve_parents`
/// gives the real path once a link precedes a `..`, and a link above the operand (macOS's `/tmp` and `/var`, which
/// are `/private/tmp` and `/private/var`) makes every `..` follow one, so its spelling differs while both name the
/// same two directories (D-2228); a `..` after a link inside it names others (D-2119).
fn lexical_is_resolved(p: &Path, normal: &Path) -> bool {
    let resolved = fortis_names::project::resolve_parents(p);
    let same = |a: Option<&Path>, b: Option<&Path>| match (a.map(canonical), b.map(canonical)) {
        (Some(Ok(a)), Some(Ok(b))) => a == b,
        _ => false,
    };
    resolved == normal || (same(Some(&resolved), Some(normal)) && same(resolved.parent(), normal.parent()))
}

/// `os.path.abspath`: join with the cwd and collapse `.` and `..`, without resolving symlinks.
fn python_abspath(p: &Path) -> PathBuf {
    let joined = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p) };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() { PathBuf::from(".") } else { out }
}

fn remember_decl(seen: &mut std::collections::HashSet<String>, pairs: &mut Vec<(String, String)>, name: String, file: &str) {
    if name.is_empty() || !seen.insert(name.clone()) {
        return;
    }
    pairs.push((name, file.to_string()));
}

/// How a runtime record names a module's file, on every backend and in a native executable (D-302): a module of a
/// package relative to the package's directory, and a standalone module relative to the current directory when it
/// lies below it (the corpus runs from the repository root), else by its file name. Never absolute, so where a
/// package lies does not reach its executable, two checkouts build the same one, and no user's home path is built
/// into it. The interpreter's `shown_path` (interpreter/records.py) is the same.
fn shown_path(file: &Path, package: Option<&Path>) -> String {
    // A link is followed only to a file or a directory: one that resolves to a stream (macOS's `/dev/stdin` is
    // `/dev/fd/0`, a name that exists) names the source by the path given, `stdin`, as the interpreter's
    // records.real_path does (LR 10.3; D-2134, D-2213).
    let real = |p: &Path| {
        canonical(&p)
            .ok()
            .filter(|_| standard_input(p).is_none())
            .filter(|c| std::fs::metadata(c).is_ok_and(|m| m.is_file() || m.is_dir()))
            .unwrap_or_else(|| python_abspath(p))
    };
    let f = real(file);
    let shown = match package {
        // `os.path.relpath`: a dependency's module lies beside the package, under `..`
        Some(dir) => {
            let d = real(dir);
            let (fc, dc): (Vec<_>, Vec<_>) = (f.components().collect(), d.components().collect());
            let common = fc.iter().zip(&dc).take_while(|(a, b)| a == b).count();
            std::iter::repeat(std::path::Component::ParentDir).take(dc.len() - common).chain(fc[common..].iter().copied()).collect::<PathBuf>()
        }
        None => f.strip_prefix(real(Path::new("."))).map(Path::to_path_buf).unwrap_or_else(|_| f.file_name().map(PathBuf::from).unwrap_or_default()),
    };
    if shown.as_os_str().is_empty() { ".".into() } else { fortis_diag::paths::shown(shown) }
}

/// Source files for records, with module-qualified declaration identities for audit call sites. A module entry
/// also covers its synthetic closures. Legacy short names remain for failure origins (D-302), excluding the entry
/// module as before; reveal never uses them when the qualified module is present (D-1370).
/// The `version:` of the package at `root`, the trace resource's `service.version` (Platform 6.6; X-1412); none for a
/// program that is a single file, or a manifest without one.
fn package_version(root: &std::path::Path) -> Option<String> {
    if !root.is_dir() {
        return None;
    }
    let entries = fortis_names::project::read_manifest(&root.join("project.yaml")).ok()?;
    entries.into_iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("version", fortis_names::project::MValue::Str(v)) if !v.is_empty() => Some(v),
        _ => None,
    })
}

fn report_files(user: &str) -> (String, Vec<(String, String)>) {
    let unit = run_unit(user);
    let root = unit.root.as_path();
    if !root.join("project.yaml").is_file() {
        return (shown_path(Path::new(user), None), vec![]);
    }
    // Keep the path used to load the package, including parent components after links.
    let root_dir = fortis_names::project::absolute_path(root);
    let search = fortis_names::project::search_dir(&root_dir);
    let ps = match fortis_names::resolve::PackageSet::load(&root_dir, &search) {
        Ok(ps) => ps,
        Err(_) => return (shown_path(Path::new(user), Some(&root_dir)), vec![]),
    };
    let entry_module = ps.packages.first().and_then(|(_, p)| p.entry.clone());
    let fallback = entry_module.as_ref().and_then(|m| ps.packages.first().and_then(|(_, p)| p.modules.get(m).map(|module| shown_path(&module.file, Some(&root_dir))))).unwrap_or_else(|| shown_path(Path::new(user), Some(&root_dir)));
    let mut seen = std::collections::HashSet::new();
    let mut pairs = Vec::new();
    for (i, (_, pkg)) in ps.packages.iter().enumerate() {
        let versioned = ps.packages.iter().filter(|(_, p)| p.name == pkg.name).count() > 1;
        for (mpath, module) in &pkg.modules {
            let legacy = !(i == 0 && entry_module.as_deref() == Some(mpath.as_str()));
            let key = format!("{}.{}{}", pkg.name, mpath, if versioned { format!("@{}", pkg.version) } else { String::new() });
            let file = shown_path(&module.file, Some(&root_dir));
            remember_decl(&mut seen, &mut pairs, format!("{key}::"), &file);
            for d in module.decls() {
                if let Some(name) = d.name.clone() {
                    let kind = if d.kind == "func" { "function" } else { d.kind };
                    remember_decl(&mut seen, &mut pairs, format!("{key}::{kind} {name}"), &file);
                    if legacy { remember_decl(&mut seen, &mut pairs, name, &file); }
                }
                if d.kind == "class" || d.kind == "enum" {
                    for member in d.node.kids() {
                        let Some(n) = member.node() else { continue };
                        if n.name() != "classMember" && n.name() != "enumMember" {
                            continue;
                        }
                        let Some(head) = n.find("methodHead") else { continue };
                        let Some(mn) = head.find("memberName") else { continue };
                        let Some(tok) = mn.tokens().into_iter().next() else { continue };
                        if let Some(class) = &d.name {
                            remember_decl(&mut seen, &mut pairs, format!("{key}::method {class}.{}", tok.text), &file);
                        }
                        if legacy { remember_decl(&mut seen, &mut pairs, tok.text.clone(), &file); }
                    }
                }
            }
        }
    }
    (fallback, pairs)
}

/// A module of a package under a test run (D-54): the whole package is built, so the module's imports resolve, and
/// the program holds that module's tests and no other module's.
/// The module names of a package directory as `fortis test` names them: `src/a/b.ft` is `a.b`, `tests/c.ft` is `tests.c`.
fn package_module_names(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, at: &Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else { return };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() { walk(base, &path, prefix, out); }
            else if path.extension().map_or(false, |x| x == "ft") {
                if let Ok(rel) = path.strip_prefix(base) {
                    let m = rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join(".");
                    out.push(format!("{prefix}{m}"));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&dir.join("src"), &dir.join("src"), "", &mut out);
    walk(&dir.join("tests"), &dir.join("tests"), "tests.", &mut out);
    out
}

fn build_package_module_target(dir: &Path, module: &str, lib: &fortis_mir::build::LibIndex) -> Result<fortis_mir::model::Program, (Vec<fortis_diag::Record>, Vec<fortis_mir::build::BuildError>)> {
    let di = di_records(dir);
    if !di.is_empty() {
        return Err((di, vec![]));
    }
    fortis_mir::build_package_module(dir, &fortis_names::project::search_dir(&dir), lib, module)
        .map_err(|(mut records, errors)| {
            with_di_records(&mut records, dir);
            (records, errors)
        })
}

/// The program with the folder its head's `files:` names read into it (Platform 4.2; X-1366): the step `check` does not
/// run, for every command that builds, runs or tests a program. A folder that cannot be served is `E-APP-001` at the
/// entry, and the program is neither built nor started.
fn with_files(mut prog: fortis_mir::model::Program, p: &Path) -> Result<fortis_mir::model::Program, (Vec<Record>, Vec<fortis_mir::build::BuildError>)> {
    // each application's own folder (D-2401)
    for app in prog.applications_mut() {
        let name = app.name.clone();
        let Some(files) = app.files.as_mut() else { continue };
        if files.local.read.is_some() {
            continue;
        }
        match fortis_runtime::files::read(&files.local.base, &files.folder, Default::default()) {
            Ok(read) => {
                let table = read.files.into_iter().map(|f| (f.path, f.digest, f.start, f.length)).collect();
                files.local.read = Some(std::sync::Arc::new(fortis_mir::model::ReadFiles { files: table, content: std::sync::Arc::new(read.content) }));
            }
            Err(fault) => {
                let problem = fortis_di::application::Problem {
                    code: "E-APP-001",
                    message: fault.message(&files.folder),
                    line: files.line as usize,
                    col: files.column as usize,
                    application: name,
                    entry: "files".into(),
                    candidates: vec![],
                };
                let mut records = vec![problem.record(&files.local.module)];
                with_di_records(&mut records, p);
                return Err((records, vec![]));
            }
        }
    }
    Ok(prog)
}

/// `with_files` for the modules of one package, which `test` builds one program each for: they share what the first one's
/// build read, so the folder is read once and held once.
fn with_files_once(mut prog: fortis_mir::model::Program, p: &Path, kept: &mut Vec<fortis_mir::model::LocalFiles>) -> Result<fortis_mir::model::Program, (Vec<Record>, Vec<fortis_mir::build::BuildError>)> {
    for files in prog.applications_mut().filter_map(|h| h.files.as_mut()) {
        if let Some(k) = kept.iter().find(|k| (&files.local.base, &files.local.module) == (&k.base, &k.module)) {
            files.local.read = k.read.clone();
        }
    }
    let prog = with_files(prog, p)?;
    for files in prog.applications().filter_map(|h| h.files.as_ref()) {
        if !kept.iter().any(|k| (&files.local.base, &files.local.module) == (&k.base, &k.module)) {
            kept.push(files.local.clone());
        }
    }
    Ok(prog)
}

/// Write the generated crate's `src/files.bin`, the content of the files the program serves (X-1366), or remove one an
/// earlier build left; true when it was written. The file is written aside and renamed, and then both it and `main.rs`,
/// whose table says where each file is, are read back: a build whose crate is not what was generated stops here, since
/// an executable made of one build's table and another's content would serve one file's bytes as another's.
fn write_files(dir: &Path, lowered: &fortis_lower::Lowered) -> Result<bool, String> {
    let at = dir.join("src").join("files.bin");
    let Some(content) = &lowered.files else {
        let _ = std::fs::remove_file(&at);
        return Ok(false);
    };
    let holds = |path: &Path, wanted: &[u8]| std::fs::read(path).is_ok_and(|held| held == wanted);
    let changed = !holds(&at, content);
    if changed {
        let part = at.with_extension(format!("part{}", std::process::id()));
        if let Err(e) = std::fs::write(&part, &**content).and_then(|_| std::fs::rename(&part, &at)) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{}, the content of the files the application serves, could not be written ({e})", shown(&at)));
        }
    }
    let main = dir.join("src").join("main.rs");
    for (path, wanted) in [(&at, content.as_slice()), (&main, lowered.main_rs.as_bytes())] {
        if !holds(path, wanted) {
            return Err(format!("{} does not hold what the build wrote there, so the executable would serve the wrong files", shown(path)));
        }
    }
    Ok(changed)
}

fn write_if_changed(path: &Path, content: &str) {
    if std::fs::read_to_string(path).map_or(true, |old| old != content) {
        let _ = std::fs::write(path, content);
    }
}

/// A program's name for its generated crate and executable: a file's stem, or a package directory's whole name
/// (`acme.main.async` is not `acme.main`, so two packages never share a crate).
fn program_stem(p: &Path) -> String {
    if p.is_dir() {
        p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    }
}

/// `E-NAM-030` for every module of a file or package that imports a standard module the target lacks.
fn target_records(p: &Path, target: &str) -> Vec<Record> {
    let mut files = Vec::new();
    if p.is_dir() {
        ft_files(&p.join("src"), &mut files);
    } else {
        files.push(p.to_path_buf());
    }
    let mut out = Vec::new();
    for f in files {
        let src = read_module(&f);
        if let Ok(parsed) = fortis_syntax::parse_module(&src) {
            out.extend(fortis_names::features::check_imports(&parsed, &shown(&f), target));
        }
    }
    out
}

/// Whether any module of the program at `p` (a module file, or a package with its dependencies) imports
/// `fortis.http` or a module under it, or `fortis.mail`, whose sessions use the same sockets and TLS: such a program
/// links the runtime with the vendored HTTP stack (X-898, X-1419).
fn imports_http(p: &Path) -> bool {
    program_files(p).iter().any(|f| fortis_syntax::parse_module(&read_module(f)).map_or(false, |m| fortis_names::features::imports_http(&m) || fortis_names::features::imported_modules(&m).iter().any(|n| n == "fortis.security" || n.starts_with("fortis.security.") || n == "fortis.mail")))
}

/// Includes imported modules in dependency packages, just like HTTP runtime selection.
fn imports_data(p: &Path) -> bool {
    program_files(p).iter().any(|f| fortis_syntax::parse_module(&read_module(f)).map_or(false, |m|
        fortis_names::features::imported_modules(&m).iter().any(|n| n == "fortis.data" || n.starts_with("fortis.data.") || n == "fortis.security.sessions" || n == "fortis.security.openid")))
}
/// Whether the program imports `fortis.data.postgres`: its data runtime adds PostgreSQL's client (X-1407).
fn imports_postgres(p: &Path) -> bool {
    program_files(p).iter().any(|f| fortis_syntax::parse_module(&read_module(f)).map_or(false, |m|
        fortis_names::features::imported_modules(&m).iter().any(|n| n == "fortis.data.postgres")))
}
fn runtime_features(p: &Path) -> Vec<&'static str> {
    let mut features = vec![];
    if imports_http(p) { features.push("http"); }
    if imports_data(p) { features.push("data"); }
    if imports_postgres(p) { features.push("postgres"); }
    features
}

/// Whether any module of the program, its tests included, imports `fortis.security.testing` (X-1417).
fn imports_security_testing(p: &Path) -> bool {
    let directory = if p.is_dir() { Some(p.to_path_buf()) } else { package_dir_of(p) };
    let files: Vec<PathBuf> = match directory {
        None => vec![p.to_path_buf()],
        Some(dir) => fortis_names::project::with_test_modules(true, || {
            fortis_names::resolve::PackageSet::load(&dir, &fortis_names::project::search_dir(&dir))
                .map(|ps| ps.packages.iter().flat_map(|(_, p)| p.modules.values().map(|m| m.file.clone())).collect())
                .unwrap_or_default()
        }),
    };
    files.iter().any(|f| fortis_syntax::parse_module(&read_module(f)).map_or(false, |m|
        fortis_names::features::imported_modules(&m).iter().any(|n| n == "fortis.security.testing")))
}

/// The runtime's features for a native build: a test build whose tests import `fortis.security.testing` links its
/// local issuer too (the `testing` feature), which no program's own build holds (X-1417).
fn native_features(p: &Path, tests: bool) -> Vec<&'static str> {
    let mut features = runtime_features(p);
    if tests && imports_security_testing(p) { features.push("testing"); }
    features
}

fn sha_file(p: &Path) -> String {
    fortis_names::sha256::sha256(&std::fs::read(p).unwrap_or_default())
}

/// Write `content` unless the file already holds it; true when written (PROG-NFR-07).
fn write_changed(path: &Path, content: &str) -> bool {
    if std::fs::read_to_string(path).map_or(true, |old| old != content) {
        let _ = std::fs::write(path, content);
        true
    } else {
        false
    }
}

/// `fortisc build` (DEL-43): see build.rs. `--emit-only` (v0.1 R17, X-541) writes each program's generated crate
/// where the build would compile it and builds nothing: no runtime prebuild, no rustc, no executable, no manifest.
fn run_build(files: &[&String], flag: &dyn Fn(&str) -> Option<String>, as_json: bool, emit_only: bool) -> ExitCode {
    use std::time::Instant;
    // a release build holds every toolchain pin of a lockfile, as `lock --check` does (LR 4.1; X-1326)
    fortis_names::lock::verify_toolchain_strictly();
    let root = fortis_names::library::repo_root();
    let host = build::native_host();
    let target = flag("--target").unwrap_or_else(|| host.to_string());
    let features = fortis_names::features::features(&target).unwrap_or_default();
    // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
    let (lib, core) = fortis_mir::cache::library(&root);
    let work = root.join("build").join("native-build");
    let mut bad = false;
    for f in files {
        let t0 = Instant::now();
        // a module file under a package's src/ is that package (D-327): the package check, then the package program
        let unit = run_unit(f);
        let p = unit.root.as_path();
        // 1. the check, with the target's feature set: a module the target lacks fails here, before any native step
        // under a lint policy, a package's imports are judged with its test syntax in place, as `check` judges them (D-923)
        let checked = || if p.is_dir() { fortis_types::check::check_package_dir(p, &fortis_names::project::search_dir(&p)) } else { check_file(f) };
        let mut recs = if lint_policy_applies(p, &fortis_types::api::run_options()) { with_module_import_lints(checked, || program_files(p)) } else { checked() };
        with_di_records(&mut recs, p); // the kit's findings, as `check` reports them (D-139)
        recs.extend(target_records(p, &target));
        // plan compatibility (E-EFF-030), the build-time step check does not run (PROG-VM-04)
        if !recs.iter().any(|r| r.severity == "error") {
            recs.extend(plan_records(p));
        }
        // 2. a package that ships a build script is refused (PROG-CMP-06)
        if p.is_dir() {
            let dirs: Vec<std::path::PathBuf> = match fortis_names::resolve::PackageSet::load(p, &fortis_names::project::search_dir(&p)) {
                Ok(ps) => ps.packages.iter().map(|(_, q)| q.dir.clone()).collect(),
                Err(_) => vec![p.to_path_buf()],
            };
            recs.extend(build::build_scripts(&dirs).iter().map(|(pkg, script)| build::build_script_record(pkg, script)));
            // a native build also holds the Rust toolchain to the lockfile (check holds the rest, DEL-42)
            if !recs.iter().any(|r| r.severity == "error") {
                recs.extend(fortis_names::lock::load_records(p, &fortis_names::project::search_dir(&p),
                    fortis_names::lock::Pins::All, false).into_iter().filter(|r| r.message.contains("Rust toolchain")));
            }
        }
        emit_records(&recs, as_json);
        if recs.iter().any(|r| r.severity == "error") {
            bad = true;
            continue;
        }
        if target != host {
            eprintln!("{f}: checked for {target}; building for it needs that target's linker and SDK, which this host does not declare");
            bad = true;
            continue;
        }
        let src = if p.is_dir() { String::new() } else { read_module(p) };
        let build_at = if p.is_dir() { shown(&p) } else { f.to_string() };
        let prog = match build_target(&build_at, &src, &lib).and_then(|b| with_files(b, p)) {
            Ok(prog) => fortis_mir::link(prog, &core),
            Err((recs, errs)) => {
                emit_records(&recs, as_json);
                for e in errs {
                    eprintln!("{f}:{}: not built: {}", e.line, e.message);
                }
                bad = true;
                continue;
            }
        };
        if let Some(v) = fortis_validate::validate_selected(&prog, &user_name).into_iter().next() {
            emit_records(&[internal_defect(f, v.line as usize, &format!("the typed IR is invalid ({} in {}): {}", v.check, v.function, v.message), "")], as_json);
            bad = true;
            continue;
        }
        // a program with no entry `main` (a file without one, a package whose manifest names no entry module) has
        // nothing to run: the build refuses it with the message `run` and the VM give, rather than produce an
        // executable that does nothing and succeeds (4.6; D-885)
        if !has_entry_main(&prog) {
            // a package's entry module without `main` is E-NAM-001 at the check, so a package here names no entry
            // module, which `run` reports in the same words
            eprintln!("{f}: not built: {}", if p.is_dir() { "the manifest names no entry module" } else { NO_MAIN });
            bad = true;
            continue;
        }
        // the instantiation budget (E-LIM-001): a generic function instantiating itself at ever larger types has no
        // last instantiation, so the build stops here rather than hand the backend an unbounded program
        if let Err(x) = fortis_validate::limits::instantiations(&prog) {
            let r = Record::new(
                "E-LIM-001",
                format!(
                    "the build's budget of {} is exhausted in {}: a generic function instantiates itself at an ever larger type, so it has no last instantiation; recurse through a non-generic helper over the concrete type, or pass a `dynamic` interface value",
                    x.budget,
                    x.function.rsplit("::").next().unwrap_or(&x.function)
                ),
                "PROG-SEC-01",
                f,
                x.line as usize,
                1,
                fortis_diag::Json::obj([("budget", fortis_diag::Json::str(&x.budget)), ("operation", fortis_diag::Json::str(&format!("instantiating {}", x.chain.join(" -> "))))]),
            );
            emit_records(&[r], as_json);
            bad = true;
            continue;
        }
        let frontend_ms = t0.elapsed().as_secs_f64() * 1e3;
        let stem = program_stem(p);
        // where the executable goes, known before anything is compiled: by default build/bin/STEM in the package's folder, or
        // beside a module file in no package (D-2410), by the host's executable name (STEM.exe on Windows, whose shells run
        // `build\bin\STEM` only by that suffix; D-2224); `--out` names the file exactly
        let out_path = match flag("--out").map_or_else(|| build::default_out(p, &stem), |o| Ok(std::path::PathBuf::from(o))) {
            Ok(out) => out,
            Err(why) if !emit_only => {
                eprintln!("{f}: not built: {why}");
                bad = true;
                continue;
            }
            Err(_) => std::path::PathBuf::new(), // `--emit-only` writes no executable
        };
        // 3. lower: the generated crate, rewriting only the files that changed
        let crate_name = format!("fb_{}", stem.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect::<String>());
        // the generated Cargo.toml (a reproduction aid: `cargo build` in its directory) names the runtime relatively
        let (report_file, decl_files) = report_files(f);
        let opts = fortis_lower::Options { runtime: "../../../compiler/crates/fortis-native".into(), crate_name: crate_name.clone(), file: report_file, decl_files, tests: false };
        let t1 = Instant::now();
        let mut lowered = match fortis_lower::lower(&prog, &opts) {
            Ok(l) => fortis_lower::with_service_version(l, package_version(p).as_deref()),
            Err(es) => {
                let e = &es[0];
                emit_records(&[internal_defect(f, e.line as usize, &format!("the lowering has no shape for {} ({})", e.function, e.message), "")], as_json);
                bad = true;
                continue;
            }
        };
        // with the check's records, the same way: a launch either names is named alike (deep review of 11 December; D-3166)
        emit_records(&scheduled_records(f, &opts, &lowered), as_json);
        // a program that imports `fortis.http` links the runtime with the vendored HTTP stack (X-898)
        let http = imports_http(p);
        let data = imports_data(p);
        let postgres = imports_postgres(p);
        lowered.cargo_toml = fortis_lower::cargo_manifest(&opts, &runtime_features(p));
        if !http && lowered.main_rs.contains("rt::tokens::") {
            // the token verifiers' signatures are ring's, in the HTTP runtime alone (X-926, X-930)
            emit_records(&[build::tokens_without_http_record(f)], as_json);
            bad = true;
            continue;
        }
        let lower_ms = t1.elapsed().as_secs_f64() * 1e3;
        let dir = work.join(&crate_name);
        // one build of this crate at a time, until its executable is published (D-2265)
        let _held = match native_prod::lock_crate(&dir) {
            Ok(l) => l,
            Err(e) => {
                emit_records(&[build::toolchain_record(f, &e)], as_json);
                bad = true;
                continue;
            }
        };
        let _ = std::fs::create_dir_all(dir.join("src"));
        let mut rewritten = Vec::new();
        for (name, content) in [("Cargo.toml", &lowered.cargo_toml), ("src/main.rs", &lowered.main_rs)] {
            if write_changed(&dir.join(name), content) {
                rewritten.push(name.to_string());
            }
        }
        match write_files(&dir, &lowered) {
            Ok(true) => rewritten.push("src/files.bin".to_string()),
            Ok(false) => {}
            Err(e) => {
                emit_records(&[build::toolchain_record(f, &e)], as_json);
                bad = true;
                continue;
            }
        }
        // `--emit-only` (R17, X-541): the crate is written where the build would compile it, and the build stops:
        // no runtime prebuild, no rustc, no executable, no build manifest (there is no build to record)
        if emit_only {
            if as_json {
                outln!("{}", fortis_diag::Json::obj([("kind", fortis_diag::Json::str("emit")), ("program", fortis_diag::Json::str(f.as_str())), ("crate", fortis_diag::Json::str(&shown(&dir)))]).to_record_line());
            } else {
                outln!("emitted the crate for {f}: {}", shown(&dir));
            }
            continue;
        }
        // 4. the runtime crates, vendored and prebuilt: their graph holds no build script and no registry crate, or,
        // for a program that imports `fortis.http`, adds the crates of compiler/vendor and their four build scripts
        let (rlib, deps) = match build::prebuilt_runtime_with_data(&root, http, data, postgres) {
            Ok(x) => x,
            Err(build::RuntimeError::Graph(e)) => {
                emit_records(&[build::build_script_record(&root.join("compiler").join("crates").join("fortis-native"), Path::new(&e))], as_json);
                bad = true;
                continue;
            }
            Err(build::RuntimeError::Tool(e)) => {
                emit_records(&[build::toolchain_record(f, &e)], as_json);
                bad = true;
                continue;
            }
        };
        // 5. compile and link with rustc, the link timed by this executable acting as the linker; an unchanged
        // program against an unchanged runtime is not compiled again
        let exe_self = std::env::current_exe().unwrap_or_default();
        let built = dir.join(build::executable_name(&crate_name));
        // rustc writes a staging file. A success that does not create it must not refresh the stamp or publish
        // the previous `built` (D-55). The staging name is constant, so it does not churn the stamp by itself
        // beyond the one-time change of `-o`.
        let staged = dir.join(format!("{crate_name}.staged"));
        let rustc_args = build::rustc_args(&root, &crate_name, &dir.join("src").join("main.rs"), &staged, &rlib, &deps, &exe_self);
        // what the executable is made of: the files it serves are a part of it as `main.rs` is (X-1366)
        let served = lowered.files.as_ref().map(|_| sha_file(&dir.join("src").join("files.bin"))).unwrap_or_default();
        let stamp_want = fortis_names::sha256::sha256(format!("{}{served}\n{}\n{}", sha_file(&dir.join("src").join("main.rs")), sha_file(&rlib), rustc_args.join(" ")).as_bytes());
        let stamp = dir.join("stamp");
        let times = dir.join("link-times.txt");
        let _ = std::fs::remove_file(&times);
        let t2 = Instant::now();
        if !(built.exists() && std::fs::read_to_string(&stamp).map_or(false, |s| s.trim() == stamp_want)) {
            let _ = std::fs::remove_file(&staged);
            let out = fortis_names::toolchain::rust_tool("rustc", &dir).args(&rustc_args).env("FORTIS_LINK_TIMES", &times).output();
            match out {
                Ok(o) if o.status.success() => match std::fs::metadata(&staged) {
                    Ok(m) if m.len() > 0 => {
                        if let Err(e) = std::fs::rename(&staged, &built) {
                            emit_records(&[backend_error(f, &dir, &format!("rustc wrote an executable but it could not replace the previous one ({e})"), &rustc_args)], as_json);
                            bad = true;
                            continue;
                        }
                        let _ = std::fs::write(&stamp, &stamp_want);
                    }
                    Ok(_) => {
                        let _ = std::fs::remove_file(&staged);
                        emit_records(&[backend_error(f, &dir, "rustc reported success but the executable it wrote is empty", &rustc_args)], as_json);
                        bad = true;
                        continue;
                    }
                    Err(e) => {
                        emit_records(&[backend_error(f, &dir, &format!("rustc reported success but wrote no executable ({e})"), &rustc_args)], as_json);
                        bad = true;
                        continue;
                    }
                },
                Ok(o) => {
                    let _ = std::fs::remove_file(&staged);
                    emit_records(&[backend_error(f, &dir, &String::from_utf8_lossy(&o.stderr), &rustc_args)], as_json);
                    bad = true;
                    continue;
                }
                Err(e) => {
                    emit_records(&[build::toolchain_record(f, &format!("rustc: {e}"))], as_json);
                    bad = true;
                    continue;
                }
            }
        }
        // the executable that will be published is the one rustc's staging file replaced, never a stale binary
        // left behind a new stamp (D-55)
        match std::fs::metadata(&built) {
            Ok(m) if m.len() > 0 => {}
            Ok(_) => {
                emit_records(&[backend_error(f, &dir, "rustc reported success but the executable it wrote is empty", &rustc_args)], as_json);
                bad = true;
                continue;
            }
            Err(e) => {
                emit_records(&[backend_error(f, &dir, &format!("rustc reported success but wrote no executable ({e})"), &rustc_args)], as_json);
                bad = true;
                continue;
            }
        }
        let cargo_ms = t2.elapsed().as_secs_f64() * 1e3;
        let link_ms: f64 = std::fs::read_to_string(&times).unwrap_or_default().lines().filter_map(|l| l.trim().parse::<f64>().ok()).fold(0.0, |a, b| a + b);
        // 6. the executable and its manifest
        if let Some(d) = out_path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let bytes = match std::fs::read(&built) {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                emit_records(&[backend_error(f, &dir, "rustc reported success but the executable it wrote is empty", &rustc_args)], as_json);
                bad = true;
                continue;
            }
            Err(e) => {
                emit_records(&[backend_error(f, &dir, &format!("the executable rustc wrote could not be read ({e})"), &rustc_args)], as_json);
                bad = true;
                continue;
            }
        };
        // a failure to publish is a failed build: it exits non-zero and leaves the previous executable in
        // place. The bytes land in a sibling temporary and replace `out` only once they are runnable (D-55).
        if let Err(e) = build::publish_executable(&out_path, &bytes) {
            emit_records(&[internal_defect(f, 1, &e, "")], as_json);
            bad = true;
            continue;
        }
        let mut inputs = Vec::new();
        let mut sources = Vec::new();
        if p.is_dir() {
            sources.push(p.join("project.yaml"));
            ft_files(&p.join("src"), &mut sources);
            if p.join("fortis.lock").exists() {
                sources.push(p.join("fortis.lock"));
            }
        } else {
            sources.push(p.to_path_buf());
        }
        for s in &sources {
            inputs.push((fortis_names::resolve::rel(s), fortis_names::sha256::sha256(read_source_or_exit(s).as_bytes())));
        }
        // the files it serves are inputs too, each with the digest its `ETag` gives (X-1366)
        let mut generated = vec![("Cargo.toml".into(), sha_file(&dir.join("Cargo.toml"))), ("src/main.rs".into(), sha_file(&dir.join("src").join("main.rs")))];
        let served: Vec<_> = prog.applications().filter_map(|h| h.files.as_ref()).filter_map(|f| f.local.read.as_ref().map(|r| (f, r))).collect();
        for (f, read) in &served {
            let folder = f.local.base.join(&f.folder);
            inputs.extend(read.files.iter().map(|(path, digest, _, _)| (fortis_names::resolve::rel(&folder.join(path)), digest.clone())));
        }
        if !served.is_empty() {
            generated.push(("src/files.bin".into(), sha_file(&dir.join("src").join("files.bin"))));
        }
        let mut effects = std::collections::BTreeMap::new();
        for func in prog.functions.iter().filter(|x| fortis_mir::model::is_user_module(&x.module) && x.body.is_some()) {
            effects.insert(func.name.clone(), (func.effects.effects.iter().map(|(e, _)| e.clone()).collect(), func.effects.authorities.iter().cloned().collect()));
        }
        let manifest = build::Manifest {
            program: f.to_string(),
            target: target.clone(),
            features: features.clone(),
            inputs,
            generated,
            rewritten,
            binary: Some((fortis_names::sha256::sha256(&bytes), bytes.len() as u64, build::elf_sections(&bytes))),
            allocation: build::allocation(&prog, &lowered.audit),
            effects,
            trust: build::trust(&prog),
            timings: vec![("frontend", frontend_ms), ("lower", lower_ms), ("compile", (cargo_ms - link_ms).max(0.0)), ("link", link_ms)],
            compiler: fortis_names::lock::compiler_digest(),
            stdlib: fortis_names::lock::stdlib_digest(),
        };
        let mpath = std::path::PathBuf::from(format!("{}.build.json", shown(&out_path)));
        let previous = std::fs::read_to_string(&mpath).ok().and_then(|t| fortis_diag::Json::parse(&t).ok());
        let j = manifest.to_json(previous.as_ref());
        let _ = build::write_new(&mpath, format!("{}\n", j.to_line()).as_bytes());
        if as_json {
            outln!("{}", fortis_diag::Json::obj([("kind", fortis_diag::Json::str("build")), ("binary", fortis_diag::Json::str(&shown(&out_path))), ("manifest", fortis_diag::Json::str(&shown(&mpath)))]).to_record_line());
        } else {
            let size = bytes.len();
            let delta = j.get("changes").and_then(|c| c.get("code_size")).and_then(|c| c.get("bytes")).map(|d| format!(" ({}{} bytes)", if matches!(d, fortis_diag::Json::Int(i) if *i >= 0) { "+" } else { "" }, d.to_line())).unwrap_or_default();
            outln!("built {} for {target}: {size} bytes{delta}; compile {:.0} ms, link {:.0} ms; manifest {}", shown(&out_path), (cargo_ms - link_ms).max(0.0), link_ms, shown(&mpath));
        }
    }
    if bad {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// What `run` (the interpreter and the VM) and `build` say of a program with no entry `main` (D-885).
const NO_MAIN: &str = "no main";

/// Whether the linked program has an entry `main` to run: a file's own, or a package's entry module's (4.6).
fn has_entry_main(p: &fortis_mir::model::Program) -> bool {
    p.entry.as_ref().and_then(|e| p.function(e)).is_some()
}

/// An internal defect (`E-INT-001`): the compiler failed in a way no source program should cause.
fn internal_defect(file: &str, line: usize, what: &str, reproduction: &str) -> Record {
    Record::new(
        "E-INT-001",
        format!("internal compiler defect: {what}"),
        "PROG-CMP-05",
        file,
        line.max(1),
        1,
        fortis_diag::Json::obj([("reproduction", fortis_diag::Json::str(reproduction))]),
    )
}

/// The warnings (`E-INT-004`) for the pool launches a native build runs on the scheduler's thread instead of a pool's
/// threads, each with its reason (LR 12.5; D-1809, D-1810): never a silent fallback. A warning never changes the
/// build's exit status.
/// The build's `E-INT-004` records, each in the file of the function that launches, named as the check names it: a
/// package's module file (`opts.decl_files`, else its entry module's), or the program's file as `user` gave it. The
/// launches the check already named there are left out (D-3098).
fn scheduled_records(user: &str, opts: &fortis_lower::Options, lowered: &fortis_lower::Lowered) -> Vec<Record> {
    let mut warned = POOL_WARNED.with(|seen| std::mem::take(&mut *seen.borrow_mut()));
    let file_of = |function: &str| {
        if opts.decl_files.is_empty() {
            return user.to_string();
        }
        let module = function.split_once("::").map(|(m, _)| format!("{m}::"));
        let named = |key: &str| opts.decl_files.iter().find(|(k, _)| k == key).map(|(_, f)| f.clone());
        let file = named(function).or_else(|| module.as_deref().and_then(named)).unwrap_or_else(|| opts.file.clone());
        // below the package's folder as the command named it, as the check's records name a module's file
        if Path::new(user).is_dir() { fortis_diag::paths::shown(Path::new(user).join(&file)) } else { file }
    };
    // the check names a file as its command was given it, absolute or not: a launch it named is matched by the file
    // itself, found from the package's root
    let root = run_unit(user).root;
    // each check record stands for one launch: the build leaves out as many of its own with that file, line and reason
    let mut named = |file: &str, line: usize, why: &str| {
        let mut keys = vec![(file.to_string(), line, why.to_string()), (same_file(file, Some(&root)), line, why.to_string())];
        keys.dedup();
        if !keys.iter().any(|k| warned.get(k).is_some_and(|n| *n > 0)) {
            return false;
        }
        // the same record may be counted under both ways of writing its file: take it from both
        for k in &keys {
            if let Some(n) = warned.get_mut(k) {
                *n = n.saturating_sub(1);
            }
        }
        true
    };
    lowered.audit.scheduled.iter().map(|(function, line, pool, reason)| (file_of(function), *line as usize, *pool, reason)).filter(|(file, line, _, reason)| !named(file, *line, reason)).map(|(file, line, pool, reason)| {
        let mut r = Record::new(
            "E-INT-004",
            format!("{reason}; it runs correctly, one task at a time with the scheduler's other tasks"),
            "LANG-12-05",
            &file,
            line.max(1),
            1,
            // the fields the checkers' record has (fortis-types pool_placement.rs, checker/pool_placement.py); an internal
            // record names its reproduction, here what keeps the work on the scheduler's thread
            fortis_diag::Json::obj([("pool", fortis_diag::Json::str(pool)), ("reproduction", fortis_diag::Json::str(reason))]),
        );
        r.severity = "warning";
        r
    }).collect()
}

/// The file `path` names, found from the current directory or else from `base`, as one text whatever way it is
/// written; the path itself when it names none.
fn same_file(path: &str, base: Option<&Path>) -> String {
    let p = Path::new(path);
    fortis_diag::paths::canonical(p)
        .ok()
        .or_else(|| base.and_then(|b| fortis_diag::paths::canonical(b.join(p)).ok()))
        .map_or_else(|| path.to_string(), fortis_diag::paths::shown)
}

/// A backend error (`E-INT-002`, PROG-CMP-05): rustc rejected the generated Rust, which is always a compiler defect
/// in the Rust-checked fragment; the error is mapped to the Fortis function it came from by the generated markers.
fn backend_error(file: &str, crate_dir: &Path, stderr: &str, rustc_args: &[String]) -> Record {
    let main_rs = std::fs::read_to_string(crate_dir.join("src").join("main.rs")).unwrap_or_default();
    let lines: Vec<&str> = main_rs.lines().collect();
    let first = stderr.lines().find(|l| l.starts_with("error")).unwrap_or("rustc failed").to_string();
    let at = stderr.lines().filter(|l| l.trim().starts_with("--> ")).find_map(|l| l.split("src/main.rs:").nth(1)).and_then(|r| r.split(':').next()).and_then(|n| n.parse::<usize>().ok());
    let (origin, statement) = at.map_or((None, None), |n| generated_origin(&lines, n));
    let (function, line) = match origin.as_deref().and_then(|o| o.rsplit_once(" line ")) {
        Some((func, ln)) => (func.to_string(), statement.unwrap_or_else(|| ln.parse().unwrap_or(1))),
        None => (String::new(), 1),
    };
    let repro = format!("in {}: rustc {}{}", shown(&crate_dir), rustc_args.join(" "), at.map(|n| format!(" (src/main.rs:{n})")).unwrap_or_default());
    // in a package, the function's module names its file (`pkg.mod::label` is `src/mod.ft`)
    let dir = Path::new(file);
    let source = if dir.is_dir() && !function.is_empty() {
        let pkg = std::fs::read_to_string(dir.join("project.yaml")).ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("name:").map(|n| n.trim().to_string()))).unwrap_or_default();
        let module = function.split("::").next().unwrap_or("");
        module.strip_prefix(&format!("{pkg}.")).map(|m| shown(dir.join("src").join(format!("{}.ft", m.replace('.', "/"))))).unwrap_or_else(|| file.to_string())
    } else {
        file.to_string()
    };
    let file = source.as_str();
    Record::new(
        "E-INT-002",
        if function.is_empty() { format!("internal compiler defect: the generated Rust does not compile ({first})") } else { format!("internal compiler defect: the Rust generated for {function} does not compile ({first})") },
        "PROG-CMP-05",
        file,
        line,
        1,
        // rustc's whole message for the first error, not only its first line (D-57.10)
        fortis_diag::Json::obj([("reproduction", fortis_diag::Json::str(&repro)), ("rustc", fortis_diag::Json::str(&rustc_message(stderr)))]),
    )
}

/// Where the generated line `at` (1-based) came from: the marker of the function it is in (`main::function main line
/// 17`), and the line of the statement it is in, from the nearest statement marker after that function's (`// fortis line
/// 21`), if any (the triage's row 18). A line of the function's head has no statement.
fn generated_origin(lines: &[&str], at: usize) -> (Option<String>, Option<usize>) {
    let mut statement = None;
    for l in lines.iter().take(at).rev() {
        let l = l.trim();
        if let Some(origin) = l.strip_prefix("// fortis: ") {
            return (Some(origin.to_string()), statement);
        }
        if statement.is_none() {
            statement = l.strip_prefix("// fortis line ").and_then(|n| n.parse().ok());
        }
    }
    (None, None)
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    /// The triage's row 18: rustc's line maps to the statement it is in, and to the function's head line where no
    /// statement marker comes after the function's own.
    #[test]
    fn a_generated_line_maps_to_its_statement() {
        let rs = "// fortis: main::function show line 5\npub fn show() {\n    // fortis line 6\n    a();\n}\n// fortis: main::function main line 17\npub fn main() {\n    // fortis line 18\n    let x = 1;\n    // fortis line 21\n    show(\n        &(y, 1));\n}\n";
        let lines: Vec<&str> = rs.lines().collect();
        assert_eq!(generated_origin(&lines, 12), (Some("main::function main line 17".to_string()), Some(21)));
        assert_eq!(generated_origin(&lines, 9), (Some("main::function main line 17".to_string()), Some(18)));
        // the head of a function: its own line, not the previous function's last statement
        assert_eq!(generated_origin(&lines, 7), (Some("main::function main line 17".to_string()), None));
        assert_eq!(generated_origin(&lines, 4), (Some("main::function show line 5".to_string()), Some(6)));
        // before any function
        assert_eq!(generated_origin(&["use rt;"], 1), (None, None));
    }

    #[test]
    fn a_backend_error_names_the_statement_line() {
        let dir = std::env::temp_dir().join(format!("fortisc-origin-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src").join("main.rs"), "// fortis: main::function main line 17\npub fn main() {\n    // fortis line 21\n    show(&(x, 1));\n}\n").unwrap();
        let stderr = "error[E0308]: mismatched types\n  --> /fortis/build/native-build/fb_x/src/main.rs:4:10\n";
        let record = backend_error("x.ft", &dir, stderr, &[]);
        std::fs::remove_dir_all(&dir).ok();
        let text = record.to_json_line();
        assert!(text.contains("\"line\":21"), "{text}");
        assert!(text.contains("the Rust generated for main::function main does not compile"), "{text}");
    }
}

/// rustc's message for the first error in its standard error: the `error` line and every line after it up to the next
/// diagnostic (`error`, `warning`), rustc's closing notes or the end, without trailing blank lines (D-57.10). Cargo's
/// own lines (`Compiling`, `error: could not compile`) are not part of it.
fn rustc_message(stderr: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in stderr.lines() {
        let starts = l.starts_with("error") && !l.starts_with("error: could not compile");
        if out.is_empty() {
            if starts {
                out.push(l);
            }
            continue;
        }
        if l.starts_with("error") || l.starts_with("warning") || l.starts_with("For more information") || l.starts_with("Some errors have") {
            break;
        }
        out.push(l);
    }
    while out.last().map_or(false, |l| l.trim().is_empty()) {
        out.pop();
    }
    if out.is_empty() { "rustc failed".to_string() } else { out.join("\n") }
}

#[cfg(test)]
mod backend_error_tests {
    use super::*;

    #[test]
    fn rustc_message_keeps_the_first_error_whole() {
        let stderr = "   Compiling app v0.1.0 (/tmp/app)\nerror[E0308]: mismatched types\n --> src/main.rs:12:5\n   |\n12 |     x\n   |     ^ expected `i64`, found `bool`\n\nerror[E0425]: cannot find value `y`\n --> src/main.rs:14:1\n\nFor more information about this error, try `rustc --explain E0308`.\nerror: could not compile `app` (bin \"app\") due to 2 previous errors\n";
        assert_eq!(rustc_message(stderr), "error[E0308]: mismatched types\n --> src/main.rs:12:5\n   |\n12 |     x\n   |     ^ expected `i64`, found `bool`");
        assert_eq!(rustc_message("error: linker `cc` not found\n  |\n  = note: No such file\n\nerror: aborting due to 1 previous error\n"), "error: linker `cc` not found\n  |\n  = note: No such file");
        assert_eq!(rustc_message("warning: unused\nerror: could not compile `x`\n"), "rustc failed");
        assert_eq!(rustc_message(""), "rustc failed");
    }

    #[test]
    fn a_backend_error_carries_rustc_s_message() {
        let dir = std::env::temp_dir().join(format!("fortis-k-backend-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src").join("main.rs"), "fn main() {\n    // fortis: main::function f line 3\n    let x: i64 = true;\n}\n").unwrap();
        let stderr = "error[E0308]: mismatched types\n --> src/main.rs:3:18\n  |\n3 |     let x: i64 = true;\n  |            ---   ^^^^ expected `i64`, found `bool`\n";
        let r = backend_error("prog.ft", &dir, stderr, &["--edition".to_string(), "2021".to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(r.code, "E-INT-002");
        assert_eq!(r.line, 3);
        assert!(r.message.ends_with("(error[E0308]: mismatched types)"), "{}", r.message);
        let rustc = r.fields.get("rustc").cloned().unwrap();
        assert_eq!(rustc, fortis_diag::Json::str(stderr.trim_end()));
        assert!(r.validate().is_empty(), "{:?}", r.validate());
    }
}

/// Records as JSON lines or as text (PROG-DIA-07): the format follows `--format`, else whether standard output is a
/// terminal; the text is rendered from the record.
fn json_output(args: &[String]) -> bool {
    use std::io::IsTerminal;
    match args.iter().position(|a| a == "--format").and_then(|i| args.get(i + 1)).map(|s| s.as_str()) {
        Some("json") => true,
        Some("text") => false,
        _ => !std::io::stdout().is_terminal(),
    }
}

thread_local! { static EMITTED_WARNINGS: std::cell::RefCell<std::collections::HashSet<String>> = Default::default(); }
// the lines whose pool launch the check already named with `E-INT-004`: the build's own record of it is not given again
// keyed by file (as written, and as found), line and reason, each counted: a line may hold two launches, one the check
// named and one only the build sees (review findings of 11 December; D-3098)
thread_local! { static POOL_WARNED: std::cell::RefCell<std::collections::HashMap<(String, usize, String), usize>> = Default::default(); }

/// `check --short` (X-1374): each diagnostic record in its short form, its fields at the defaults its schema publishes
/// left out (`Record::to_short_line`).
static SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn emit_records(recs: &[Record], json: bool) { emit_records_to(recs, json, false) }

/// What `run` and `test` write on standard error after a refusal's records, when nothing runs, in `fortis`'s words
/// (X-1296; D-1965).
fn findings_not_run(n: usize) -> String { format!("{n} finding{}; not run", if n == 1 { "" } else { "s" }) }
const PLAN_NOT_RUN: &str = "the plan conflicts with a claim; not run";

/// A record's text for standard output or standard error, its parts in colour on a terminal (X-1363).
fn coloured(text: String, to_stderr: bool) -> String {
    use std::io::IsTerminal;
    fortis_diag::colour::paint(text, if to_stderr { std::io::stderr().is_terminal() } else { std::io::stdout().is_terminal() })
}

/// `to_stderr`: a program command's check records go to standard error, so standard output stays the program's (D-906).
fn emit_records_to(recs: &[Record], json: bool, to_stderr: bool) {
    for r in recs {
        // The lint policy is applied before a command runs and again by the command's own check: a warning
        // already given in this run is not given twice.
        if r.severity == "warning" && !EMITTED_WARNINGS.with(|seen| seen.borrow_mut().insert(r.to_json_line())) {
            continue;
        }
        if r.code == "E-INT-004" {
            let why = r.fields.get("reproduction").and_then(|v| v.as_str()).unwrap_or_default().to_string();
            POOL_WARNED.with(|seen| {
                let mut seen = seen.borrow_mut();
                *seen.entry((r.file.clone(), r.line, why.clone())).or_insert(0) += 1;
                let found = same_file(&r.file, None);
                if found != r.file {
                    *seen.entry((found, r.line, why)).or_insert(0) += 1;
                }
            });
        }
        let line = if !json { coloured(r.render_text(), to_stderr) } else if SHORT.load(std::sync::atomic::Ordering::Relaxed) { r.to_short_line() } else { r.to_json_line() };
        if to_stderr { eprintln!("{line}"); } else { outln!("{}", line); }
    }
}

/// A runtime record's text: `fortis_vm::render::record_text`, the port of interpreter/records.py `render` for every
/// kind it renders (D-1915). `order`: the record's named fields in their text order (`fortis_vm::text_order`); the
/// JSON record sorts them.
fn render_runtime(r: &fortis_diag::Json, order: Option<&Vec<String>>) -> String {
    fortis_vm::render::record_text(r, order.map(Vec::as_slice))
}

type WarningData = std::collections::BTreeMap<String, (String, std::collections::BTreeMap<String, fortis_types::api::ApiFn>, Vec<Record>)>;

/// Read one version in its own package context. Only root source modules receive lints.
fn warning_data(path: &Path, strict: bool, local: bool) -> (WarningData, Vec<Record>) {
    use fortis_types::{api, check};
    use fortis_syntax::view::N;
    let mut out = WarningData::new();
    if path.is_dir() {
        let search = &fortis_names::project::search_dir(&path);
        let mut ps = match fortis_names::resolve::PackageSet::load(path, search) {
            Ok(ps) => ps,
            Err(_) => return (out, check::check_package_dir(path, search)),
        };
        let records = ps.run();
        if records.iter().any(|r| r.severity == "error") { return (out, records); }
        let root = ps.root().identity();
        let (records, _) = check::check_package_set_typed(&ps, |ty, tree, key, package| {
            if package.identity() == root {
                let module = key.strip_prefix(&format!("{}.", package.name)).unwrap_or(key).to_string();
                out.insert(module, (ty.dc.file.clone(), api::exported_typer(ty), api::lints(ty, tree, strict, local)));
            }
        });
        (out, records)
    } else {
        let src = read_module(path);
        let mut parsed = match fortis_syntax::parse_module(&src) {
            Ok(p) => p,
            Err(_) => return (out, check_file_in_context(&shown(&path))),
        };
        // a program command judges a single file without its test syntax, as its check does (R13), so an ill-typed
        // `examples` block or test does not hide the program's own warnings, as on `fortis run` (D-939)
        if !fortis_names::project::test_modules_enabled() { fortis_names::project::program_tree(&mut parsed.root); }
        let shown = shown(&path);
        let directory = package_dir_of(path);
        let unit = directory.as_deref().map_or(check::Unit::Alone(&shown), |dir| check::Unit::Package { dir, file: path });
        let (records, value) = check::check_unit_with(&parsed, &src, unit, |ty| {
            (ty.dc.file.clone(), api::exported_typer(ty), api::lints(ty, N::new(&parsed.root, &parsed.toks), strict, local))
        });
        if let Some(value) = value { out.insert(String::new(), value); }
        (out, records)
    }
}

fn warning_records(path: &Path, options: &fortis_types::api::WarningOptions) -> Vec<Record> {
    if options.baseline.is_none() && !options.strict && !options.local { return Vec::new(); }
    let (current, _) = warning_data(path, options.strict, options.local);
    let mut out: Vec<_> = current.values().flat_map(|(_, _, warnings)| warnings.iter().cloned()).collect();
    if let Some(before) = &options.baseline {
        let (previous, errors) = warning_data(Path::new(before), false, false);
        if errors.iter().any(|r| r.severity == "error") { out.extend(errors); return out; }
        for (key, (file, new, _)) in &current {
            if let Some((_, old, _)) = previous.get(key) {
                out.extend(fortis_types::api::compare(old, new, file));
            }
        }
    }
    out.sort_by(|a,b| (&a.file,a.line,a.column).cmp(&(&b.file,b.line,b.column)));
    out
}

/// The effect report's rows for one target (R30, X-855): a file, a module of a package (checked in its package, its
/// rows alone) or a package directory (every module of the root package); with the error records of a target the
/// checker rejects, which then has no rows: inference over a rejected module is not a fact. bin/fortis's
/// effect_rows reads the same targets.
fn effect_rows(path: &Path) -> (Vec<fortis_types::effect_report::Row>, Vec<Record>) {
    use fortis_types::{check, effect_report};
    let root = fortis_names::library::repo_root();
    let canonical = |p: &Path| fortis_diag::paths::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    // the error records of the modules reported: a record's file is relative to the repository or absolute
    let errors_in = |records: &[Record], files: &[PathBuf]| -> Vec<Record> {
        records.iter().filter(|r| {
            let rf = Path::new(&r.file);
            r.severity == "error" && files.contains(&canonical(&if rf.is_absolute() { rf.to_path_buf() } else { root.join(rf) }))
        }).cloned().collect()
    };
    let mut rows = Vec::new();
    let errors;
    if path.is_dir() {
        let search = &fortis_names::project::search_dir(&path);
        let mut ps = match fortis_names::resolve::PackageSet::load(path, search) {
            Ok(ps) => ps,
            Err(_) => return (rows, check::check_package_dir(path, search)),
        };
        let records = ps.run();
        if records.iter().any(|r| r.severity == "error") { return (rows, records.into_iter().filter(|r| r.severity == "error").collect()); }
        let root_id = ps.root().identity();
        let dir = canonical(path);
        let mut files = Vec::new();
        let (records, _) = check::check_package_set_typed(&ps, |ty, _, key, package| {
            if package.identity() != root_id { return; }
            let mpath = key.strip_prefix(&format!("{}.", package.name)).unwrap_or(key);
            let Some(m) = package.modules.get(mpath) else { return };
            let file = canonical(&m.file);
            let named = shown(path.join(file.strip_prefix(&dir).unwrap_or(&file)));
            rows.extend(effect_report::rows(ty, &named));
            files.push(file);
        });
        errors = errors_in(&records, &files);
    } else {
        let src = read_module(path);
        let shown = shown(&path);
        // the reading `check` gives the file (X-1226, X-1297): one it refuses has `check`'s records and no rows; a
        // module whose kits' elaboration failed is refused by the kits' records, as `check` refuses it
        let kit: Vec<Record> = di_records(path).into_iter().filter(|r| r.severity == "error").collect();
        if !kit.is_empty() {
            return (rows, kit);
        }
        let parsed = match judged(&shown, &src) {
            Ok(p) => p,
            Err(_) => return (rows, check_file_in_context(&shown).into_iter().filter(|r| r.severity == "error").collect()),
        };
        let directory = package_dir_of(path);
        let unit = directory.as_deref().map_or(check::Unit::Alone(&shown), |dir| check::Unit::Package { dir, file: path });
        let (records, value) = check::check_unit_with(&parsed, &src, unit, |ty| effect_report::rows(ty, &shown));
        errors = if directory.is_some() {
            let resolved: Vec<Record> = records.iter().filter(|r| r.severity == "error" && value.is_none()).cloned().collect();
            if resolved.is_empty() { errors_in(&records, &[canonical(path)]) } else { resolved }
        } else {
            records.into_iter().filter(|r| r.severity == "error").collect()
        };
        rows = value.unwrap_or_default();
    }
    if !errors.is_empty() { rows.clear(); }
    rows.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    (rows, errors)
}

/// `fmt --claims[=all] [--check|--write] PATH...` (R30, X-856): write the claims `effects` says would hold
/// (fortis_fmt::claims). `--check` lists each function's claims and exits 1 when there are any; `--write` writes
/// the files and counts the claims added; otherwise the result is printed. A rejected module is not formatted (exit
/// 1); a result the formatter cannot verify is a defect (exit 4), and nothing is written.
fn fmt_claims(paths: &[PathBuf], all: bool, check: bool, write: bool) -> ExitCode {
    let (mut added, mut pending, mut failed, mut defect) = (0usize, 0usize, 0, 0);
    for p in paths {
        let src = read_source_or_exit(p);
        let file = shown(&p);
        let package = enclosing_package(p);
        let unit = match &package {
            None => fortis_fmt::Unit::Alone(&file),
            Some((dir, _)) => fortis_fmt::Unit::Package { dir, file: p },
        };
        match fortis_fmt::claims::add(&src, unit, all) {
            Ok(fortis_fmt::claims::Added { text: out, written: rows, left }) => {
                for r in &left {
                    eprintln!("{}:{}:{}: {}: {} not added: the module would check differently with it (a use of the function cannot take the claim)", r.file, r.line, r.column, r.name, r.adds.join(" "));
                }
                let n: usize = rows.iter().map(|r| r.adds.len()).sum();
                if check {
                    for r in &rows {
                        outln!("{}:{}:{}: {}: add {}", r.file, r.line, r.column, r.name, r.adds.join(" "));
                    }
                    pending += n;
                } else if write {
                    if out != src {
                        if let Err(e) = std::fs::write(p, &out) { eprintln!("{}: {e}", shown(&p)); failed += 1; continue; }
                    }
                    added += n;
                } else {
                    if paths.len() > 1 { outln!("=== {}", shown(&p)); }
                    print!("{out}");
                }
            }
            Err(e @ fortis_fmt::FormatError::Syntax(_)) => { eprintln!("{}: {e}", shown(&p)); failed += 1; }
            // refused by the reading `check` gives a file (X-1226, X-1297): `check`'s records
            Err(e @ fortis_fmt::FormatError::Refused(_)) => {
                if let fortis_fmt::FormatError::Refused(records) = &e { emit_records_to(records, json_output(&std::env::args().skip(1).collect::<Vec<_>>()), true); }
                eprintln!("{}: {e}", shown(&p));
                failed += 1;
            }
            Err(e) => { eprintln!("{}: {e}", shown(&p)); defect += 1; }
        }
    }
    if write {
        outln!("{added} claim{} added", if added == 1 { "" } else { "s" });
    }
    if defect > 0 {
        ExitCode::from(4)
    } else if failed > 0 || pending > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Whether the project file or the command's flags set a lint policy: the check is then the linted one, and without
/// either it is the unchanged default check.
fn lint_policy_applies(path: &Path, options: &fortis_types::api::WarningOptions) -> bool {
    if options.level_explicit || options.enable_explicit { return true; }
    let directory = if path.is_dir() { Some(path.to_path_buf()) } else { package_dir_of(path) };
    directory.as_deref().map_or(false, |dir| {
        fortis_names::resolve::PackageSet::load(dir, &fortis_names::project::search_dir(&dir))
            .map_or(true, |ps| ps.packages.iter().any(|(_, p)| p.lint.configured))
    })
}

/// The files of the program a program command builds from `path`: a standalone module, or every module the
/// package set loads without its test modules.
fn program_files(path: &Path) -> Vec<PathBuf> {
    let directory = if path.is_dir() { Some(path.to_path_buf()) } else { package_dir_of(path) };
    match directory {
        None => vec![path.to_path_buf()],
        Some(dir) => fortis_names::project::with_test_modules(false, || {
            fortis_names::resolve::PackageSet::load(&dir, &fortis_names::project::search_dir(&dir))
                .map(|ps| ps.packages.iter().flat_map(|(_, p)| p.modules.values().map(|m| m.file.clone())).collect())
                .unwrap_or_default()
        }),
    }
}

/// A program command types and builds the program without its test syntax (R13), but judges its imports as `check`
/// does, on the module with its tests in place: a test's use of an import counts (LR 4.3), and an import of a tests/
/// fixture that nothing uses is reported. `compute` gives the linted records; it runs once on the projection, whose
/// unused-import records are dropped, and once with the tests in place, from which only those records are kept,
/// for the program's own `files` (a tests/ module is no part of the program) (D-923). bin/fortis's
/// with_module_import_lints does the same.
fn with_module_import_lints(compute: impl Fn() -> Vec<Record>, files: impl FnOnce() -> Vec<PathBuf>) -> Vec<Record> {
    let recs = compute();
    if fortis_names::project::test_modules_enabled() {
        return recs;
    }
    let files = files();
    let want: std::collections::HashSet<PathBuf> = files.iter().filter_map(|f| canonical(&f).ok()).collect();
    let shown: std::collections::HashSet<String> = files.iter().map(|f| fortis_names::resolve::rel(f)).collect();
    let root = fortis_names::library::repo_root();
    let program_file = |r: &Record| {
        let rf = Path::new(&r.file);
        [rf.to_path_buf(), root.join(rf)].iter().any(|p| shown.contains(&fortis_names::resolve::rel(p))
            || canonical(&p).is_ok_and(|c| want.contains(&c)))
    };
    let full: Vec<Record> = fortis_names::project::with_test_modules(true, &compute).into_iter().filter(|r| r.code == "E-NAM-007" && program_file(r)).collect();
    let kept: Vec<Record> = recs.iter().filter(|r| r.code != "E-NAM-007").cloned().collect();
    if full.is_empty() && kept.len() == recs.len() {
        return recs;
    }
    let mut out = kept;
    out.extend(full);
    out.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    out
}

fn command_records(path: &Path, options: &fortis_types::api::WarningOptions) -> Vec<Record> {
    let package = path.is_dir() || package_dir_of(path).is_some();
    let linted = lint_policy_applies(path, options);
    let mut records = with_module_import_lints(|| linted_records(path, options, package, linted), || program_files(path));
    let mut extra = options.clone();
    if package && linted { extra.strict = false; extra.local = false; }
    records.extend(warning_records(path, &extra));
    if package {
        for record in &mut records {
            // Package checks already return repository-relative paths. Resolve only raw
            // absolute paths here; joining a shown path to the command's cwd changes it.
            if Path::new(&record.file).is_absolute() {
                record.file = fortis_names::resolve::rel(Path::new(&record.file));
            }
        }
    }
    records
}

fn linted_records(path: &Path, options: &fortis_types::api::WarningOptions, package: bool, linted: bool) -> Vec<Record> {
    if !linted {
        let mut recs = fortis_names::resolver::with_import_lints(options.strict, || if path.is_dir() {
            fortis_types::check::check_package_dir(path, &fortis_names::project::search_dir(&path))
        } else {
            check_file_in_context(&shown(&path))
        });
        if source_metadata(path).is_ok_and(|m| m.is_file()) {
            let selected = Some(fortis_names::project::absolute_path(path));
            let root = fortis_names::library::repo_root();
            recs.retain(|r| r.code != "E-NAM-007" || !records_for_file(std::slice::from_ref(r), &selected, &root).is_empty());
        }
        recs
    } else if path.is_dir() {
        fortis_types::check::check_package_dir_linted(path, &fortis_names::project::search_dir(&path), options)
    } else if package {
        check_file_in_context_options(&shown(&path), Some(options))
    } else {
        fortis_names::resolver::with_import_lints(options.strict, || check_file_in_context(&shown(&path)))
    }
}

/// A violation in the user's program (not in the core library, which the library run validates).
/// The identities of the functions an (elaborated) single-module source declares generic, from its parse: a function
/// with type parameters, and every method of a class, mixin or interface with type parameters or of its own
/// (Platform 11.2: a generic body never reloads compatibly, whether or not a type parameter survives in its IR).
fn declared_generic(src: &str) -> std::collections::BTreeSet<String> {
    use fortis_syntax::view::{C, N};
    let mut out = std::collections::BTreeSet::new();
    let parsed = match fortis_syntax::parse_module(src) {
        Ok(p) => p,
        Err(_) => return out,
    };
    let root = N::new(&parsed.root, &parsed.toks);
    let direct_token = |n: N, kind: fortis_syntax::lexer::Kind| -> Option<String> {
        n.kids().into_iter().find_map(|c| match c {
            C::T(t) if t.kind == kind => Some(t.text.clone()),
            _ => None,
        })
    };
    // a function's name and whether it declares type parameters of its own
    let function = |f: N| -> Option<(String, bool)> {
        let head = f.child_node("funcHead")?;
        let name = direct_token(head, fortis_syntax::lexer::Kind::Lower)?;
        Some((name, head.child_node("funcSignature").and_then(|sig| sig.child_node("typeParams")).is_some()))
    };
    for decl in root.child_nodes("declaration") {
        for node in decl.kids().into_iter().filter_map(|c| c.node()) {
            if node.name() == "funcDecl" {
                if let Some((name, true)) = function(node) {
                    out.insert(format!("main::function {name}"));
                }
            } else if node.name().ends_with("Decl") {
                let owner = match direct_token(node, fortis_syntax::lexer::Kind::Upper) {
                    Some(o) => o,
                    None => continue,
                };
                let generic = node.child_node("typeParams").is_some();
                for m in node.find_all("funcDecl") {
                    if let Some((name, own)) = function(m) {
                        if generic || own {
                            out.insert(format!("main::method {owner}.{name}"));
                        }
                    }
                }
            }
        }
    }
    out
}

fn user_violation(v: &fortis_validate::Violation) -> bool {
    user_name(&v.function)
}

/// Whether a violation's function or type name (`Violation::function`) is the program's own: `user_violation`'s test,
/// which `fortis_validate::validate_selected` applies before validating (D-2262).
fn user_name(name: &str) -> bool {
    let f = name.strip_prefix("type ").unwrap_or(name);
    fortis_mir::model::is_user_module(f.split("::").next().unwrap_or(""))
}

fn main() -> ExitCode {
    // every command runs on a thread of the same stack on every host, not on the platform's main thread (D-2192)
    std::thread::Builder::new()
        .name("fortisc".into())
        .stack_size(fortis_types::CHECK_STACK)
        .spawn(|| {
            let args: Vec<String> = std::env::args().skip(1).collect();
            // a toolchain option is read before `--` only: what follows is the program's, `--tests` included (D-924)
            let options = &args[..args.iter().position(|a| a == "--").unwrap_or(args.len())];
            let include = !matches!(args.first().map(String::as_str), Some("build" | "run" | "vm" | "native" | "openapi")) || options.iter().any(|a| a == "--tests");
            fortis_names::project::with_test_modules(include, command_main)
        })
        .expect("start the command's thread")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

fn command_main() -> ExitCode {
    // invoked by rustc as the linker of `fortisc build`: time the link (build::link_shim)
    if let Some(code) = build::link_shim() {
        // link.exe's status is its error's number (LNK1104 is 1104): never cut to a byte that reads as success (D-2223)
        return ExitCode::from(deadline::exit_byte(Some(code)));
    }
    // invoked by cargo as the rustc wrapper of `fortisc native`: the program's compilation is planned, not run (D-2265)
    if let Some(code) = native_prod::rustc_shim() {
        return ExitCode::from(deadline::exit_byte(Some(code)));
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // everything after `--` is the program's own arguments, never an input file or an option (D-910)
    let program_args: Vec<String> = match args.iter().position(|a| a == "--") {
        Some(i) => { let rest = args.split_off(i); rest.into_iter().skip(1).collect() }
        None => Vec::new(),
    };
    if args == ["--version"] {
        outln!("fortisc {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    // NAME is a name and never a path: it is judged as it was written, before any operand below is made one; `new`
    // answers its own --help
    if args.first().is_some_and(|command| command == "new") {
        return new::main(&args[1..]);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        outln!("fortisc new NAME [--cli|--web|--data|--app]   a new folder NAME with a package to start from: what `fortis new` runs (`fortisc new --help`)");
        outln!("fortisc new [PATH] --upgrade --data|--app     grow the package here, or at PATH, that --cli or --data started into that starter");
        outln!("fortisc check|test|run|build FILE|DIR [--lint-level baseline|strict] [--lint no-local-mutation]");
        outln!("                                              a package's modules are checked on up to eight threads, at most the");
        outln!("                                              cores this process may use and FORTIS_JOBS (1: one after another),");
        outln!("                                              with the records, order and exit status of one thread");
        outln!("fortisc check --format json --short FILE|DIR   each record in its short form: the fields at the defaults its schema publishes");
        outln!("                                              (reference/schemas/diagnostic.schema.json) left out; fill them back for the record");
        outln!("fortisc vm FILE|DIR [--stdout] [-- ARGS...]   run main on the development VM; --stdout prints the console output verbatim, ARGS are the program's arguments");
        outln!("fortisc vm --program FILE|DIR [-- ARGS...]    only the program's console output on stdout and its records on stderr (`fortis run --vm`)");
        outln!("fortisc native FILE|DIR                       build and run through the native backend");
        outln!("fortisc test --mutants FILE|DIR [--mutants-min N] [--mutants-limit N]   mutation testing: change the program code one operator, constant or call statement at a time (reference/mutants.json), check and test each mutant, and report the ones no test kills; --mutants-min exits 1 below N% killed, --mutants-limit samples N");
        outln!("fortisc test|native --tests ... --update-snapshots   write each snapshot assertion's value to its file and pass it");
        outln!("fortisc test|native --tests ... --env NAME   pass the variable NAME to every test's Environment, as a secret (repeatable)");
        outln!("fortisc effects FILE|DIR... [--format json|text]");
        outln!("                                              one row per function and method: its inferred effects, its written claims and");
        outln!("                                              the claims that would also hold (\"could be\"); JSON gives one record per row");
        outln!("fortisc migrate [DIR] [--check] [--backends interpreter,vm,native]   move a package to the next edition (LR 4.8): check and test it (on the VM unless --backends names others), apply fmt's migrations and the `edition:` line, check and test again, and write only if both runs pass and agree; --check lists the edits and exits 1 if there are any");
        outln!("fortisc fmt --claims[=all] [--check|--write] PATH...");
        outln!("                                              add `pure` and `noalloc` where `effects` says they would hold, and nothing else:");
        outln!("                                              non-exported functions and methods unless --claims=all, never an implementation");
        outln!("                                              of an interface or mixin member; --check lists them and exits 1");
        outln!("fortisc diff OLD NEW [--explain]              the guarantee records of a change between two files or two packages");
        outln!("fortisc review OLD NEW | BASE [--explain] [--records FILE]   the review view of a change: guarantees, then lines");
        outln!("fortisc view --review PATH | --spec ID [DIR] | --why FILE:LINE   markers, spec items and links (v0.9)");
        outln!("fortisc openapi DIR|FILE.ft [--application NAME] [--out FILE | --check FILE]");
        outln!("                                              the OpenAPI 3.1.1 document of the program's application head, after the check;");
        outln!("                                              --check FILE exits 1 when FILE is not exactly that document");
        outln!("fortisc view --card NAME [PATH] [--json] [--explain]   a declaration's summary card: authority, effects, failures, cost (P15)");
        outln!("fortisc doc --model [DIR|FILE] [--private] [--lint-level baseline|strict]   the documentation model `fortis doc` renders, as JSON lines (P16)");
        outln!("fortisc agents [DIR] [--application NAME] [--section NAME | --check | --write]   the generated part of DIR/AGENTS.md, a briefing for AI agents: print it, one section, compare the file's, or write it (X-1416)");
        outln!("fortisc trace [DIR] [FEATURE...]              feature tracing: each spec item, what implements and verifies it, and the E-TRC records");
        outln!("fortisc lsp                                   the language server over standard input and output: diagnostics, quick fixes,");
        outln!("                                              formatting and the outline (v0.9)");
        outln!("fortisc mcp [DIR]                             the read-only MCP subset over standard input and output: check, view and");
        outln!("                                              explain for the package directory DIR (v0.9)");
        outln!("project.yaml supplies package lint settings; explicit flags override the corresponding setting for this run.");
        outln!("Records are JSON lines off a terminal and text on one; --format json|text chooses. A JSON line is compact, no space");
        outln!("after `,` and `:`: read it as JSON, never match its text.");
        return ExitCode::SUCCESS;
    }
    let json = args.iter().any(|a| a == "--json");
    // `check --short` (X-1374): only `check` takes it
    SHORT.store(args.first().is_some_and(|c| c == "check") && args.iter().any(|a| a == "--short"), std::sync::atomic::Ordering::Relaxed);
    // flags that take a value: their value is not a file
    let valued = ["--corrupt", "--runs", "--query", "--symbol", "--search", "--api-baseline", "--lint-level", "--lint", "--format", "--test", "--case", "--seed", "--cases", "--budget", "--corpus", "--replay", "--shrink-budget", "--target", "--out", "--script", "--events", "--metrics", "--frames", "--coverage-min", "--coverage-out", "--mutants-min", "--mutants-limit", "--spec", "--why", "--env", "--card"];
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    // `test --env NAME` (and `native --tests --env NAME`), repeatable (LR 14; P-Q4, X-1407): the variables every test's Environment reads, passed to the
    // VM's tests and to a native test program through FORTIS_TEST_ENV; without it a test's Environment reads none, so
    // a variable of that name in the caller's environment is taken away first
    if args.first().is_some_and(|c| c == "test" || c == "native" && args.iter().any(|a| a == "--tests")) {
        let names: Vec<&String> = args.windows(2).filter(|w| w[0] == "--env").map(|w| &w[1]).collect();
        if let Some(bad) = names.iter().find(|n| !fortis_runtime::test_capabilities::env_name(n)) {
            eprintln!("fortisc test: --env takes a variable's name (ASCII letters, digits and `_`, not starting with a digit), not `{bad}`");
            return ExitCode::from(2);
        }
        if args.last().is_some_and(|a| a == "--env") {
            eprintln!("fortisc test: --env takes a variable's name");
            return ExitCode::from(2);
        }
        let joined: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
        if joined.is_empty() {
            std::env::remove_var(fortis_runtime::test_capabilities::TEST_ENV);
        } else {
            std::env::set_var(fortis_runtime::test_capabilities::TEST_ENV, joined.join(","));
        }
    }
    let as_json = json_output(&args);
    // `openapi` (X-1409) reads its own operands: `--check` takes a file there
    if args.first().map(String::as_str) == Some("openapi") {
        return openapi_cmd::main(&args[1..], as_json);
    }
    let files: Vec<&String> = args.iter().enumerate().skip(1).filter(|(i, a)| !a.starts_with("--") && !valued.contains(&args[i - 1].as_str())).map(|(_, a)| a).collect();
    if matches!(args.first().map(String::as_str), Some("check" | "run" | "vm" | "test" | "build" | "native" | "view" | "fmt" | "lock" | "effects" | "parse" | "mir" | "ir" | "syntax" | "elaborate" | "decls" | "cfg" | "summaries" | "validate" | "dev")) {
        for file in &files {
            if let Some(record) = path_refusal(Path::new(file)).or_else(|| source_refusal(Path::new(file))) {
                emit_records_to(&[record], as_json, analysis_command(&args));
                return ExitCode::FAILURE;
            }
        }
        if let Some(search) = flag("--search") {
            if let Some(record) = path_refusal(Path::new(&search)) {
                emit_records(&[record], as_json);
                return ExitCode::FAILURE;
            }
        }
    }
    // the operands are named once, here, for every command: a package directory's dependencies are found in the
    // directory that holds it (4.1), which `.`, `..` or a path ending in either does not name by its lexical parent
    // (D-2030, X-1275). The refusals above have judged the spelling (D-1484).
    let args = normal_operands(&args, &valued);
    let files: Vec<&String> = args.iter().enumerate().skip(1).filter(|(i, a)| !a.starts_with("--") && !valued.contains(&args[i - 1].as_str())).map(|(_, a)| a).collect();
    // an input that does not exist is an invalid invocation (Programme 9.2: exit status 2), never an empty program
    // that checks clean or builds a binary that does nothing (D-54)
    let file_commands = ["check", "build", "test", "run", "vm", "native", "mir", "ir", "decls", "cfg", "parse", "syntax", "elaborate", "summaries", "validate", "fmt", "effects"];
    if let Some(cmd) = args.first().filter(|c| file_commands.contains(&c.as_str())) {
        if let Some(missing) = files.iter().find(|f| source_metadata(Path::new(f.as_str())).is_err()) {
            eprintln!("fortisc {cmd}: {missing}: no such file or directory");
            return ExitCode::from(2);
        }
    }
    // a command that reads text, not a build, is not stopped by a lockfile's pins (LR 4.2; X-1297, D-2039)
    if analysis_command(&args) || matches!(args.first().map(String::as_str), Some("effects" | "fmt")) {
        fortis_names::lock::read_text_only();
    }
    // mutation testing (R29): each mutant is checked and tested by this command on a copy of the target
    if args.first().map(String::as_str) == Some("test") && fortis_vm::mutants::wanted(&args) {
        return mutants::main(&args[1..], as_json);
    }
    // Apply lint policy before execution/lowering, including standalone flag overrides.
    if matches!(args.first().map(String::as_str), Some("test" | "run" | "vm" | "native" | "build")) {
        let options = match fortis_types::api::WarningOptions::parse(&args[1..]) {
            Ok((o, _)) => o,
            Err(e) => { eprintln!("fortisc: {e}"); return ExitCode::from(2); }
        };
        fortis_types::api::set_run_options(&options);
        for file in &files {
            let path = Path::new(file);
            let configured = lint_policy_applies(path, &options);
            if !configured { continue; }
            let records = command_records(path, &options);
            // where the command's records go (docs/agent/records.md): a program command's on standard error, so standard
            // output stays the program's (D-906); `test`'s and `build`'s on standard output, beside their other records,
            // a manifest's refusal included (D-1878)
            emit_records_to(&records, as_json, matches!(args.first().map(String::as_str), Some("run" | "vm" | "native")));
            if records.iter().any(|r| r.severity == "error") {
                // the line `fortis test` and `fortis run` write after a refusal's records (X-1296; D-1965); a manifest
                // that does not load is its own record alone
                let root = run_unit(file).root;
                let loads = !root.is_dir() || fortis_names::resolve::PackageSet::load(&root, &fortis_names::project::search_dir(&root)).is_ok();
                if loads && (args[0] == "test" || args.iter().any(|a| a == "--program")) {
                    eprintln!("{}: {}", shown(&root), findings_not_run(records.len()));
                }
                return ExitCode::FAILURE;
            }
        }
    }
    match args.first().map(|s| s.as_str()) {
        Some("migrate") => migrate_cmd::main(&args[1..], as_json, path_refusal),
        Some("check") => {
            let mut bad = false;
            let options = match fortis_types::api::WarningOptions::parse(&args[1..]) {
                Ok((options, _)) => options,
                Err(error) => { eprintln!("fortisc check: {error}"); return ExitCode::from(2); }
            };
            if let Some(missing) = options.baseline.as_ref().filter(|p| !Path::new(p).exists()) {
                eprintln!("fortisc check: {missing}: no such file or directory"); return ExitCode::from(2);
            }
            if files.is_empty() { eprintln!("fortisc check: a source file or package is required"); return ExitCode::from(2); }
            let target = flag("--target");
            let judged = per_target(&files, |f| {
                let p = Path::new(f);
                let mut recs = command_records(p, &options);
                with_di_records(&mut recs, p);
                // `--target T`: the modules the target's feature set lacks (PLAT-01-03)
                if let Some(t) = &target {
                    recs.extend(target_records(p, t));
                }
                recs
            });
            for (f, recs) in files.into_iter().zip(judged) {
                // each target's records are those of checking it alone: a dependency's warning given for an earlier
                // target in this run is given again for this one (D-898)
                EMITTED_WARNINGS.with(|seen| seen.borrow_mut().clear());
                if json {
                    outln!("=== {f}");
                }
                emit_records(&recs, json || as_json);
                bad |= recs.iter().any(|r| r.severity == "error");
            }
            if bad {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("build") => run_build(&files, &flag, as_json, args.iter().any(|a| a == "--emit-only")),
        // `effects TARGET...` (R30): one row per function and method, with its inferred effects, its written claims
        // and the claims that would also hold; exit status 1 when a target is rejected (its records are shown)
        Some("effects") => {
            if files.is_empty() { eprintln!("fortisc effects: a source file or package is required"); return ExitCode::from(2); }
            let mut bad = false;
            let mut rows = Vec::new();
            for f in &files {
                let (got, errors) = effect_rows(Path::new(f.as_str()));
                emit_records(&errors, as_json);
                bad |= !errors.is_empty();
                rows.extend(got);
            }
            if as_json {
                for r in &rows { outln!("{}", r.json().to_record_line()); }
            } else {
                let text = fortis_types::effect_report::text(&rows);
                if !text.is_empty() { outln!("{}", text.trim_end_matches('\n')); }
            }
            if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        // `daemon DIR`: the incremental daemon over a package (SP-12), JSON lines on standard input and output
        Some("daemon") => {
            // the daemon is its own executable beside this one, so that only it runs on the counting allocator (X-141)
            let Some(dir) = files.first() else {
                eprintln!("usage: fortisc daemon DIR");
                return ExitCode::FAILURE;
            };
            let daemon = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(build::executable_name("fortisd"))));
            match daemon {
                Some(d) if d.exists() => {
                    #[cfg(unix)]
                    {
                    use std::os::unix::process::CommandExt;
                    let e = std::process::Command::new(&d).arg(dir.as_str()).exec();
                    eprintln!("daemon: cannot run {}: {e}", shown(&d));
                    ExitCode::FAILURE
                    }
                    #[cfg(not(unix))]
                    {
                        match std::process::Command::new(&d).arg(dir.as_str()).status() {
                            // a crashed daemon's 32-bit status is a failure, never clamped to 0 (D-2223)
                            Ok(status) => ExitCode::from(deadline::exit_byte(status.code())),
                            Err(e) => { eprintln!("daemon: cannot run {}: {e}", shown(&d)); ExitCode::FAILURE }
                        }
                    }
                }
                _ => {
                    eprintln!("daemon: fortisd is not installed beside fortisc");
                    ExitCode::FAILURE
                }
            }
        }
        // v0.9's commands (R3, R5, R9, R10, R11), each in its own file until its stream builds it
        Some("diff") => diff::main(&args[1..]),
        Some("doc") => doc::main(&args[1..]),
        Some("agents") => agents_cmd::main(&args[1..], as_json),
        Some("review") => review::main(&args[1..]),
        Some("trace") => trace::main(&args[1..]),
        Some("lsp") => lsp::main(&args[1..]),
        Some("mcp") => mcp::main(&args[1..]),
        // `sections FILE`: each ELF section's SHA-256, for comparing two builds section by section (PROG-NFR-22)
        Some("sections") => {
            for f in &files {
                let bytes = std::fs::read(f.as_str()).unwrap_or_default();
                let d = build::elf_section_digests(&bytes);
                outln!("{}", fortis_diag::Json::Obj(d.into_iter().map(|(k, v)| (k, fortis_diag::Json::str(&v))).collect()).to_line());
            }
            ExitCode::SUCCESS
        }
        Some("test") => {
            let coverage_options = match fortis_vm::coverage::Options::parse(&args) {
                Ok(o) => o, Err(e) => { eprintln!("fortis test: {e}"); return 2.into(); }
            };
            let root = fortis_names::library::repo_root();
            // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
            let (lib, core) = fortis_mir::cache::library(&root);
            let mut bad = false;
            // coverage is reported only for a run that happened: a check failure leaves nothing to count (D-894)
            let mut ran = false;
            let coverage_total = coverage_options.enabled.then(fortis_vm::coverage::Coverage::default);
            let several = files.len() > 1;
            for f in files {
                let p = Path::new(f);
                // a file that is a module of a package (D-54): the enclosing package is loaded, checked and built,
                // and this module's tests run with its imports resolved, as testing the package directory does
                let module = if p.is_dir() { None } else { enclosing_package(p) };
                let pkg_dir = module.as_ref().map(|(d, _)| d.as_path()).or_else(|| p.is_dir().then_some(p));
                // the check comes first, with exactly the records `check` gives (PROG-DIA-07): a target without a lint
                // policy gets `check`'s unused-import lint too (LR 4.3); one with a policy wrote its linted records above
                let warning_options = fortis_types::api::WarningOptions::parse(&args[1..]).map(|(o, _)| o).unwrap_or_default();
                let linted = lint_policy_applies(p, &warning_options);
                let checked = || match pkg_dir {
                    Some(d) => fortis_types::check::check_package_dir(d, &fortis_names::project::search_dir(&d)),
                    None => check_file(f),
                };
                let mut recs = if linted { checked() } else { fortis_names::resolver::with_import_lints(warning_options.strict, checked) };
                if !linted && pkg_dir.is_none() {
                    // as `check` of one file: the unused imports of that file only
                    let selected = Some(fortis_names::project::absolute_path(p));
                    let root = fortis_names::library::repo_root();
                    recs.retain(|r| r.code != "E-NAM-007" || !records_for_file(std::slice::from_ref(r), &selected, &root).is_empty());
                }
                with_di_records(&mut recs, pkg_dir.unwrap_or(p));
                emit_records(&recs, as_json);
                // what `fortis test` writes after a refusal's records, naming a module's package by its directory (D-1965)
                let named = shown(pkg_dir.unwrap_or(p));
                if recs.iter().any(|r| r.severity == "error") {
                    eprintln!("{named}: {}", findings_not_run(recs.len()));
                    bad = true;
                    continue;
                }
                let plan = plan_records(pkg_dir.unwrap_or(p));
                if !plan.is_empty() {
                    emit_records(&plan, as_json);
                    eprintln!("{named}: {PLAN_NOT_RUN}");
                    bad = true;
                    continue;
                }
                // a file that checked is a module: statements alone are E-SYN-000 above (D-1731)
                let src = if p.is_dir() { String::new() } else { read_module(f) };
                // a package is run module by module (src, then tests, by name), as `fortis test DIR` does, so the
                // summary has the same per-module lines and one total on both runners (D-911)
                let targets: Vec<(Option<String>, Result<fortis_mir::model::Program, (Vec<fortis_diag::Record>, Vec<fortis_mir::build::BuildError>)>)> = match (&module, p.is_dir()) {
                    (Some((d, m)), _) => vec![(Some(m.clone()), build_package_module_target(d, m, &lib).and_then(|b| with_files(b, d)))],
                    (None, true) => {
                        let mut names = package_module_names(p);
                        names.sort();
                        let mut kept = Vec::new();
                        names.into_iter().map(|m| { let built = build_package_module_target(p, &m, &lib).and_then(|b| with_files_once(b, p, &mut kept)); (Some(m), built) }).collect()
                    }
                    (None, false) => vec![(None, build_target(f, &src, &lib).and_then(|b| with_files(b, p)))],
                };
                let (mut passed, mut failed) = (0usize, 0usize);
                // a `files:` folder that cannot be served stops every module of the package alike: said once (X-1366)
                if let Some(Err((recs, _))) = targets.first().map(|t| &t.1).filter(|b| matches!(b, Err((recs, _)) if recs.iter().any(|r| r.code == "E-APP-001"))) {
                    emit_records(recs, as_json);
                    eprintln!("{named}: {}", findings_not_run(recs.len()));
                    bad = true;
                    continue;
                }
                for (label, built) in targets {
                let prog = match built {
                    Ok(prog) => fortis_mir::link(prog, &core),
                    Err((recs, errs)) => {
                        emit_records(&recs, as_json);
                        for e in errs {
                            eprintln!("{f}:{}: not built: {}", e.line, e.message);
                        }
                        bad = true;
                        continue;
                    }
                };
                if let Some(v) = fortis_validate::validate_selected(&prog, &user_name).into_iter().next() {
                    eprintln!("{f}: the typed IR is invalid ({} {}:{} {}): a compiler defect", v.check, v.function, v.line, v.message);
                    bad = true;
                    continue;
                }
                // records name files as `fortis test` names them: relative, never absolute (D-302)
                let (report_file, decl_pairs) = report_files(f);
                let mut decl_files = std::collections::HashMap::<String, String>::new();
                for (name, path) in decl_pairs {
                    decl_files.entry(name).or_insert(path);
                }
                let protocol = match fortis_runtime::testing::Options::parse(&args, format!("fortis test {}", fortis_runtime::testing::shell_quote(f)), "vm") {
                    Ok(o) => o,
                    Err(e) => { eprintln!("fortis test: {e}"); return 2.into(); }
                };
                let mut opts = fortis_vm::testing::Options::from_protocol(protocol, decl_files);
                // a package module's snapshots are in the package's tests/snapshots/, a single file's beside it (X-860)
                opts.snapshots = Some(match (&label, pkg_dir) {
                    (Some(m), Some(d)) => fortis_runtime::snapshot::Store::for_package(d, m, false),
                    _ => fortis_runtime::snapshot::Store::for_file(p, false),
                });
                if coverage_options.enabled || opts.fuzz.is_some() {
                    match test_coverage(f, &prog) {
                        Ok(c) => opts.test_coverage = Some(c),
                        Err(e) => { eprintln!("fortis test: {e}"); return 2.into(); }
                    }
                }
                let out = fortis_vm::testing::run(&prog, &report_file, &opts);
                ran = true;
                // a test's records are runtime records, on standard error; the summary alone is the command's
                // output, on standard output, as `fortis test` writes them (LR 4.6, 14)
                for (i, r) in out.records.iter().enumerate() {
                    if as_json {
                        // as every runtime record's JSON is written, the interpreter's bytes (X-1295)
                        eprintln!("{}", fortis_runtime::records::json_line(r));
                    } else {
                        eprintln!("{}", coloured(render_runtime(r, out.payload_orders.get(&i)), true));
                    }
                }
                passed += out.passed;
                failed += out.failed;
                if let (Some(total), Some(c)) = (&coverage_total, &opts.test_coverage) { total.merge(c); }
                if !as_json && pkg_dir.is_some() && out.passed + out.failed > 0 {
                    if let Some(l) = &label { outln!("{}: {} passed, {} failed", l, out.passed, out.failed); }
                }
                }
                fortis_runtime::testing::steps::report();
                let summary = fortis_diag::Json::obj([("kind", fortis_diag::Json::str("test-summary")), ("passed", fortis_diag::Json::Int(passed as i64)), ("failed", fortis_diag::Json::Int(failed as i64)), ("rule", fortis_diag::Json::str("PROG-TST-01"))]);
                if as_json {
                    outln!("{}", fortis_runtime::records::json_line(&summary));
                } else if several {
                    // several targets: each total names its target, as `fortis test` names it (D-925)
                    outln!("{f}: {} passed, {} failed", passed, failed);
                } else {
                    outln!("{} passed, {} failed", passed, failed);
                }
                bad |= failed > 0;
            }
            if let Some(c) = coverage_total.as_ref().filter(|_| ran) {
                let records = c.records();
                for r in &records { if as_json {outln!("{}",fortis_runtime::records::json_line(r));} else {outln!("{}",fortis_vm::coverage::render(r));} }
                if let Some(path) = &coverage_options.output {
                    if let Err(e) = std::fs::write(path,c.lcov()) { eprintln!("fortis test: cannot write coverage: {e}"); return 2.into(); }
                }
                let total = records.last().unwrap().get("lines").unwrap();
                bad |= coverage_options.below(total.get("hit").unwrap().as_i64().unwrap() as u64,total.get("total").unwrap().as_i64().unwrap() as u64);
            }
            if bad {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("syntax") => {
            for f in files {
                let src = read_source_or_exit(Path::new(f));
                let o = fortis_syntax::check::judge(f, &src);
                match &o.code {
                    None => println!("{f}\tok\t{}", o.form),
                    Some(c) => println!("{f}\t{c}\t{}:{}\t{}", o.line, o.col, o.form),
                }
                for r in &o.records {
                    let errs = r.validate();
                    if !errs.is_empty() {
                        println!("{f}\tINVALID-RECORD\t{}", errs.join("; "));
                    }
                }
            }
            ExitCode::SUCCESS
        }
        // the analysis commands read each target as `check` does (`reading`; X-1226, X-1297): a target it refuses gives
        // `check`'s records on standard error, nothing on standard output, and exit status 1
        Some("summaries") => {
            let mut bad = false;
            for f in files {
                // a refused reading writes its records to standard error and nothing to standard output (D-2040)
                match reading(Path::new(f)) {
                    Err(records) => { emit_records_to(&records, as_json, true); bad = true; }
                    Ok(None) => println!("=== {f}"),
                    Ok(Some(p)) => {
                        println!("=== {f}");
                        let (_, text) = fortis_types::check::check_parsed_with(&p, f, |ty| fortis_types::effects::summaries_text(&ty.summaries));
                        print!("{text}");
                    }
                }
            }
            if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Some("mir-library") => {
            let root = fortis_names::library::repo_root();
            let lib = fortis_mir::build::LibIndex::load(&root);
            for m in fortis_mir::build::LIBRARY_MODULES {
                match fortis_mir::build_library_module(&root, m, &lib) {
                    Ok(p) => println!("fortis.{m}: {} functions, {} types", p.functions.len(), p.types.len()),
                    Err((recs, errs)) => {
                        println!("fortis.{m}: not built");
                        for r in recs.iter().take(8) {
                            println!("  checker: {} {}:{} {}", r.code, r.line, r.column, r.message);
                        }
                        for e in errs.iter().take(8) {
                            println!("  unbuilt: line {}: {}", e.line, e.message);
                        }
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Some("validate") => {
            // the IR validator (DEL-45) over each program's typed IR, linked with the library
            let root = fortis_names::library::repo_root();
            // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
            let (lib, core) = fortis_mir::cache::library(&root);
            if args.iter().any(|a| a == "--coverage") {
                println!("{}", coverage(&root, &lib, &core).to_line());
                return ExitCode::SUCCESS;
            }
            // `--roundtrip`: each program's JSON form parses back to the same program
            // `--runs N`: the validator's report is identical over N runs (DEL-45 criterion 2)
            let runs: usize = args.iter().position(|a| a == "--runs").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(1);
            if args.iter().any(|a| a == "--roundtrip") || runs > 1 {
                let mut bad = 0;
                let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
                for f in &files {
                    let src = read_module(f);
                    let p = match build_target(f, &src, &lib) {
                        Ok(p) => fortis_mir::link(p, &core),
                        Err(_) => continue,
                    };
                    if args.iter().any(|a| a == "--roundtrip") {
                        let text = fortis_mir::json::program(&p).to_line();
                        match fortis_mir::json::parse_program(&text) {
                            Ok(q) if q == p => {}
                            Ok(_) => {
                                bad += 1;
                                println!("roundtrip differs: {f}");
                            }
                            Err(e) => {
                                bad += 1;
                                println!("roundtrip fails: {f}: {e}");
                            }
                        }
                    }
                    let mut first: Option<String> = None;
                    // the core library's functions and types are validated once per program, the program's own on
                    // every run; the report is `validate`'s, both merged (D-2262)
                    let library = fortis_validate::validate_selected(&p, &|name| !user_name(name));
                    for _ in 0..runs {
                        let report = format!("{:?}", fortis_validate::merged(library.clone(), fortis_validate::validate_selected(&p, &user_name)));
                        match &first {
                            None => first = Some(report),
                            Some(r) if *r != report => {
                                bad += 1;
                                println!("nondeterministic: {f}");
                            }
                            _ => {}
                        }
                    }
                    for b in first.unwrap_or_default().bytes() {
                        digest = (digest ^ b as u64).wrapping_mul(0x0100_0000_01b3);
                    }
                }
                println!("programs: {}; problems: {bad}; report digest: {digest:016x}", files.len());
                return if bad == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) };
            }
            let mut bad = false;
            for f in files {
                let src = read_module(f);
                println!("=== {f}");
                match build_target(f, &src, &lib) {
                    Ok(p) => {
                        let p = fortis_mir::link(p, &core);
                        let lib_only = args.iter().any(|a| a == "--library");
                        for v in if lib_only { fortis_validate::validate(&p) } else { fortis_validate::validate_selected(&p, &user_name) } {
                            bad = true;
                            println!("violation: {} {}:{} {}", v.check, v.function, v.line, v.message);
                        }
                    }
                    Err((recs, errs)) => {
                        let first = recs.first().map(|r| format!("refused:{}", r.code)).or_else(|| errs.first().map(|e| format!("unbuilt:line {}: {}", e.line, e.message))).unwrap_or_default();
                        println!("skipped: {first}");
                    }
                }
            }
            if bad {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("native") => {
            // coverage is measured by `fortis test` and `fortisc test` (Programme 8.1), never by native code: an option
            // asking for it is refused, naming them, rather than ignored with a passing exit (D-872). The program's own
            // arguments, after `--`, are not options of this command.
            if let Some(o) = args.iter().find(|a| matches!(a.as_str(), "--coverage" | "--coverage-min" | "--coverage-out")) {
                eprintln!("fortisc native: {o}: native code does not measure coverage; measure it with fortis test or fortisc test");
                return ExitCode::from(2);
            }
            // lower each program to a safe Rust crate (DEL-36), build it offline and run it
            let root = fortis_names::library::repo_root();
            // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
            let (lib, core) = fortis_mir::cache::library(&root);
            let out_dir = root.join("build").join("native-prod");
            let _ = std::fs::create_dir_all(&out_dir);
            let keep = args.iter().any(|a| a == "--emit-only");
            // a toolchain or backend failure ends non-zero, and so does a checker's refusal, as `vm` and `test` end
            // (D-985): a CI step `fortisc native FILE --tests` must not pass when no test ran. The program's own
            // run (its failure, a defect, a dynamic error) is what the harnesses read on the observed line and is
            // not a failure of this command (D-55)
            let mut bad = false;
            // each program's run ends by its deadline, when the harness gives one (D-1832)
            let run_deadline = deadline::from_env();
            for f in files {
                let src = read_module(f);
                println!("=== {f}");
                // `--tests` runs tests. A source comment does not (D-326): `// tests: run` is a harness marker, and
                // the harness passes the flag. A file under a package's src/ is that package (D-327). Under
                // `--tests`, that file still runs only its own module's tests (D-54).
                let tests = args.iter().any(|a| a == "--tests");
                let unit = run_unit(f);
                let module = if tests { unit.module.clone() } else { None };
                let check_at = unit.root.as_path();
                if let Some(r) = di_records(check_at).first().or(plan_records(check_at).first()) {
                    println!("observed: refused:{}", r.code);
                    bad = true;
                    continue;
                }
                // the lockfile's warnings, on standard error before the program runs, as `fortis run` gives them (X-1337)
                emit_records_to(&lock_warnings(check_at), as_json, true);
                let build_at = if check_at.is_dir() { shown(&check_at) } else { f.to_string() };
                let built = if let Some(m) = &module {
                    build_package_module_target(&unit.root, m, &lib)
                } else {
                    build_target(&build_at, if check_at.is_dir() { "" } else { src.as_str() }, &lib)
                };
                let p = match built.and_then(|b| with_files(b, check_at)) {
                    Ok(p) => fortis_mir::link(p, &core),
                    Err((recs, errs)) => {
                        emit_records_to(&recs, as_json, true);
                        let first = recs.first().map(|r| format!("refused:{}", r.code)).or_else(|| errs.first().map(|e| format!("unbuilt:line {}: {}", e.line, e.message))).unwrap_or_default();
                        println!("observed: {first}");
                        bad = true;
                        continue;
                    }
                };
                let violations: Vec<fortis_validate::Violation> = fortis_validate::validate_selected(&p, &user_name);
                if let Some(v) = violations.first() {
                    println!("observed: refused-ir:{} {}:{} {}", v.check, v.function, v.line, v.message);
                    bad = true;
                    continue;
                }
                let stem = program_stem(std::path::Path::new(f));
                // the allocator probe build (FORTIS_ALLOC_PROBE=1, SP-04-async) is a separate crate
                let probe = std::env::var_os("FORTIS_ALLOC_PROBE").map_or(false, |v| v == "1");
                let crate_name = format!("fx_{}{}", stem.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect::<String>(), if probe { "_probe" } else { "" });
                let (report_file, decl_files) = report_files(f);
                // the generated Cargo.toml names the runtime in a TOML string, where `\` begins an escape: written with
                // `/`, which cargo reads on every host (D-2207)
                let runtime = fortis_diag::paths::shown(root.join("compiler").join("crates").join("fortis-native"));
                let opts = fortis_lower::Options { runtime, crate_name: crate_name.clone(), file: report_file, decl_files, tests };
                let mut lowered = match fortis_lower::lower(&p, &opts) {
                    Ok(l) => fortis_lower::with_service_version(l, package_version(check_at).as_deref()),
                    Err(es) => {
                        let e = &es[0];
                        println!("observed: unlowered:{}:{} {} ({} problems)", e.function, e.line, e.message, es.len());
                        bad = true;
                        continue;
                    }
                };
                emit_records_to(&scheduled_records(f, &opts, &lowered), false, true);
                // a program that imports `fortis.http` builds against the runtime with the vendored HTTP stack
                // (X-898); Cargo, run in the crate's directory under this repository, takes it from compiler/vendor
                lowered.cargo_toml = fortis_lower::cargo_manifest(&opts, &native_features(check_at, tests));
                let dir = out_dir.join(&crate_name);
                // one build of this crate at a time, until its program has run (D-2265)
                let _held = match native_prod::lock_crate(&dir) {
                    Ok(l) => l,
                    Err(e) => {
                        println!("observed: build-error:{e}");
                        bad = true;
                        continue;
                    }
                };
                let _ = std::fs::create_dir_all(dir.join("src"));
                // unchanged files are not rewritten, so cargo's fingerprint finds nothing to rebuild
                write_if_changed(&dir.join("Cargo.toml"), &lowered.cargo_toml);
                write_if_changed(&dir.join("src").join("main.rs"), &lowered.main_rs);
                if let Err(e) = write_files(&dir, &lowered) {
                    println!("observed: build-error:{e}");
                    bad = true;
                    continue;
                }
                println!(
                    "audit: clones {} (unattributed 0), refcounts {}, boxed closures {}, boxed closure results {}, explicit dynamic closures {}",
                    lowered.audit.clones.len(),
                    lowered.audit.refcounts.len(),
                    lowered.audit.boxed_closures,
                    lowered.audit.boxed_results,
                    lowered.audit.dynamic_closures
                );
                if keep {
                    println!("observed: emitted {}", shown(&dir));
                    continue;
                }
                // cargo checks the runtime and plans the program's compilation, which runs outside its lock on the
                // target directory (D-2265); a failure is cargo's own, its color and progress off (native_prod::legacy)
                let build = native_prod::build(&dir, &out_dir.join("target"), &crate_name);
                match build {
                    Ok(o) if o.status.success() => {
                        // evidence states (Delivery Programme, evidence states): rustc's acceptance of the generated
                        // crate re-checks its loans and types; it is evidence about the generated code, never a
                        // proof about the source program, so it is recorded as `generated_checked`
                        let evidence = format!(
                            "{{\n  \"program\": {:?},\n  \"ir_validator\": \"validated\",\n  \"rustc\": \"generated_checked\",\n  \"unsafe_code\": \"forbidden\",\n  \"clones\": {},\n  \"unattributed_clones\": 0,\n  \"refcounts\": {},\n  \"boxed_closures\": {},\n  \"boxed_closure_results\": {},\n  \"explicit_dynamic_closures\": {}\n}}\n",
                            f,
                            lowered.audit.clones.len(),
                            lowered.audit.refcounts.len(),
                            lowered.audit.boxed_closures,
                            lowered.audit.boxed_results,
                            lowered.audit.dynamic_closures
                        );
                        let _ = std::fs::write(dir.join("evidence.json"), evidence);
                        println!("evidence: ir_validator=validated rustc=generated_checked unsafe_code=forbidden");
                    }
                    Ok(o) => {
                        let err = String::from_utf8_lossy(&o.stderr);
                        let first = build::compiler_error_lines(&err).into_iter().take(2).collect::<Vec<_>>().join(" / ");
                        println!("observed: build-error:{first}");
                        bad = true;
                        continue;
                    }
                    Err(e) => {
                        println!("observed: build-error:{e}");
                        bad = true;
                        continue;
                    }
                }
                // a program with no entry `main` has nothing to run: it is still lowered and built (the evidence
                // above), but its outcome is the dynamic error `run` and the VM report, as `build` refuses it (D-885),
                // rather than the empty output of an executable that does nothing
                if !tests && !has_entry_main(&p) {
                    println!("observed: dynamic:{NO_MAIN}");
                    continue;
                }
                let exe = out_dir.join("target").join("release").join(build::executable_name(&crate_name));
                // the executor trace is reported as a record, for the fixtures that fix one (`execute-trace`)
                let mut cmd = std::process::Command::new(&exe);
                if tests {
                    cmd.env("FORTIS_TEST_SOURCE", f);
                    let test_flags = ["--test", "--case", "--seed", "--cases", "--budget", "--shrink-budget", "--corpus", "--replay"];
                    for flag_name in test_flags { if let Some(v) = flag(flag_name) { cmd.args([flag_name, &v]); } }
                    if args.iter().any(|x| x == "--fuzz") { cmd.arg("--fuzz"); }
                    // where the tested module's snapshots are, as `fortisc test` finds them (14, X-860)
                    // (a package directory builds every module's tests into one program: each names its own files)
                    let store = match &module {
                        Some(m) => fortis_runtime::snapshot::Store::for_package(&unit.root, m, false),
                        None if check_at.is_dir() => fortis_runtime::snapshot::Store::for_package(&unit.root, "", false),
                        None => fortis_runtime::snapshot::Store::for_file(Path::new(f), false),
                    };
                    cmd.env("FORTIS_SNAPSHOT_DIR", &store.dir).env("FORTIS_SNAPSHOT_MODULE", &store.module).env("FORTIS_SNAPSHOT_SHOWN", &store.shown);
                    if module.is_some() || check_at.is_dir() {
                        cmd.env("FORTIS_SNAPSHOT_PACKAGE", manifest_name(&unit.root));
                    }
                    if args.iter().any(|x| x == fortis_runtime::snapshot::UPDATE_FLAG) { cmd.arg(fortis_runtime::snapshot::UPDATE_FLAG); }
                } else {
                    cmd.args(&program_args); // the program's own arguments, after `--`, as `vm` passes them (D-1046)
                }
                if !probe {
                    cmd.env("FORTIS_TRACE", "1");
                }
                let run = deadline::output(&mut cmd, run_deadline);
                match run {
                    Ok((o, true)) => {
                        // stopped at its deadline: the program is named on standard error as well as by its `===` line
                        let secs = run_deadline.map_or(0, |d| d.as_secs());
                        eprintln!("fortisc native: {f}: the program ran past its {secs} s deadline ({}) and was stopped", deadline::VARIABLE);
                        // `run-error` first, so every harness counts it as a run that failed; then what it printed
                        let printed = String::from_utf8_lossy(&o.stdout).lines().collect::<Vec<_>>().join("|");
                        println!("observed: run-error:deadline: ran past its {secs} s deadline and was stopped, after printing {printed:?}");
                        for l in String::from_utf8_lossy(&o.stderr).lines() {
                            println!("record: {l}");
                        }
                        bad = true;
                    }
                    Ok((o, false)) => {
                        let stdout = String::from_utf8_lossy(&o.stdout).to_string();
                        let stderr = String::from_utf8_lossy(&o.stderr).to_string();
                        let mut lines: Vec<String> = stdout.lines().map(|l| l.to_string()).collect();
                        // the last record of a kind, read as JSON whichever spacing it is written with
                        let last_of = |kind: &str, field: &str| stderr.lines().filter_map(|l| fortis_diag::Json::parse(l).ok())
                            .filter(|r| r.get("kind").and_then(fortis_diag::Json::as_str) == Some(kind)).last()
                            .and_then(|r| r.get(field).and_then(fortis_diag::Json::as_str).map(str::to_string));
                        let last_failure = last_of("runtime-failure", "code");
                        let defect = last_of("defect", "class");
                        // a test run that stopped (a defect, a dynamic error, an abort) did not pass, whatever the
                        // observed line says: the command fails, as `fortisc test` and `fortis test` do (D-1148, D-55)
                        if tests && o.status.code() != Some(0) {
                            bad = true;
                        }
                        if o.status.code() == Some(2) {
                            if let Some(d) = stderr.lines().find(|l| l.starts_with("dynamic:")) {
                                println!("observed: {d}");
                                continue;
                            }
                        }
                        match o.status.code() {
                            Some(0) => {}
                            // a test run that failed or left a test unbuilt: the runner's own non-zero exit (D-55)
                            Some(1) if tests => bad = true,
                            Some(1) => lines.push(format!("fail:{}", last_failure.unwrap_or_default())),
                            // a defect's status, as on the interpreter and the VM (D-59.2)
                            Some(fortis_runtime::failure::EXIT_DEFECT) => lines.push(format!("defect:{}", defect.unwrap_or_default())),
                            // the platform's guard page aborting a recursion that ran out of stack (10.8: native abort),
                            // a signal on POSIX and STATUS_STACK_OVERFLOW on Windows (D-2223)
                            code if deadline::stack_overflow(code, &stderr) => lines.push("defect:stack_exhaustion".to_string()),
                            other => {
                                lines.push(format!("exit:{other:?}"));
                                bad = true;
                            }
                        }
                        println!("observed: {}", lines.join("|"));
                        for l in stderr.lines() {
                            println!("record: {l}");
                        }
                    }
                    Err(e) => {
                        println!("observed: run-error:{e}");
                        bad = true;
                    }
                }
            }
            if bad {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("dev") => {
            // a development session (Platform 11; spike SP-07): `fortisc dev --script S.json [--events F] [--metrics F]`
            let script = match flag("--script") {
                Some(s) => s,
                None if args.iter().any(|a| a == "--ir-size") => String::new(),
                None => {
                    eprintln!("usage: fortisc dev --script SCRIPT.json [--events FILE] [--metrics FILE]");
                    return ExitCode::from(2);
                }
            };
            let root = fortis_names::library::repo_root();
            // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
            let (lib, core) = fortis_mir::cache::library(&root);
            // the same pipeline as `fortisc vm`: the DI kit, plan compatibility, the checker and the IR, linking,
            // and the validator
            let compile_source = |path: &Path| -> Result<fortis_vm::session::Compiled, Vec<String>> {
                let f = shown(&path);
                let text = guarded_source(path).map_err(|r| vec![format!("{} {}:{} {}", r.code, r.line, r.column, r.message)])?;
                let raw = text.as_bytes();
                let src = read_module(&f);
                let kit_records: Vec<Record> = di_records(path).into_iter().chain(plan_records(path)).collect();
                if !kit_records.is_empty() {
                    return Err(kit_records.iter().map(|r| format!("{} {}:{} {}", r.code, r.line, r.column, r.message)).collect());
                }
                let p = match build_target(&f, &src, &lib).and_then(|b| with_files(b, path)) {
                    Ok(p) => fortis_mir::link(p, &core),
                    Err((recs, errs)) => return Err(recs.iter().map(|r| format!("{} {}:{} {}", r.code, r.line, r.column, r.message)).chain(errs.iter().map(|e| format!("E-INT-001 {}: {}", e.line, e.message))).collect()),
                };
                let violations: Vec<String> = fortis_validate::validate_selected(&p, &user_name).into_iter().map(|v| format!("refused-ir {} {}:{} {}", v.check, v.function, v.line, v.message)).collect();
                if !violations.is_empty() {
                    return Err(violations);
                }
                let di = fortis_di::plans(path)
                    .iter()
                    .filter_map(|j| {
                        let ctx = j.get("context")?.as_str()?.to_string();
                        let mut classes = vec![ctx.clone()];
                        for l in j.get("levels").and_then(|l| l.as_arr()).map(|v| v.as_slice()).unwrap_or(&[]) {
                            if let Some(c) = l.get("class").and_then(|c| c.as_str()) {
                                classes.push(c.to_string());
                            }
                        }
                        Some((ctx, classes))
                    })
                    .collect();
                Ok(fortis_vm::session::Compiled { program: p, sha256: fortis_names::sha256::sha256(raw), di, generic: declared_generic(&src) })
            };
            let compile = |path: &Path| -> Result<fortis_vm::session::Compiled, Vec<String>> {
                let r = compile_source(path);
                // the session compiles many sources in one process: the DI registry keeps nothing of this one
                fortis_di::forget(path);
                source_inputs().lock().unwrap().clear();
                r
            };
            let mut sink: Box<dyn std::io::Write + Send> = match flag("--events") {
                Some(f) => match std::fs::File::create(&f) {
                    Ok(file) => Box::new(std::io::BufWriter::new(file)),
                    Err(e) => {
                        eprintln!("fortisc dev: {f}: {e}");
                        return ExitCode::from(2);
                    }
                },
                None => Box::new(std::io::stdout()),
            };
            let mut frames: Option<Box<dyn std::io::Write + Send>> = match flag("--frames") {
                Some(f) => match std::fs::File::create(&f) {
                    Ok(file) => Some(Box::new(std::io::BufWriter::new(file))),
                    Err(e) => {
                        eprintln!("fortisc dev: {f}: {e}");
                        return ExitCode::from(2);
                    }
                },
                None => None,
            };
            if args.iter().any(|a| a == "--ir-size") {
                // the size the memory cap counts, measured apart from the session (SP-07's G3 checks the session's)
                for f in &files {
                    match compile(Path::new(f.as_str())) {
                        Ok(c) => {
                            let mut out = String::new();
                            fortis_mir::json::program(&c.program).write(&mut out);
                            println!("{} {f}", out.len());
                        }
                        Err(d) => println!("rejected {f}: {}", d.join("; ")),
                    }
                }
                return ExitCode::SUCCESS;
            }
            match fortis_vm::session::run_script(&compile, Path::new(&script), &mut *sink, frames.as_deref_mut().map(|w| w as &mut (dyn std::io::Write + Send))) {
                Ok(metrics) => {
                    if let Some(f) = flag("--metrics") {
                        let _ = std::fs::write(f, metrics.iter().map(|e| format!("{e}\n")).collect::<String>());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("fortisc dev: {e}");
                    ExitCode::from(2)
                }
            }
        }
        Some("vm" | "run") => {
            // run each program's `main` on the VM; print what the conformance harness compares.
            // The process exit is the program's (LR 4.6): 0 success, 1 a failing main or a refusal, 2 a dynamic
            // check, 3 a defect (D-59.2). Several files take the worst of those. A source comment does not select tests
            // (D-326). A file under a package's src/ runs that package's program (D-327).
            let root = fortis_names::library::repo_root();
            // the core library's typed IR, read from build/library-mir when this toolchain built it for this library (D-2240)
            let (lib, core) = fortis_mir::cache::library(&root);
            let tests = args.iter().any(|a| a == "--tests");
            // `--program` (`fortis run --vm`, D-59.3): the program's own console output on stdout and its records on
            // stderr, each when the program writes it, as `fortis run` writes them, and none of the harness's lines.
            // The VM's live host writes them (`fortis_vm::Host::Live`); what this arm writes itself is what `fortis
            // run` writes when a program does not run or a dynamic check stops it (X-1296; D-1958, D-1959)
            let program = args.iter().any(|a| a == "--program") && !tests;
            // Keep the conformance envelope, but let callers compare console output without its lossy `|` separator.
            let raw_stdout = (args.iter().any(|a| a == "--stdout") || program) && !tests;
            let metadata = |line: String| {
                if program {
                    return;
                }
                if raw_stdout { eprintln!("{line}"); } else { println!("{line}"); }
            };
            // what `fortis run` writes on standard error, after a refusal's records, when the program does not run
            let not_run = |line: String| {
                if program {
                    fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &line);
                }
            };
            let records_json = {
                use std::io::IsTerminal;
                match flag("--format").as_deref() { Some("json") => true, Some("text") => false, _ => !std::io::stderr().is_terminal() }
            };
            // the host's records (access, a request's log) are written as the run writes every other record (D-1915)
            if program && !records_json {
                fortis_runtime::records::write_as_text(true);
            }
            let mut worst = 0;
            for f in files {
                let src = read_module(f);
                metadata(format!("=== {f}"));
                let unit = run_unit(f);
                let check_at = unit.root.as_path();
                // the DI kit's findings, then plan compatibility, the build-time step check does not run (PROG-VM-04).
                // A refusal gives its records on standard error first, as `fortis run` does (D-929).
                // `fortis run` names the program it does not run as it was given, or a module's package by its directory
                let named = shown(check_at);
                let di = di_records(check_at);
                let planned = di.is_empty();
                let refusal = if planned { plan_records(check_at) } else { di };
                if let Some(r) = refusal.first() {
                    emit_records_to(&refusal, as_json, true);
                    metadata(format!("observed: refused:{}", r.code));
                    not_run(if planned { format!("{named}: {PLAN_NOT_RUN}") } else { format!("{named}: {}", findings_not_run(refusal.len())) });
                    worst = worse_exit(worst, 1);
                    continue;
                }
                // the lockfile's warnings, on standard error before the program runs, as `fortis run` gives them (X-1337)
                emit_records_to(&lock_warnings(check_at), as_json, true);
                // the check's `E-INT-004` warnings too, as `fortis run` gives them: pool work native code keeps on the
                // scheduler's thread (deep review of 11 December; D-3166). Only a program with a pool launch can have one
                if program && (check_at.is_dir() || src.contains("launchParallel") || src.contains("launchBlocking")) {
                    let checked = if check_at.is_dir() { fortis_types::check::check_package_dir(check_at, &fortis_names::project::search_dir(check_at)) } else { check_file(f) };
                    let pooled: Vec<Record> = checked.into_iter().filter(|r| r.code == "E-INT-004").collect();
                    emit_records_to(&pooled, as_json, true);
                }
                let build_at = if check_at.is_dir() { shown(&check_at) } else { f.to_string() };
                let built = if tests {
                    if let Some(m) = &unit.module {
                        build_package_module_target(&unit.root, m, &lib)
                    } else {
                        build_target(&build_at, if check_at.is_dir() { "" } else { src.as_str() }, &lib)
                    }
                } else {
                    build_target(&build_at, if check_at.is_dir() { "" } else { src.as_str() }, &lib)
                };
                match built.and_then(|b| with_files(b, check_at)) {
                    Ok(p) => {
                        let mut p = fortis_mir::link(p, &core);
                        // a package whose manifest names no entry module has no program: `fortis run` says so, exit 2
                        if program && check_at.is_dir() && !has_entry_main(&p) {
                            not_run(format!("{named}: the manifest names no entry module"));
                            worst = worse_exit(worst, 2);
                            continue;
                        }
                        // `--corrupt ID`: apply the validator's corruption for a check first (DEL-35 criterion 2)
                        if let Some(i) = args.iter().position(|a| a == "--corrupt") {
                            let id = args.get(i + 1).cloned().unwrap_or_default();
                            fortis_validate::corrupt::corrupt(&id, &mut p);
                        }
                        // the VM consumes only validated IR (DEL-45): a program the validator rejects is refused
                        let violations: Vec<fortis_validate::Violation> = fortis_validate::validate_selected(&p, &user_name);
                        // the package's version names the service in its traces (X-1412); a single file has none
                        if let Some(version) = package_version(check_at) {
                            fortis_runtime::tracing::set_service_version(&version);
                        }
                        if let Some(v) = violations.first() {
                            metadata(format!("observed: refused-ir:{} {}:{} {}", v.check, v.function, v.line, v.message));
                            // as `fortisc test` says it
                            not_run(format!("{f}: the typed IR is invalid ({} {}:{} {}): a compiler defect", v.check, v.function, v.line, v.message));
                            worst = worse_exit(worst, 1);
                            continue;
                        }
                        if program && args.iter().any(|a| a == "--held") && !told_to_start() {
                            worst = worse_exit(worst, 1);
                            continue;
                        }
                        // `--probe`: the peak number of OS threads while the program runs (PROG-NFR-14: no executor
                        // thread without a launch); a watcher samples them where the host lists them (`os_threads`)
                        let probe = args.iter().any(|a| a == "--probe");
                        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let peak = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                        // the VM's runner thread stands in for this one, which waits for it
                        let baseline = if probe { os_threads().map(|n| n + fortis_vm::RUNNER_THREADS) } else { None };
                        let watcher = if baseline.is_some() {
                            let (stop, peak) = (stop.clone(), peak.clone());
                            Some(std::thread::spawn(move || {
                                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                                    let n = os_threads().unwrap_or(0).saturating_sub(1);
                                    peak.fetch_max(n, std::sync::atomic::Ordering::Relaxed);
                                    std::thread::sleep(std::time::Duration::from_micros(200));
                                }
                            }))
                        } else {
                            None
                        };
                        let (report_file, decl_pairs) = report_files(f);
                        let mut decl_files = std::collections::HashMap::<String, String>::new();
                        for (name, path) in decl_pairs {
                            decl_files.entry(name).or_insert(path);
                        }
                        let o = if tests {
                            let protocol = match fortis_runtime::testing::Options::parse(&args, format!("fortis test {}", fortis_runtime::testing::shell_quote(f)), "vm") {
                                Ok(o) => o,
                                Err(e) => { eprintln!("fortis vm --tests: {e}"); return 2.into(); }
                            };
                            fortis_vm::run_tests_with_options(&p, &report_file, &fortis_vm::testing::Options::from_protocol(protocol, decl_files))
                        } else if program {
                            fortis_vm::run_main_with(&p, &report_file, &program_args, &decl_files, fortis_vm::Host::Live(fortis_vm::Live::standard(records_json)))
                        } else {
                            // the harness writes a kept run's records when it ends: a hosted service's handlers write
                            // theirs when they report them, and the end skips those (D-1860, D-3087)
                            fortis_vm::streamed::enable();
                            fortis_vm::run_main(&p, &report_file, &program_args, &decl_files)
                        };
                        if probe {
                            if let Some(w) = watcher {
                                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                                let _ = w.join();
                            }
                            let tasks = o.trace.iter().filter(|e| e.starts_with("launch ")).count();
                            let sample = baseline.map(|b| (b, peak.load(std::sync::atomic::Ordering::Relaxed)));
                            metadata(probe_line(sample, tasks, o.threads));
                        }
                        if program {
                            // the run wrote its console lines and records as they happened; a dynamic check that
                            // stopped it (a missing `main` among them) says why, in `fortis run`'s words (D-1958)
                            if let Some(m) = &o.dynamic {
                                fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("dynamic check failed: {m}"));
                            }
                            worst = worse_exit(worst, o.exit_code);
                            continue;
                        }
                        if raw_stdout {
                            for line in &o.out { println!("{line}"); }
                        }
                        metadata(format!("observed: {}", o.text));
                        metadata(format!("trace: {}", o.trace.join("|")));
                        for r in &o.reports {
                            // each value escaped and a log's fields in their order (D-1916)
                            metadata(format!("record: {}", fortis_vm::render::harness_line(r)));
                        }
                        // one failure record on stderr, the same JSON the interpreter writes (LR 4.6)
                        for line in &o.failure_lines {
                            if !raw_stdout {
                                metadata(format!("failure-record: {line}"));
                            }
                            // a hosted service's handlers wrote theirs when they reported them (D-1860)
                            if !fortis_vm::streamed::take(line) {
                                eprintln!("{line}");
                            }
                        }
                        worst = worse_exit(worst, o.exit_code);
                    }
                    Err((recs, errs)) => {
                        let first = recs.first().map(|r| format!("refused:{}", r.code)).or_else(|| errs.first().map(|e| format!("unbuilt:line {}: {}", e.line, e.message))).unwrap_or_default();
                        // the check's records on standard error, where and why, before the harness line (D-929)
                        emit_records_to(&recs, as_json, true);
                        metadata(format!("observed: {first}"));
                        if !recs.is_empty() {
                            not_run(format!("{named}: {}", findings_not_run(recs.len())));
                        } else {
                            // what the VM cannot build yet, as `fortisc test` and `fortis build` say it
                            for e in &errs {
                                not_run(format!("{f}:{}: not built: {}", e.line, e.message));
                            }
                        }
                        worst = worse_exit(worst, 1);
                    }
                }
            }
            ExitCode::from(worst as u8)
        }
        Some("mir") => {
            let root = fortis_names::library::repo_root();
            let lib = fortis_mir::build::LibIndex::load(&root);
            let mut bad = false;
            for f in files {
                let src = read_module(f);
                match build_target(f, &src, &lib) {
                    Ok(p) => {
                        if json {
                            println!("{}", fortis_mir::json::program(&p).to_line());
                        } else {
                            println!("=== {f}");
                            print!("{}", fortis_mir::print::program(&p));
                        }
                    }
                    Err((recs, errs)) => {
                        bad = true;
                        println!("=== {f}");
                        for r in recs {
                            println!("checker: {} {}:{} {}", r.code, r.line, r.column, r.message);
                        }
                        for e in errs {
                            println!("unbuilt: line {}: {}", e.line, e.message);
                        }
                    }
                }
            }
            if bad {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("ir") => {
            let mut bad = false;
            for f in files {
                let p = std::path::Path::new(f);
                let parsed = match reading(p) {
                    Err(records) => {
                        // a refused reading writes its records to standard error and nothing to standard output (D-2040)
                        emit_records_to(&records, as_json, true);
                        bad = true;
                        continue;
                    }
                    Ok(parsed) => parsed,
                };
                let Some(parsed) = parsed else {
                    let search = fortis_names::project::search_dir(p);
                    for (file, objs) in fortis_ir::function::package_ir(p, &search).unwrap_or_default() {
                        println!("=== {file}");
                        for j in objs {
                            println!("{}", j.to_line());
                        }
                    }
                    continue;
                };
                println!("=== {f}");
                for j in fortis_ir::function::function_ir(&parsed, f) {
                    println!("{}", j.to_line());
                }
            }
            if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Some("decls") => {
            let mut bad = false;
            for f in files {
                // a refused reading writes its records to standard error and nothing to standard output (D-2040)
                match reading(Path::new(f)) {
                    Err(records) => { emit_records_to(&records, as_json, true); bad = true; }
                    Ok(None) => println!("=== {f}"),
                    Ok(Some(p)) => {
                        println!("=== {f}");
                        print!("{}", fortis_ir::decl_ir(&p, f));
                    }
                }
            }
            if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Some("cfg") => {
            let mut bad = false;
            for f in files {
                match reading(Path::new(f)) {
                    Err(records) => { emit_records_to(&records, as_json, true); bad = true; }
                    Ok(None) => {}
                    Ok(Some(p)) => {
                        for (name, text) in fortis_ir::cfgs(&p) {
                            println!("=== {f} {name}");
                            print!("{text}");
                        }
                    }
                }
            }
            if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Some("parse") => {
            for f in files {
                let src = read_source_or_exit(Path::new(f));
                println!("=== {f}");
                // the tree as written: a list literal stays a `listLit` node (X-1379)
                match fortis_syntax::parse_written(&src) {
                    Ok(p) => {
                        let mut out = String::new();
                        fortis_syntax::tree::dump(&p.root, &p.toks, &mut out, 0);
                        print!("{out}");
                    }
                    Err(fortis_syntax::SyntaxError::Lex(e)) => println!("LEXERROR {} {}:{}", e.code, e.line, e.col),
                    Err(fortis_syntax::SyntaxError::Parse(e)) => println!("PARSEERROR {}:{}", e.line, e.col),
                    Err(fortis_syntax::SyntaxError::Limit(e)) => println!("LIMIT E-LIM-002 {}:{} {e}", e.line, e.col),
                }
            }
            ExitCode::SUCCESS
        }
        // `fmt [--check|--write] PATH...`: the canonical layout (DEL-41). Without a flag the formatted text goes to
        // standard output; `--write` rewrites the files that change; `--check` lists them and exits 1 if any would.
        // A file that does not parse is not formatted (exit 1); a result that would not be the same program is a
        // formatter defect and nothing is written (exit 4).
        Some("elaborate") => {
            // the module as the core reads it (the DI kit's elaboration, SP-08); `--plan`: the resolved plans
            let plan = args.iter().any(|a| a == "--plan");
            let mut bad = false;
            let before_models=args.iter().any(|a|a=="--before-models");
            // Internal source-IR validation needs the exact app/DI/model output before typed blocks expand.
            let before_html=args.iter().any(|a|a=="--before-html");
            let stdin_source=if args.iter().any(|a|a=="--source-stdin") {
                use std::io::Read;
                let mut input=String::new();
                if let Err(error)=std::io::stdin().read_to_string(&mut input){eprintln!("{error}");return ExitCode::FAILURE;}
                Some(input)
            }else{None};
            for f in files {
                let p = Path::new(f);
                let text=if before_models {
                    let raw=stdin_source.clone().unwrap_or_else(||read_source_or_exit(p));
                    fortis_di::source_before_models(p,raw)
                }else if let Some(raw)=&stdin_source {fortis_di::source_text(p,raw.clone())}else{read_module(p)};
                let mut recs = fortis_di::records(p);
                let text = if !before_models && !before_html && text.contains("```") {
                    let (core, html_records) = fortis_types::html::elaborate_source(&text, f);
                    recs.extend(html_records); core
                } else { text };
                // the text as the core reads it is judged as `check` judges it (`reading`; X-1226, X-1297), after the
                // kits' own records; `--before-models` and `--before-html` print a stage before that text, which the
                // reference checker elaborates further and judges itself
                // a module of a package is read in its package, as `check FILE` and `effects FILE` read it: a refused
                // manifest or sibling refuses it too (D-2038); a refused reading writes its records and no text (D-2040)
                let mut refused = false;
                if recs.is_empty() && !before_models && !before_html {
                    let judgement = if p.is_dir() {
                        package_reading(p).err()
                    } else {
                        package_dir_of(p).and_then(|dir| package_reading(&dir).err()).or_else(|| judged(f, &text).err())
                    };
                    refused = judgement.is_some();
                    recs.extend(judgement.unwrap_or_default());
                }
                if refused {
                } else if plan {
                    for j in fortis_di::plans(p) {
                        outln!("{}", j.to_line());
                    }
                } else {
                    outln!("{text}");
                }
                for r in &recs {
                    eprintln!("{}", r.to_json_line());
                }
                // `--origins`: the source line of each elaborated line, for a reader that checks the elaborated text
                if args.iter().any(|a| a == "--origins") {
                    eprintln!("{}", fortis_diag::Json::obj([("origins", fortis_diag::Json::Arr(fortis_di::origins(p).into_iter().map(|o| fortis_diag::Json::Int(o as i64)).collect())), ("source_lines",fortis_diag::Json::Int(fortis_di::source_lines(p) as i64))]).to_line());
                }
                bad |= !recs.is_empty();
            }
            if bad {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Some("fmt") => {
            let write = args.iter().any(|a| a == "--write");
            let check = args.iter().any(|a| a == "--check");
            let mut paths: Vec<std::path::PathBuf> = Vec::new();
            for f in &files {
                let p = std::path::Path::new(f.as_str());
                if source_metadata(p).is_ok_and(|m| source_kind_allowed(m.file_type())) {
                    paths.push(p.to_path_buf());
                } else {
                    ft_files(p, &mut paths);
                }
            }
            // `--claims[=all]` (R30, X-856): the claims the effect report says would hold, and nothing else
            if let Some(all) = args.iter().find(|a| a.as_str() == "--claims" || a.as_str() == "--claims=all").map(|a| a == "--claims=all") {
                return fmt_claims(&paths, all, check, write);
            }
            if let Some(bad) = args.iter().find(|a| a.starts_with("--claims")) {
                eprintln!("fortisc fmt: {bad}: write --claims or --claims=all");
                return ExitCode::from(2);
            }
            let (mut changed, mut failed, mut defect) = (0, 0, 0);
            // each package's modules with nothing to rewrite, found by one check of it (D-2386)
            let mut settled: std::collections::HashMap<std::path::PathBuf, fortis_fmt::Settled> = Default::default();
            for p in &paths {
                if let Some(record) = path_refusal(p) {
                    emit_records(&[record], as_json);
                    return ExitCode::FAILURE;
                }
                let src = read_source_or_exit(p);
                // `--layout`: whitespace only, without printing back inferred facts
                // the v0.0.2 reading migrations of the entry `main`, a test's `or fail` and a map lookup come first
                // (`fortis_fmt::migrate`, X-345), unless `--no-migrate` or `--layout` asks for none: an entry module's
                // `main` (a standalone file, or the manifest's `entry`) is the entry `main`
                let layout = args.iter().any(|a| a == "--layout") || enclosing_package(p).is_some_and(|(dir, _)| {
                    let migrating = !args.iter().any(|a| a == "--no-migrate");
                    settled.entry(dir).or_insert_with_key(|dir| fortis_fmt::Settled::of(dir, None, migrating)).only_laid_out(p, &src, migratable_path(p))
                });
                let migrated = if layout || args.iter().any(|a| a == "--no-migrate") {
                    src.clone()
                } else {
                    let file = shown(&p);
                    match enclosing_package(p) {
                        None => fortis_fmt::migrate::migrate(&src, migratable_path(p), &fortis_fmt::migrate::facts_alone(&file)),
                        Some((dir, _)) => {
                            let entry = migratable_path(p);
                            fortis_fmt::migrate::migrate(&src, entry, &fortis_fmt::migrate::facts_in_package(&dir, p))
                        }
                    }
                };
                // the rewrites into the v0.0.2 reading forms are counted on standard error (X-345); a module of a
                // package is checked in its package, so that its imports resolve
                let formatted = if layout {
                    let file = shown(&p);
                    match enclosing_package(p) {
                        None => fortis_fmt::format_file(&src, fortis_fmt::Unit::Alone(&file)),
                        Some((dir, _)) => fortis_fmt::format_file(&src, fortis_fmt::Unit::Package { dir: &dir, file: p }),
                    }
                } else {
                    let file = shown(&p);
                    let package = enclosing_package(p);
                    let unit = match &package {
                        None => fortis_fmt::Unit::Alone(&file),
                        Some((dir, _)) => fortis_fmt::Unit::Package { dir, file: p },
                    };
                    fortis_fmt::format_migrating_options_in(&migrated, unit, !args.iter().any(|a| a == "--no-migrate")).map(|(t, _, n)| {
                        if n > 0 {
                            eprintln!("{}: {n} rewrite{} into the reading forms", shown(&p), if n == 1 { "" } else { "s" });
                        }
                        t
                    })
                };
                match formatted {
                    Ok(out) => {
                        let differs = out != src;
                        if check {
                            if differs {
                                println!("{}", shown(&p));
                                changed += 1;
                            }
                        } else if write {
                            if differs {
                                if let Err(e) = std::fs::write(p, &out) {
                                    eprintln!("{}: {e}", shown(&p));
                                    failed += 1;
                                } else {
                                    changed += 1;
                                    if !layout {
                                        settled.clear(); // its package is judged again with what was rewritten
                                    }
                                }
                            }
                        } else {
                            if paths.len() > 1 {
                                println!("=== {}", shown(&p));
                            }
                            print!("{out}");
                        }
                    }
                    Err(e @ fortis_fmt::FormatError::Syntax(_)) => {
                        eprintln!("{}: {e}", shown(&p));
                        failed += 1;
                    }
                    // refused by the reading `check` gives a file (X-1226, X-1297): `check`'s records, then the verdict
                    // line the language server's formatting answers with
                    Err(e @ fortis_fmt::FormatError::Refused(_)) => {
                        if let fortis_fmt::FormatError::Refused(records) = &e { emit_records_to(records, as_json, true); }
                        eprintln!("{}: {e}", shown(&p));
                        failed += 1;
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", shown(&p));
                        defect += 1;
                    }
                }
            }
            if write {
                eprintln!("{changed} of {} files reformatted", paths.len());
            }
            if defect > 0 {
                ExitCode::from(4)
            } else if failed > 0 || (check && changed > 0) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        // `lock [--check] [--search DIR] PACKAGE_DIR` (DEL-42): write the package's fortis.lock from its manifests,
        // or verify it (exit 1 with a record for each divergence).
        Some("lock") => {
            let check = args.iter().any(|a| a == "--check");
            let toolchain = !args.iter().any(|a| a == "--no-toolchain");
            let search_arg = args.iter().position(|a| a == "--search").and_then(|i| args.get(i + 1)).cloned();
            let mut bad = false;
            let default_dir = ".".to_string();
            let lock_dirs = if files.is_empty() { vec![&default_dir] } else { files.clone() };
            for f in lock_dirs {
                let directory = fortis_names::project::absolute_path(Path::new(f.as_str()));
                let dir = directory.as_path();
                let search = search_arg.as_deref().map(std::path::PathBuf::from).unwrap_or_else(|| fortis_names::project::search_dir(dir));
                let search = search.as_path();
                if check {
                    let records = fortis_names::lock::load_records(dir, search, if toolchain { fortis_names::lock::Pins::All } else { fortis_names::lock::Pins::Packages }, true);
                    for r in &records {
                        println!("{}", if as_json { r.to_json_line() } else { format!("{}:{}:{}: error {} [{}]: {}", r.file, r.line, r.column, r.code, r.rule, r.message) });
                    }
                    if records.is_empty() {
                        eprintln!("{}: the lockfile holds", shown(&dir));
                    }
                    bad |= !records.is_empty();
                } else {
                    match fortis_names::lock::Lock::compute(dir, search) {
                        Ok((lock, records)) => {
                            for r in &records {
                                println!("{}", if as_json { r.to_json_line() } else { format!("{}:{}:{}: error {} [{}]: {}", r.file, r.line, r.column, r.code, r.rule, r.message) });
                            }
                            if !records.is_empty() {
                                bad = true;
                                continue;
                            }
                            let path = dir.join(fortis_names::lock::FILE);
                            if std::fs::symlink_metadata(&path).is_ok() && !path.is_file() {
                                emit_records(&fortis_names::lock::load_records(dir, search, fortis_names::lock::Pins::Packages, false), as_json);
                                bad = true;
                                continue;
                            }
                            if let Err(e) = std::fs::write(&path, lock.render()) {
                                eprintln!("{}: {e}", shown(&path));
                                bad = true;
                            } else {
                                eprintln!("{}: {} packages pinned", shown(&path), lock.packages.len());
                            }
                        }
                        Err(e) => {
                            let record = fortis_names::resolve::manifest_record(&fortis_names::project::ManifestError(e), &fortis_names::resolve::rel(&dir.join("project.yaml")));
                            println!("{}", if as_json { record.to_json_line() } else { coloured(record.render_text(), false) });
                            bad = true;
                        }
                    }
                }
            }
            if bad {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        // `view [--json|--plain] [--decls | --symbol NAME | --query Q | --queries] PATH|GLOB...` (DEL-41): the reader
        // for people and agents. Highlighted on a terminal, plain text or JSON lines otherwise; never writes.
        Some("view") => {
            // the review view of one file (R5) and feature tracing's two views (R11)
            if args.iter().any(|a| a == "--review") {
                return review::view(&args[1..]);
            }
            if args.iter().any(|a| a == "--spec" || a == "--why") {
                return trace::view(&args[1..]);
            }
            // a declaration's summary card (P15; X-1411): from one check of its package
            if let Some(name) = args.iter().position(|a| a == "--card").and_then(|i| args.get(i + 1)).cloned() {
                if files.len() > 1 { eprintln!("fortisc view --card: expected one package directory or file"); return ExitCode::from(2); }
                let path = Path::new(files.first().map(|s| s.as_str()).unwrap_or("."));
                if !path.exists() { eprintln!("fortisc view --card: {}: no such file or directory", shown(&path)); return ExitCode::from(2); }
                let explain = args.iter().any(|a| a == "--explain");
                let all = fortis_view::model::Options { private: true, strict: false };
                let model = match doc::model_of(path, all) {
                    Ok(m) => m,
                    Err(records) => { emit_records(&records, as_json); return ExitCode::FAILURE; }
                };
                let cards = model.cards(&name);
                if cards.is_empty() {
                    eprintln!("fortisc view --card: no function or type named `{name}` in {}", shown(&path));
                    return ExitCode::FAILURE;
                }
                for c in cards {
                    if json { outln!("{}", c.json(true, explain).to_record_line()); } else { outln!("{}", c.text(explain).trim_end()); }
                }
                return ExitCode::SUCCESS;
            }
            if args.iter().any(|a| a == "--architecture") {
                if files.len() > 1 { eprintln!("fortisc view --architecture: expected one package directory"); return ExitCode::from(2); }
                let dir = Path::new(files.first().map(|s| s.as_str()).unwrap_or("."));
                let mut ps = match fortis_names::resolve::PackageSet::load(dir, &fortis_names::project::search_dir(&dir)) {
                    Ok(ps) => ps,
                    Err(e) => { eprintln!("fortisc view --architecture: {}", e.0); return ExitCode::FAILURE; }
                };
                match fortis_types::architecture::view(&mut ps) {
                    Ok(text) => { outln!("{}", text.trim_end()); return ExitCode::SUCCESS; }
                    Err(records) => { emit_records(&records, as_json); return ExitCode::FAILURE; }
                }
            }
            use std::io::IsTerminal;
            let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
            if args.iter().any(|a| a == "--queries") {
                for (q, d) in fortis_view::QUERIES {
                    if json {
                        outln!("{{\"description\":{},\"kind\":\"query\",\"name\":{}}}", fortis_view::js(d), fortis_view::js(q));
                    } else {
                        outln!("{q:<16} {d}");
                    }
                }
                return ExitCode::SUCCESS;
            }
            let tty = std::io::stdout().is_terminal() && !json && !args.iter().any(|a| a == "--plain");
            let (query, symbol, decls) = (value("--query"), value("--symbol"), args.iter().any(|a| a == "--decls"));
            let mut paths: Vec<std::path::PathBuf> = Vec::new();
            for f in &files {
                view_paths(f, &mut paths);
            }
            if paths.is_empty() {
                eprintln!("fortisc view: no .ft files match");
                return ExitCode::from(2);
            }
            let mut unparsed = 0;
            for p in &paths {
                if let Some(record) = path_refusal(p) {
                    emit_records(&[record], as_json);
                    return ExitCode::FAILURE;
                }
                let shown = shown(&p);
                let text = read_source_or_exit(p);
                if query.is_some() || symbol.is_some() || decls {
                    let Some(src) = fortis_view::parse(&text) else {
                        eprintln!("{shown}: does not parse; `fortisc check` reports why");
                        unparsed += 1;
                        continue;
                    };
                    if let Some(q) = &query {
                        match fortis_view::query(q, &src) {
                            Ok(ms) => {
                                for m in ms {
                                    if json {
                                        outln!("{{\"column\":{},\"kind\":\"match\",\"line\":{},\"path\":{},\"query\":{},\"text\":{}}}", m.col, m.line, fortis_view::js(&shown), fortis_view::js(q), fortis_view::js(&m.text));
                                    } else {
                                        outln!("{shown}:{}:{}: {}", m.line, m.col, m.text);
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("{e}");
                                return ExitCode::from(2);
                            }
                        }
                        continue;
                    }
                    let ds = fortis_view::declarations(&text, &src);
                    let package = package_dir_of(p);
                    let failure_sets = if symbol.is_none() { fortis_view::failure_sets(&text, &src, &shown, package.as_deref()) } else { Default::default() };
                    let lines: Vec<&str> = text.split('\n').collect();
                    for d in ds {
                        let qualified = match &d.member_of {
                            Some(o) => format!("{o}.{}", d.name),
                            None => d.name.clone(),
                        };
                        let failure_label = if d.member_of.is_some() { format!("method {qualified}") } else { format!("function {}", d.name) };
                        let failure_set = failure_sets.get(&failure_label);
                        let failure_json = failure_set.map_or("null".into(), |fs| format!("{{\"identities\":[{}],\"open\":{}}}", fs.identities.iter().map(|n| fortis_view::js(n)).collect::<Vec<_>>().join(","), fs.open));
                        if let Some(sym) = &symbol {
                            if *sym != qualified && *sym != d.name {
                                continue;
                            }
                            let body: Vec<&str> = lines.iter().skip(d.start_line - 1).take(d.end_line + 1 - d.start_line).copied().collect();
                            if json {
                                outln!("{{\"end_line\":{},\"kind\":\"symbol\",\"line\":{},\"name\":{},\"path\":{},\"text\":{}}}", d.end_line, d.start_line, fortis_view::js(&qualified), fortis_view::js(&shown), fortis_view::js(&body.join("\n")));
                            } else {
                                outln!("{shown}:{}:", d.start_line);
                                for (k, l) in body.iter().enumerate() {
                                    let line = fortis_view::Line { number: d.start_line + k, text: l.to_string(), spans: fortis_view::lines(&text).get(d.start_line + k - 1).map(|x| x.spans.clone()).unwrap_or_default() };
                                    outln!("{}", if tty { fortis_view::highlight(&line) } else { line.text.clone() });
                                }
                            }
                            continue;
                        }
                        if json {
                            let list = |v: &[String]| format!("[{}]", v.iter().map(|x| fortis_view::js(x)).collect::<Vec<_>>().join(","));
                            outln!(
                                "{{\"aspects\":{},\"column\":{},\"contracts\":{},\"declaration\":{},\"doc\":{},\"examples\":{},\"exported\":{},\"failures\":{},\"head\":{},\"kind\":\"declaration\",\"line\":{},\"member_of\":{},\"modifiers\":{},\"name\":{},\"path\":{}}}",
                                list(&d.aspects), d.col, list(&d.contracts), fortis_view::js(&d.kind), fortis_view::js(&d.doc), fortis_view::js(&d.examples), d.exported, failure_json, fortis_view::js(&d.head), d.line,
                                d.member_of.as_deref().map_or("null".to_string(), fortis_view::js), list(&d.modifiers), fortis_view::js(&d.name), fortis_view::js(&shown)
                            );
                        } else {
                            let indent = if d.member_of.is_some() { "  " } else { "" };
                            let aspects = if d.aspects.is_empty() { String::new() } else { format!("{} ", d.aspects.join(" ")) };
                            outln!("{shown}:{}:{}: {indent}{aspects}{}{} {}  — {}", d.line, d.col, if d.exported { "export " } else { "" }, d.kind, qualified, d.head);
                            if let Some(fs) = failure_set { outln!("    {indent}fails {}", fs.show()); }
                            if !d.examples.is_empty() { outln!("    {indent}{}", d.examples); }
                            if !d.doc.is_empty() {
                                outln!("    {indent}// {}", d.doc.replace('\n', " "));
                            }
                        }
                    }
                    continue;
                }
                if paths.len() > 1 && !json {
                    outln!("{}", if tty { format!("\u{1b}[1m=== {shown}\u{1b}[0m") } else { format!("=== {shown}") });
                }
                for l in fortis_view::lines(&text) {
                    if json {
                        let spans: Vec<String> = l.spans.iter().map(|(c, n, k)| format!("[{c},{n},{}]", fortis_view::js(k))).collect();
                        outln!("{{\"kind\":\"line\",\"line\":{},\"path\":{},\"spans\":[{}],\"text\":{}}}", l.number, fortis_view::js(&shown), spans.join(","), fortis_view::js(&l.text));
                    } else if tty {
                        outln!("{}", fortis_view::highlight(&l));
                    } else {
                        outln!("{}", l.text);
                    }
                }
            }
            if unparsed > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        _ => {
            eprintln!("usage: fortisc check|syntax|parse|fmt|view FILE...");
            ExitCode::from(2)
        }
    }
}

/// The files a `view` argument names: a file, the `.ft` files below a directory, or the `.ft` files a glob
/// (`*`, `**`, `?`) matches, walked from its literal prefix.
fn view_paths(arg: &str, out: &mut Vec<std::path::PathBuf>) {
    if !arg.contains('*') && !arg.contains('?') {
        let p = std::path::Path::new(arg);
        if source_metadata(p).is_ok_and(|m| source_kind_allowed(m.file_type())) {
            out.push(p.to_path_buf());
        } else {
            ft_files(p, out);
        }
        return;
    }
    let parts: Vec<&str> = arg.split('/').collect();
    let lit = parts.iter().take_while(|s| !s.contains('*') && !s.contains('?')).cloned().collect::<Vec<_>>().join("/");
    let base = if lit.is_empty() { ".".to_string() } else { lit };
    let mut all = Vec::new();
    ft_files(std::path::Path::new(&base), &mut all);
    for p in all {
        let s = shown(&p);
        let rel = s.strip_prefix("./").unwrap_or(&s);
        if fortis_view::glob_match(arg.strip_prefix("./").unwrap_or(arg), rel) {
            out.push(p);
        }
    }
}

/// The `.ft` files of a path: the file itself, or every `.ft` file below a directory (sorted, hidden directories
/// and build output skipped).
fn ft_files(p: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    ft_files_seen(p, out, &mut std::collections::HashSet::new());
}

fn ft_files_seen(p: &Path, out: &mut Vec<PathBuf>, directories: &mut std::collections::HashSet<PathBuf>) {
    if p.is_dir() {
        // Only declared source roots may be directory links; a mirror or a loop is not source.
        if p.is_symlink() && !(matches!(p.file_name().and_then(|n| n.to_str()), Some("src" | "tests"))
            && p.parent().is_some_and(|d| d.join("project.yaml").is_file())) { return; }
        if let Ok(identity) = canonical(&p) {
            if !directories.insert(identity) { return; }
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(p).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
        entries.sort_by_key(|e| (e.is_symlink(), e.clone()));
        for e in entries {
            let name = e.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" || name == "build" { continue; }
            ft_files_seen(&e, out, directories);
        }
    } else if p.is_file() && p.extension().is_some_and(|x| x == "ft") {
        let identity = canonical(&p).ok();
        if !out.iter().any(|f| f == p || (identity.is_some() && canonical(&f).ok() == identity)) {
            out.push(p.to_path_buf());
        }
    }
}

/// The validator's coverage report (DEL-45 criteria 1 and 3): for every check of the registry, its G1 fixture
/// (compiler/crates/fortis-validate/fixtures/<id>.ft) must validate and its targeted corruption must be rejected.
fn coverage(root: &std::path::Path, lib: &fortis_mir::build::LibIndex, core: &fortis_mir::Program) -> fortis_diag::Json {
    use fortis_diag::Json;
    let dir = root.join("compiler").join("crates").join("fortis-validate").join("fixtures");
    let mut rows = Vec::new();
    for c in fortis_validate::checks::CHECKS {
        let mut row = vec![("id", Json::str(c.id)), ("row", Json::str(c.row)), ("property", Json::str(c.property)), ("subset", Json::str(c.subset))];
        let fixture = dir.join(format!("{}.ft", c.id));
        if c.id.starts_with("wf.") {
            row.push(("covered", Json::Bool(true)));
            row.push(("note", Json::str("an IR invariant: exercised by every program")));
            rows.push(Json::obj(row));
            continue;
        }
        let src = match std::fs::read_to_string(&fixture) {
            Ok(s) => s,
            Err(_) => {
                row.push(("covered", Json::Bool(false)));
                row.push(("note", Json::str("no fixture")));
                rows.push(Json::obj(row));
                continue;
            }
        };
        row.push(("fixture", Json::str(format!("compiler/crates/fortis-validate/fixtures/{}.ft", c.id))));
        let built = fortis_mir::build_source(&src, &shown(&fixture), lib);
        let prog = match built {
            Ok(p) => fortis_mir::link(p, core),
            Err((recs, errs)) => {
                let why = recs.first().map(|r| format!("checker {} at {}: {}", r.code, r.line, r.message)).or_else(|| errs.first().map(|e| format!("unbuilt at {}: {}", e.line, e.message))).unwrap_or_default();
                row.push(("covered", Json::Bool(false)));
                row.push(("note", Json::str(why)));
                rows.push(Json::obj(row));
                continue;
            }
        };
        let user = |vs: Vec<fortis_validate::Violation>| -> Vec<fortis_validate::Violation> { vs.into_iter().filter(|v| user_violation(v)).collect() };
        let valid = user(fortis_validate::validate_selected(&prog, &user_name));
        let mut corrupted = prog.clone();
        let applied = fortis_validate::corrupt::corrupt(c.id, &mut corrupted);
        let after = user(fortis_validate::validate_selected(&corrupted, &user_name));
        let new: Vec<&fortis_validate::Violation> = after.iter().filter(|v| !valid.contains(v)).collect();
        let by: Vec<String> = {
            let mut b: Vec<String> = new.iter().map(|v| v.check.to_string()).collect();
            b.sort();
            b.dedup();
            b
        };
        row.push(("valid_violations", Json::Arr(valid.iter().map(|v| Json::str(format!("{} {}:{} {}", v.check, v.function, v.line, v.message))).collect())));
        row.push(("corruption_applied", Json::Bool(applied)));
        row.push(("rejected_by", Json::strs(by.clone())));
        row.push(("rejection", Json::Arr(new.iter().map(|v| Json::str(format!("{} {}:{} {}", v.check, v.function, v.line, v.message))).collect())));
        // the row's own check must reject its corruption (another check catching it is not coverage of this row); a
        // whitelist pattern is a permission, so its corruption (an operation off the list) is caught by a C.3 check
        let whitelist = c.property == "whitelisted";
        let caught = by.iter().any(|b| b == c.id) || (whitelist && by.iter().any(|b| b.starts_with("C3.")));
        row.push(("covered", Json::Bool(valid.is_empty() && applied && caught)));
        rows.push(Json::obj(row));
    }
    Json::obj([("checks", Json::Arr(rows))])
}

/// Build a source inventory only for an explicitly requested coverage run.
fn test_coverage(user: &str, prog: &fortis_mir::Program) -> Result<fortis_vm::coverage::Coverage,String> {
    let unit = run_unit(user);
    let mut coverage = fortis_vm::coverage::Coverage::default();
    if !unit.root.join("project.yaml").is_file() {
        let file=shown_path(Path::new(user),None);
        let label=Path::new(&file).file_stem().unwrap_or_default().to_string_lossy();
        coverage.add_source("main",&label,&file,&read_module(user),prog)?;
        coverage.source_file("main",&canonical(user).map_err(|e|e.to_string())?.to_string_lossy());
        coverage.source_lines("main",fortis_di::source_lines(Path::new(user)));
    } else {
        let root=canonical(&unit.root).map_err(|e|e.to_string())?;
        let ps=fortis_names::resolve::PackageSet::load(&root,&fortis_names::project::search_dir(&root)).map_err(|e|e.0)?;
        for (pi,(_,pkg)) in ps.packages.iter().enumerate() {
            if pkg.name=="fortis" {continue}
            let imports=fortis_vm::coverage::module_imports(&ps,pi);
            let versioned=ps.packages.iter().filter(|(_,p)|p.name==pkg.name).count()>1;
            for (mpath,m) in &pkg.modules {
                if m.file.strip_prefix(&pkg.dir).ok().and_then(|p|p.components().next()).is_some_and(|c|c.as_os_str()=="tests") {continue}
                let key=format!("{}.{}{}",pkg.name,mpath,if versioned{format!("@{}",pkg.version)}else{String::new()});
                coverage.add_source_with_imports(&key,&key,&shown_path(&m.file,Some(&pkg.dir)),&read_module(&m.file),prog,&imports)?;
                coverage.source_file(&key,&m.file.to_string_lossy());
                coverage.source_lines(&key,fortis_di::source_lines(&m.file));
            }
        }
    }
    Ok(coverage)
}
