//! `fortisc migrate [DIR] [--check] [--backends LIST]`: move a package to the next edition (Language Reference 4.8;
//! PROG-PRD-23; X-1246). conformance/tools/migrate.py is the same command in the reference toolchain, and prints the
//! same lines.
//!
//! A package that states no edition moves to edition 1; a package at edition N moves to N + 1 when this toolchain
//! knows it, and at the latest edition there is nothing to do. The command works on copies of the package and the
//! dependency directories it resolves, in a private working directory of its own: it checks the copy and runs its
//! tests on each backend of LIST (`interpreter`, `vm`, `native`; this toolchain's default is the VM), building an
//! application natively when LIST names `native`; it rewrites the copy with `fortisc fmt --write` over `src/` and
//! `tests/`, the manifest's `edition:` line and, when the package has a lockfile, a lockfile for this toolchain
//! (X-1326); and it checks and runs the rewritten copy the same way. It writes the rewritten files into the package
//! only when everything passes both times and every backend gives the same test results. `--check` lists the edits,
//! writes nothing, and exits 1 if there are any. Exit status: 0 migrated or nothing to do, 1 refused (or edits listed
//! by `--check`), 2 an invalid invocation.
//!
//! What it writes, and how (LR 4.8; X-1327, X-1336): only files the package alone holds, all or nothing. Each is a
//! regular file reached from the package's directory through no symbolic link, outside every dependency's directory,
//! with one name and not a file of any dependency, and every one is judged before anything is written; each
//! replacement is written whole to a new file beside its original, and only then is each renamed over its original,
//! so a failure before the renames leaves every original, and a rename that fails part way names the files changed.
//! Its copies hold the files the package digest reads (4.1), as fresh files of this user, in a working directory it
//! creates with an unpredictable name and, on Unix, mode 0700, never one that already exists. Every run it makes has a
//! deadline and runs in a process group of its own, which the deadline ends whole (`killpg`). An operating-system
//! error anywhere is a refusal that names it. With `--format json` each line is a record (X-1338).

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use fortis_diag::paths::{canonical, joined, shown};
use fortis_diag::{Json, Record};
use fortis_names::edition;
use fortis_names::lock::{self, Lock, Pins};
use fortis_names::project::{self, ManifestError};

pub const BACKENDS: [&str; 3] = ["interpreter", "vm", "native"];
const FORMATS: [&str; 2] = ["json", "text"];
const USAGE: &str = "fortisc migrate [DIR] [--check] [--backends interpreter,vm,native]";
/// the edit a lockfile gets (X-1326)
const RELOCKED: &str = "locked to this toolchain";

/// Every run the command makes has a deadline (seconds): a native build gets the longest.
fn deadline(what: &str) -> u64 {
    match what {
        "check" | "fmt" => 600,
        "vm" => 900,
        _ => 1800,
    }
}

#[derive(Debug, PartialEq)]
pub struct Options {
    pub directory: Option<String>,
    pub check: bool,
    pub backends: Vec<&'static str>,
}

/// The command's options; `--format json|text` and `--json` choose the record format and are not the command's own.
pub fn options(args: &[String], default: &[&'static str]) -> Result<Options, String> {
    let (mut directory, mut check, mut backends) = (None, false, default.to_vec());
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--check" {
            check = true;
        } else if a == "--format" {
            // the record format's value is a format, never the package directory (X-1327)
            i += 1;
            match args.get(i).map(String::as_str) {
                Some(f) if FORMATS.contains(&f) => {}
                Some(f) => return Err(format!("--format takes {}, not {f}", FORMATS.join(" or "))),
                None => return Err(format!("--format takes {}", FORMATS.join(" or "))),
            }
        } else if a == "--json" {
        } else if a == "--backends" || a.starts_with("--backends=") {
            let value = match a.split_once('=') {
                Some((_, v)) => v.to_string(),
                None => {
                    i += 1;
                    args.get(i).cloned().unwrap_or_default()
                }
            };
            let named: Vec<&str> = value.split(',').filter(|b| !b.is_empty()).collect();
            let unique = named.iter().collect::<std::collections::BTreeSet<_>>().len() == named.len();
            if named.is_empty() || !unique || named.iter().any(|b| !BACKENDS.contains(b)) {
                return Err(format!("--backends takes a list of {}, each once", BACKENDS.join(", ")));
            }
            backends = BACKENDS.iter().copied().filter(|b| named.contains(b)).collect();
        } else if a.starts_with('-') {
            return Err(format!("{a}: not an option of migrate"));
        } else if directory.is_none() {
            directory = Some(a.to_string());
        } else {
            return Err(format!("{a}: migrate takes one package directory"));
        }
        i += 1;
    }
    Ok(Options { directory, check, backends })
}

/// (the heading, the edition to migrate to), or (the heading, None) when there is nothing to do.
pub fn target(manifest: &[(String, project::MValue)]) -> Result<(String, Option<u32>), String> {
    if !manifest.iter().any(|(k, _)| k == "edition") {
        return Ok(("no edition stated; migrating to edition 1".into(), Some(1)));
    }
    let stated = project::manifest_edition(manifest)?;
    Ok(match edition::known().into_iter().find(|e| *e > stated) {
        None => (format!("edition {stated} is the latest; nothing to do"), None),
        Some(next) => (format!("edition {stated}; migrating to edition {next}"), Some(next)),
    })
}

/// Why the command writes nothing.
struct Refused(String);

impl From<std::io::Error> for Refused {
    fn from(e: std::io::Error) -> Refused {
        Refused(e.to_string())
    }
}

/// Why the command stopped: it wrote nothing, or a rename failed after others were done, so some files changed and the
/// rest, the failed one first, did not (X-1336).
enum Stop {
    Refused(String),
    Partial { why: String, changed: Vec<String>, unchanged: Vec<String> },
}

impl From<Refused> for Stop {
    fn from(r: Refused) -> Stop {
        Stop::Refused(r.0)
    }
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Stop {
        Stop::Refused(e.to_string())
    }
}

/// The private working directory, removed when the command ends, however it ends.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A new directory of this user in the system's temporary directory, with an unpredictable name (keyed by the
/// standard library's randomly seeded hasher) and, on Unix, mode 0700. A name that exists is never reused, nor
/// removed: another is drawn (X-1327).
fn work_dir(prefix: &str) -> Result<Work, Refused> {
    let mut last = None;
    for _ in 0..32 {
        let dir = std::env::temp_dir().join(format!("{prefix}{:016x}", unpredictable()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(Work(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(Refused(format!("cannot make a working directory: {e}"))),
        }
    }
    Err(Refused(format!("cannot make a working directory: {}", last.map(|e| e.to_string()).unwrap_or_default())))
}

/// A number no one can foretell: the standard library's randomly seeded hasher over the time, the process and a count.
fn unpredictable() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default());
    h.write_u32(std::process::id());
    h.write_usize(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.finish()
}

/// The package directory as the command names it: as given (fortisc names an operand spelt with `.` or `..` by its
/// normal absolute path before any command sees it: X-1275), or `.`.
fn shown_name(options: &Options) -> &str {
    options.directory.as_deref().unwrap_or(".")
}

/// The package's directory and every dependency directory it resolves (standard packages have none), searched in the
/// directory that holds the package however it is named (4.1; X-1275).
fn package_dirs(directory: &Path) -> Result<Vec<PathBuf>, Refused> {
    let search = fortis_query_db::db::search_dir(directory);
    let (graph, records) = fortis_names::resolve::load_graph(directory, &search).map_err(|e| Refused(format!("before: {}", e.0)))?;
    let errors: std::collections::BTreeSet<String> =
        records.iter().filter(|r| r.severity == "error").map(|r| format!("{} {}", r.code, r.message)).collect();
    if !errors.is_empty() {
        return Err(Refused(format!("before: {}", errors.into_iter().collect::<Vec<_>>().join("; "))));
    }
    Ok(graph.into_iter().map(|(_, p)| p.dir).collect())
}

/// A new regular file of this user with `data`: never one that exists, never through a link.
fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(data)
}

/// Copy the package (first) and its dependency directories into `into`, keeping their names, and return the copy of
/// the package. A copy holds the files the package digest reads (4.1: no output directories, no directory link below a
/// source root), so each copy has its package's digest; the package's own lockfile is copied too. Each file is a fresh
/// one of this user, whatever the original's mode.
fn stage(dirs: &[PathBuf], into: &Path) -> Result<PathBuf, Refused> {
    std::fs::create_dir_all(into)?;
    let mut copies = Vec::new();
    for (n, d) in dirs.iter().enumerate() {
        let name = d.components().filter(|c| !matches!(c, std::path::Component::CurDir)).last().map(|c| c.as_os_str().to_owned()).unwrap_or_default();
        let copy = into.join(name);
        let mut files = project::package_files(d).map_err(|e| Refused(format!("cannot copy {}: {}", shown(&d), e.0)))?;
        let lockfile = d.join(lock::FILE);
        if n == 0 && lockfile.is_file() {
            files.push(lockfile);
        }
        std::fs::create_dir(&copy)?;
        for root in ["src", "tests"] {
            if d.join(root).is_dir() {
                std::fs::create_dir_all(copy.join(root))?;
            }
        }
        for f in files {
            let rel = f.strip_prefix(d).unwrap_or(&f);
            let dest = copy.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let named = joined(&rel);
            let data = std::fs::read(&f).map_err(|e| Refused(format!("cannot copy {}: {named}: {e}", shown(d))))?;
            write_new(&dest, &data)?;
        }
        copies.push(copy);
    }
    Ok(copies.remove(0))
}

/// When the staged package has a lockfile: verify its package pins, which the migration keeps, and write the lockfile
/// of this toolchain in its place (X-1326). Its toolchain pins may name another toolchain of the set.
fn relock(package: &Path) -> Result<(), Refused> {
    let path = package.join(lock::FILE);
    if !path.is_file() {
        return Ok(());
    }
    let search = &fortis_names::project::search_dir(&package);
    let joined = |records: &[Record]| records.iter().map(|r| format!("{} {}", r.code, r.message)).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join("; ");
    let found = lock::load_records(package, search, Pins::Packages, false);
    if !found.is_empty() {
        return Err(Refused(format!("the lockfile does not hold: {}", joined(&found))));
    }
    let (computed, records) = Lock::compute(package, search).map_err(|e| Refused(format!("cannot lock: {e}")))?;
    if !records.is_empty() {
        return Err(Refused(format!("cannot lock: {}", joined(&records))));
    }
    std::fs::write(&path, computed.render())?;
    Ok(())
}

/// The package's modules, relative to it with `/`, in path order.
fn sources(package: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "ft") {
                out.push(path);
            }
        }
    }
    let mut found = Vec::new();
    for root in ["src", "tests"] {
        walk(&package.join(root), &mut found);
    }
    let mut out: Vec<String> = found.iter().map(|p| joined(p.strip_prefix(package).unwrap_or(p))).collect();
    out.sort();
    out
}

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run a command to its end or its deadline; a command still running at its deadline is stopped and refused.
fn run(command: Command, what: &str, scratch: &Path) -> Result<Ran, Refused> {
    run_for(command, what, scratch, deadline(what))
}

/// End a run and everything it started: its process group on Unix (`killpg`, directly; the run leads a group of its
/// own), its process tree on Windows (`taskkill /T /F`), then the run itself. The run is not yet reaped, so the group
/// its ID names is its own. Err: why the group could not be stopped, which the refusal says (X-1336).
fn stop_group(child: &mut std::process::Child) -> Result<(), String> {
    #[cfg(unix)]
    let stopped = kill_group(child.id());
    #[cfg(windows)]
    let stopped = {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        Ok(())
    };
    #[cfg(not(any(unix, windows)))]
    let stopped = Ok(());
    let _ = child.kill();
    stopped
}

/// `killpg(group, SIGKILL)`: a group that is already gone is stopped; any other failure is its error, as fortisc
/// writes an operating-system error.
#[cfg(unix)]
fn kill_group(group: u32) -> Result<(), String> {
    let Ok(group) = libc::pid_t::try_from(group) else { return Err(format!("no process group {group}")) };
    // SAFETY: killpg reads two integers and touches no memory of this process
    if unsafe { libc::killpg(group, libc::SIGKILL) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error.to_string()) }
}

/// The refusal of a run past its deadline, saying when its process group could not be stopped (X-1336).
fn past_deadline(what: &str, seconds: u64, stopped: Result<(), String>) -> Refused {
    Refused(match stopped {
        Ok(()) => format!("{what} did not finish in {seconds} s"),
        Err(why) => format!("{what} did not finish in {seconds} s, and its process group was not stopped: {why}"),
    })
}

fn run_for(mut command: Command, what: &str, scratch: &Path, seconds: u64) -> Result<Ran, Refused> {
    std::fs::create_dir_all(scratch).map_err(|e| Refused(format!("cannot run {what}: {e}")))?;
    let (out, err) = (scratch.join(format!("{what}.out")), scratch.join(format!("{what}.err")));
    let open = |p: &Path| std::fs::File::create(p).map_err(|e| Refused(format!("cannot run {what}: {e}")));
    // a process group of its own, so a deadline ends whatever the run started too (X-1327)
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
    }
    let mut child = command.stdin(Stdio::null()).stdout(open(&out)?).stderr(open(&err)?).spawn()
        .map_err(|e| Refused(format!("cannot run {what}: {e}")))?;
    let until = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let stopped = stop_group(&mut child);
                let _ = child.wait();
                return Err(past_deadline(what, seconds, stopped));
            }
        }
    };
    let read = |p: &Path| String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).to_string();
    Ok(Ran { code: status.code(), stdout: read(&out), stderr: read(&err) })
}

fn fortisc() -> Command {
    Command::new(std::env::current_exe().unwrap_or_else(|_| PathBuf::from("fortisc")))
}

/// The Python interpreter that runs the reference toolchain: `PYTHON` when it is set and not empty, else the first
/// `python3`, else the first `python` on `PATH` (with the host's executable suffix), as the gate and tier1.py name it.
fn python() -> PathBuf {
    if let Some(named) = std::env::var_os("PYTHON").filter(|p| !p.is_empty()) {
        return PathBuf::from(named);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    ["python3", "python"].into_iter().find_map(|name| {
        std::env::split_paths(&path).map(|dir| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))).find(|p| p.is_file())
    }).unwrap_or_else(|| PathBuf::from("python3"))
}

fn reference() -> Command {
    let mut c = Command::new(python());
    c.arg("-I").arg(fortis_names::library::repo_root().join("bin").join("fortis"));
    c
}

/// Apply the rewrite to a staged copy: (path, what changed) for each edit, in path order, then the manifest and the
/// lockfile.
fn rewrite(package: &Path, target: u32, scratch: &Path) -> Result<Vec<(String, String)>, Refused> {
    let files = sources(package);
    let mut before = Vec::new();
    for p in &files {
        before.push(std::fs::read(package.join(p))?);
    }
    let lockfile = package.join(lock::FILE);
    let old_lock = if lockfile.is_file() { Some(std::fs::read(&lockfile)?) } else { None };
    let mut edits = Vec::new();
    if !files.is_empty() {
        let mut command = fortisc();
        command.arg("fmt").arg("--write");
        for root in ["src", "tests"] {
            if package.join(root).is_dir() {
                command.arg(package.join(root));
            }
        }
        let done = run(command, "fmt", scratch)?;
        if done.code != Some(0) {
            let lines: Vec<&str> = done.stderr.lines().collect();
            let mut reasons: Vec<&str> = lines.iter().copied().filter(|l| l.contains("not formatted") || l.contains("refus")).collect();
            if reasons.is_empty() {
                reasons = lines.last().copied().into_iter().collect();
            }
            // the child names each file as `shown` writes it, with `/` on every host (D-2204)
            let prefix = format!("{}/", shown(package));
            return Err(Refused(format!("fmt refused: {}", reasons.iter().map(|l| l.replace(&prefix, "")).collect::<Vec<_>>().join("; "))));
        }
        for (p, old) in files.iter().zip(&before) {
            if std::fs::read(package.join(p))? != *old {
                edits.push((p.clone(), "rewritten by fmt".to_string()));
            }
        }
    }
    let manifest = package.join("project.yaml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| Refused(format!("cannot read the manifest: {e}")))?;
    let stated = edition::edition_line(&text, target);
    if stated != text {
        std::fs::write(&manifest, stated).map_err(|e| Refused(format!("cannot write the copy's manifest: {e}")))?;
        edits.push(("project.yaml".into(), format!("edition: {target}")));
    }
    if let Some(old) = old_lock {
        relock(package)?;
        if std::fs::read(&lockfile)? != old {
            edits.push((lock::FILE.into(), RELOCKED.into()));
        }
    }
    Ok(edits)
}

fn records(text: &str) -> Vec<Json> {
    text.lines().filter_map(|l| {
        let l = l.trim();
        let l = l.strip_prefix("record: ").unwrap_or(l);
        if l.starts_with('{') { Json::parse(l).ok() } else { None }
    }).collect()
}

fn text(j: &Json, key: &str) -> String {
    j.get(key).and_then(Json::as_str).unwrap_or_default().to_string()
}

struct Observed {
    tests: Vec<(&'static str, Vec<(String, String, String)>)>,
    built: bool,
}

/// What the package does: its check, and its tests' results on each backend. Refused when the check fails, a run
/// does not finish, or a test fails.
fn observe(package: &Path, backends: &[&'static str], application: bool, scratch: &Path) -> Result<Observed, Refused> {
    let mut command = fortisc();
    command.args(["check", "--format", "json"]).arg(package);
    let checked = run(command, "check", scratch)?;
    let errors: std::collections::BTreeSet<String> = records(&checked.stdout).iter()
        .filter(|r| r.get("code").is_some() && r.get("severity").and_then(Json::as_str).unwrap_or("error") == "error")
        .map(|r| text(r, "code")).collect();
    if checked.code != Some(0) || !errors.is_empty() {
        let why = if errors.is_empty() { format!("exit {}", checked.code.unwrap_or(-1)) } else { errors.into_iter().collect::<Vec<_>>().join(", ") };
        return Err(Refused(format!("check failed ({why})")));
    }
    let mut tests = Vec::new();
    for &backend in backends {
        let mut command = match backend {
            "interpreter" => {
                let mut c = reference();
                c.args(["test", "--format", "json"]).arg(package);
                c
            }
            "vm" => {
                let mut c = fortisc();
                c.args(["test", "--format", "json"]).arg(package);
                c
            }
            _ => {
                let mut c = fortisc();
                c.arg("native").arg(package).arg("--tests");
                c
            }
        };
        command.current_dir(scratch);
        let ran = run(command, backend, scratch)?;
        let found = records(&format!("{}\n{}", ran.stdout, ran.stderr));
        let mut results: Vec<(String, String, String)> = found.iter().filter(|r| text(r, "kind") == "test-result")
            .map(|r| (text(r, "test"), text(r, "case"), text(r, "status"))).collect();
        results.sort();
        let failed = results.iter().filter(|r| r.2 != "pass").count();
        if failed > 0 || ran.code != Some(0) {
            let what = if failed > 0 {
                format!("{failed} test{} failed", if failed == 1 { "" } else { "s" })
            } else {
                format!("the tests did not run (exit {})", ran.code.unwrap_or(-1))
            };
            return Err(Refused(format!("{what} ({backend})")));
        }
        tests.push((backend, results));
    }
    let mut built = false;
    if application && backends.contains(&"native") {
        let program = scratch.join("program");
        let mut command = fortisc();
        command.args(["build", "--format", "json", "--out"]).arg(&program).arg(package);
        let done = run(command, "build", scratch)?;
        if done.code != Some(0) || !program.exists() {
            let codes: std::collections::BTreeSet<String> = records(&done.stdout).iter().filter(|r| r.get("code").is_some()).map(|r| text(r, "code")).collect();
            let why = if codes.is_empty() { format!("exit {}", done.code.unwrap_or(-1)) } else { codes.into_iter().collect::<Vec<_>>().join(", ") };
            return Err(Refused(format!("the native build failed ({why})")));
        }
        built = true;
    }
    Ok(Observed { tests, built })
}

fn describe(observed: &Observed) -> String {
    let mut parts = vec!["check passed".to_string()];
    for (backend, results) in &observed.tests {
        let n = results.len();
        parts.push(if n == 0 { format!("no tests ({backend})") } else { format!("{n} test{} passed ({backend})", if n == 1 { "" } else { "s" }) });
    }
    if observed.built {
        parts.push("built natively".into());
    }
    parts.join("; ")
}

/// The flags that open a file without following a link as its last name, as fortis-runtime's confinement names them
/// per host (D-1305); 0 where the host has none, and the inspection of every name stands alone.
#[cfg(all(unix, any(target_os = "linux", target_os = "android"), any(target_arch = "aarch64", target_arch = "arm", target_arch = "powerpc64")))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(unix, any(target_os = "linux", target_os = "android"), not(any(target_arch = "aarch64", target_arch = "arm", target_arch = "powerpc64"))))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
const O_NOFOLLOW: i32 = 0x100;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))))]
const O_NOFOLLOW: i32 = 0;

/// (each dependency's real directory, the identity (device, inode) of every file it holds) (X-1336): each directory is
/// resolved, and each file the package digest reads in it is identified as the digest reads it, through links. A
/// dependency that cannot be resolved or read is refused, never left out of what migrate protects.
fn dependency_files(dependencies: &[PathBuf]) -> Result<(Vec<PathBuf>, std::collections::BTreeSet<(u64, u64)>), Refused> {
    let mut real = Vec::new();
    let mut files = std::collections::BTreeSet::new();
    for d in dependencies {
        let refuse = |why: String| Refused(format!("cannot resolve the dependency {}: {why}", shown(&d)));
        let resolved = canonical(d).map_err(|e| refuse(e.to_string()))?;
        if !resolved.is_dir() {
            return Err(refuse(std::io::Error::from_raw_os_error(20).to_string()));
        }
        for f in project::package_files(d).map_err(|e| refuse(e.0))? {
            let found = std::fs::metadata(&f).map_err(|e| refuse(e.to_string()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                files.insert((found.dev(), found.ino()));
            }
            #[cfg(not(unix))]
            let _ = found;
        }
        real.push(resolved);
    }
    Ok((real, files))
}

/// The file `path` names below the package's directory, by lstat (X-1327): reached through no link, each name above
/// it a directory, and itself a regular file. (its path, its lstat), or refused.
fn inspect(directory: &Path, path: &str) -> Result<(PathBuf, std::fs::Metadata), Refused> {
    let parts: Vec<&str> = path.split('/').collect();
    let mut current = directory.to_path_buf();
    let mut inspected = None;
    for (i, part) in parts.iter().enumerate() {
        current.push(part);
        let metadata = std::fs::symlink_metadata(&current).map_err(|e| Refused(format!("{path}: {e}")))?;
        if metadata.file_type().is_symlink() {
            return Err(Refused(format!("{path}: reached through a link ({}); migrate writes only regular files inside the package", parts[..=i].join("/"))));
        }
        if i + 1 < parts.len() && !metadata.is_dir() {
            return Err(Refused(format!("{path}: {} is not a directory", parts[..=i].join("/"))));
        }
        inspected = Some(metadata);
    }
    let inspected = inspected.ok_or_else(|| Refused(format!("{path}: not a file")))?;
    if !inspected.is_file() {
        return Err(Refused(format!("{path}: not a regular file; migrate writes only regular files inside the package")));
    }
    Ok((current, inspected))
}

/// Whether two inspections are of one file (on hosts without file identities in the standard library, the names'
/// inspection stands alone).
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (a.dev(), a.ino()) == (b.dev(), b.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        true
    }
}

/// One file the migration replaces: its path in the package, its path from here, and its inspection.
type Judged = (String, PathBuf, std::fs::Metadata);

/// Judge every file the migration writes, before writing any (X-1327, X-1336): each is a regular file reached from the
/// package's directory through no link, the package's alone (one name, and no dependency's file), outside every
/// dependency's directory, and this user may write it (it is opened for writing, and the file opened is the file
/// inspected). Refused otherwise.
fn destinations(directory: &Path, paths: &[String], dependencies: &[PathBuf]) -> Result<Vec<Judged>, Refused> {
    let (real_dependencies, dependency_ids) = dependency_files(dependencies)?;
    let mut judged = Vec::new();
    for path in paths {
        let (current, inspected) = inspect(directory, path)?;
        let real = canonical(&current).map_err(|e| Refused(format!("{path}: {e}")))?;
        if real_dependencies.iter().any(|d| real.starts_with(d)) {
            return Err(Refused(format!("{path}: inside a dependency's directory; migrate never rewrites a dependency")));
        }
        // a file another name shares, a dependency's above all, is not the package's to change (Unix hosts, where both
        // toolchains read a file's links and identity)
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if dependency_ids.contains(&(inspected.dev(), inspected.ino())) {
                return Err(Refused(format!("{path}: a dependency's file; migrate never rewrites a dependency")));
            }
            if inspected.nlink() > 1 {
                return Err(Refused(format!("{path}: a file with {} names (a hard link); migrate writes only files the package alone names", inspected.nlink())));
            }
        }
        #[cfg(not(unix))]
        let _ = &dependency_ids;
        let mut open = std::fs::OpenOptions::new();
        open.write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.custom_flags(O_NOFOLLOW);
        }
        let file = open.open(&current).map_err(|e| Refused(format!("{path}: {e}")))?;
        let opened = file.metadata().map_err(|e| Refused(format!("{path}: {e}")))?;
        drop(file);
        if !same_file(&opened, &inspected) || !opened.is_file() {
            return Err(Refused(format!("{path}: changed while migrate ran")));
        }
        judged.push((path.clone(), current, inspected));
    }
    Ok(judged)
}

/// A new file beside `destination`, holding all of `data` on disk, with the original's mode and, on Unix, its owner and
/// group: its path. Never one that exists, never through a link (X-1336).
fn replacement(destination: &Path, data: &[u8], inspected: &std::fs::Metadata) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let folder = destination.parent().unwrap_or(Path::new("."));
    let mut last = None;
    for _ in 0..32 {
        let name = folder.join(format!(".fortis-migrate-{:016x}", unpredictable()));
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600).custom_flags(O_NOFOLLOW);
        }
        let mut file = match open.open(&name) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let written = (|| -> std::io::Result<()> {
            file.write_all(data)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                let made = file.metadata()?;
                if (made.uid(), made.gid()) != (inspected.uid(), inspected.gid()) {
                    std::os::unix::fs::fchown(&file, Some(inspected.uid()), Some(inspected.gid()))?;
                }
                file.set_permissions(std::fs::Permissions::from_mode(inspected.mode() & 0o7777))?;
            }
            #[cfg(not(unix))]
            let _ = inspected;
            file.sync_all()
        })();
        drop(file);
        return match written {
            Ok(()) => Ok(name),
            Err(e) => {
                let _ = std::fs::remove_file(&name);
                Err(e)
            }
        };
    }
    Err(last.unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::AlreadyExists)))
}

/// Replace each edited file of the package with the copy's, all or nothing (X-1327, X-1336).
fn write_back(directory: &Path, copy: &Path, edits: &[(String, String)], dependencies: &[PathBuf]) -> Result<(), Stop> {
    write_back_with(directory, copy, edits, dependencies, &mut replacement, &mut |from, to| std::fs::rename(from, to))
}

/// `write_back`, with the making of each replacement and each rename given, so a test can fail one: every destination is
/// judged, then every replacement is written completely to a new file beside its original, and only then is each
/// renamed over its original, in the order of the edits. A failure before the renames removes the new files and leaves
/// every original as it was; a rename that fails after others is `Stop::Partial`, naming the files changed and the files
/// left as they were.
type Make<'a> = &'a mut dyn FnMut(&Path, &[u8], &std::fs::Metadata) -> std::io::Result<PathBuf>;
type Rename<'a> = &'a mut dyn FnMut(&Path, &Path) -> std::io::Result<()>;

fn write_back_with(directory: &Path, copy: &Path, edits: &[(String, String)], dependencies: &[PathBuf], make: Make, rename: Rename) -> Result<(), Stop> {
    let paths: Vec<String> = edits.iter().map(|(p, _)| p.clone()).collect();
    let judged = destinations(directory, &paths, dependencies)?;
    let mut data = Vec::new();
    for p in &paths {
        data.push(std::fs::read(copy.join(p)).map_err(|e| Refused(format!("reading the copy: {p}: {e}")))?);
    }
    let mut made: Vec<PathBuf> = Vec::new();
    let mut staged = || -> Result<(), Refused> {
        for ((path, current, inspected), bytes) in judged.iter().zip(&data) {
            made.push(make(current, bytes, inspected).map_err(|e| Refused(format!("writing the package: {path}: {e}")))?);
        }
        // what was judged is still what is there, just before the first rename
        for (path, _, inspected) in &judged {
            let (_, now) = inspect(directory, path)?;
            if !same_file(&now, inspected) {
                return Err(Refused(format!("{path}: changed while migrate ran")));
            }
        }
        Ok(())
    };
    if let Err(refused) = staged() {
        for name in &made {
            let _ = std::fs::remove_file(name);
        }
        return Err(refused.into());
    }
    for (k, ((path, current, _), name)) in judged.iter().zip(&made).enumerate() {
        if let Err(e) = rename(name, current) {
            for rest in &made[k..] {
                let _ = std::fs::remove_file(rest);
            }
            if k == 0 {
                return Err(Refused(format!("writing the package: {path}: {e}")).into());
            }
            let names = |part: &[Judged]| part.iter().map(|(p, _, _)| p.clone()).collect();
            return Err(Stop::Partial { why: format!("{path}: {e}"), changed: names(&judged[..k]), unchanged: names(&judged[k..]) });
        }
    }
    Ok(())
}

/// A line the command prints, as text: the text of its record (X-1338). conformance/tools/migrate.py's `render`.
pub fn render(record: &Json) -> String {
    let field = |k: &str| text(record, k);
    match field("kind").as_str() {
        "migrate-run" => format!("  {}: {}", field("stage"), field("message")),
        "migrate-edit" => format!("  {}: {}", field("path"), field("edit")),
        _ => format!("{}: {}", field("package"), field("message")),
    }
}

fn number(n: Option<u32>) -> Json {
    n.map_or(Json::Null, |n| Json::Int(n as i64))
}

/// The command, on a package directory; `out` receives each line it prints, as a record (X-1338). Returns its exit
/// status.
fn migrate(options: &Options, out: &mut dyn FnMut(Json)) -> Result<u8, MigrateError> {
    let shown = shown_name(options);
    let directory = project::absolute_path(Path::new(shown));
    if !directory.join("project.yaml").is_file() {
        return Err(MigrateError::Usage(format!("{shown}: no project.yaml; migrate takes a package directory")));
    }
    let manifest = project::read_manifest(&directory.join("project.yaml")).map_err(MigrateError::Manifest)?;
    let (heading, target) = target(&manifest).map_err(|e| MigrateError::Manifest(ManifestError(e)))?;
    let stated = if manifest.iter().any(|(k, _)| k == "edition") { project::manifest_edition(&manifest).ok() } else { None };
    let record = |kind: &str, fields: Vec<(&str, Json)>| {
        Json::obj([("kind", Json::str(kind)), ("package", Json::str(shown))].into_iter().chain(fields))
    };
    out(record("migrate-plan", vec![("message", Json::str(heading)), ("edition", number(stated)), ("target", number(target))]));
    let Some(target) = target else { return Ok(0) };
    let application = manifest.iter().any(|(k, v)| k == "entry" && matches!(v, project::MValue::Str(s) if !s.is_empty()));
    let result = |status: &str, message: String, mut fields: Vec<(&str, Json)>| {
        fields.extend([("status", Json::str(status)), ("message", Json::str(message))]);
        record("migrate-result", fields)
    };
    let run_line = |stage: &str, observed: &Observed| {
        let tests = Json::obj(observed.tests.iter().map(|(b, r)| (b.to_string(), Json::Int(r.len() as i64))));
        record("migrate-run", vec![("stage", Json::str(stage)), ("message", Json::str(describe(observed))), ("tests", tests), ("built", Json::Bool(observed.built))])
    };
    let edit_line = |path: &str, what: &str| record("migrate-edit", vec![("path", Json::str(path)), ("edit", Json::str(what))]);
    let outcome = (|| -> Result<Option<Vec<(String, String)>>, Stop> {
        let work = work_dir("fortis-migrate-")?;
        let dirs = package_dirs(&directory)?;
        if options.check {
            let copy = stage(&dirs, &work.0.join("after"))?;
            let edits = rewrite(&copy, target, &work.0.join("scratch"))?;
            for (path, what) in &edits {
                out(edit_line(path, what));
            }
            let n = edits.len();
            out(if n == 0 {
                result("no-edits", "no edits".into(), vec![("edits", Json::Int(0))])
            } else {
                result("edits-listed", format!("{n} edit{}; nothing written", if n == 1 { "" } else { "s" }), vec![("edits", Json::Int(n as i64))])
            });
            return Ok(Some(edits));
        }
        let before_copy = stage(&dirs, &work.0.join("before"))?;
        let before = relock(&before_copy)
            .and_then(|()| observe(&before_copy, &options.backends, application, &work.0.join("scratch-before")))
            .map_err(|e| Refused(format!("before: {}", e.0)))?;
        out(run_line("before", &before));
        let after_copy = stage(&dirs, &work.0.join("after"))?;
        let edits = rewrite(&after_copy, target, &work.0.join("scratch"))?;
        for (path, what) in &edits {
            out(edit_line(path, what));
        }
        let after = observe(&after_copy, &options.backends, application, &work.0.join("scratch-after"))
            .map_err(|e| Refused(format!("after: {}", e.0)))?;
        out(run_line("after", &after));
        let differ: Vec<&str> = options.backends.iter().copied()
            .filter(|b| before.tests.iter().find(|(x, _)| x == b).map(|t| &t.1) != after.tests.iter().find(|(x, _)| x == b).map(|t| &t.1))
            .collect();
        if !differ.is_empty() {
            return Err(Refused(format!("the test results differ before and after ({})", differ.join(", "))).into());
        }
        write_back(&directory, &after_copy, &edits, &dirs[1..])?;
        Ok(None)
    })();
    match outcome {
        Ok(Some(edits)) => Ok(if edits.is_empty() { 0 } else { 1 }),
        Ok(None) => {
            out(result("migrated", format!("migrated to edition {target}"), vec![]));
            Ok(0)
        }
        Err(Stop::Refused(why)) => {
            out(result("refused", format!("not migrated, nothing written: {why}"), vec![("reason", Json::str(why.clone()))]));
            Ok(1)
        }
        Err(Stop::Partial { why, changed, unchanged }) => {
            // some originals were replaced and the rest were not: each is named (X-1336)
            let message = format!("partly migrated: {why}; changed: {}; unchanged: {}", changed.join(", "), unchanged.join(", "));
            out(result("partly-migrated", message, vec![("reason", Json::str(why)), ("changed", Json::strs(changed)), ("unchanged", Json::strs(unchanged))]));
            Ok(1)
        }
    }
}

enum MigrateError {
    Usage(String),
    Manifest(ManifestError),
}

/// `fortisc migrate`: `refusal` is the commands' check of a supplied path against its lexical normalisation (4.1).
pub fn main(args: &[String], as_json: bool, refusal: fn(&Path) -> Option<Record>) -> ExitCode {
    let options = match options(args, &["vm"]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("fortisc migrate: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let emit = |record: &Record| println!("{}", if as_json { record.to_json_line() } else { crate::coloured(record.render_text(), false) });
    if let Some(record) = options.directory.as_deref().and_then(|d| refusal(Path::new(d))) {
        emit(&record);
        return ExitCode::FAILURE;
    }
    // the command's lines are records, written as JSON when the format is asked for by name (X-1338)
    let lines_json = match args.iter().position(|a| a == "--format").and_then(|i| args.get(i + 1)) {
        Some(f) => f == "json",
        None => args.iter().any(|a| a == "--json"),
    };
    match migrate(&options, &mut |record| println!("{}", if lines_json { record.to_record_line() } else { render(&record) })) {
        Ok(code) => ExitCode::from(code),
        Err(MigrateError::Usage(e)) => {
            eprintln!("fortisc migrate: {e}");
            ExitCode::from(2)
        }
        Err(MigrateError::Manifest(e)) => {
            let file = project::absolute_path(Path::new(shown_name(&options))).join("project.yaml");
            emit(&fortis_names::resolve::manifest_record(&e, &fortis_names::resolve::rel(&file)));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn work(prefix: &str) -> Work {
        work_dir(prefix).ok().expect("a working directory")
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The line a stop's refusal gives.
    fn why(stop: Stop) -> String {
        match stop {
            Stop::Refused(why) => why,
            Stop::Partial { why, changed, unchanged } => format!("partly: {why}; changed: {changed:?}; unchanged: {unchanged:?}"),
        }
    }

    /// A package with two modules, and a copy rewriting the files named: (the package, the copy, the edits).
    fn edited(work: &Work, names: &[&str]) -> (PathBuf, PathBuf, Vec<(String, String)>) {
        let package = work.0.join("shop");
        write(&package.join("project.yaml"), "name: shop\nversion: 1.0.0\n");
        write(&package.join("src/a.ft"), "a");
        write(&package.join("src/b.ft"), "b");
        let copy = work.0.join("copy");
        for name in names {
            write(&copy.join(name), &format!("rewritten {name}"));
        }
        (package, copy, names.iter().map(|n| (n.to_string(), String::new())).collect())
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// The new files a migration left beside the package's own: none, whatever happened.
    fn leftovers(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.path().is_dir() {
                out.extend(leftovers(&entry.path()));
            } else if entry.file_name().to_string_lossy().starts_with(".fortis-migrate-") {
                out.push(entry.path());
            }
        }
        out
    }

    #[test]
    #[cfg(unix)]
    fn a_file_another_name_shares_is_refused_whatever_the_package_writes() {
        // X-1336: a hard link is the package's alone to change only when it has one name; a dependency's file, reached
        // through a link from the dependency, is never the package's
        let work = work("fortis-migrate-links-");
        let package = work.0.join("shop");
        let lib = work.0.join("lib");
        write(&package.join("src/a.ft"), "a");
        write(&lib.join("project.yaml"), "name: lib\nversion: 1.0.0\n");
        write(&lib.join("src/util.ft"), "dependency");
        std::fs::hard_link(lib.join("src/util.ft"), package.join("src/shared.ft")).unwrap();
        write(&work.0.join("outside.yaml"), "outside");
        std::fs::hard_link(work.0.join("outside.yaml"), package.join("project.yaml")).unwrap();
        write(&work.0.join("outside.lock"), "lock");
        std::fs::hard_link(work.0.join("outside.lock"), package.join("fortis.lock")).unwrap();
        let dependencies = vec![lib.clone()];
        let refused = |path: &str| destinations(&package, &[path.to_string()], &dependencies).err().map(|r| r.0).unwrap_or_default();
        assert_eq!(refused("src/shared.ft"), "src/shared.ft: a dependency's file; migrate never rewrites a dependency");
        assert_eq!(refused("project.yaml"), "project.yaml: a file with 2 names (a hard link); migrate writes only files the package alone names");
        assert_eq!(refused("fortis.lock"), "fortis.lock: a file with 2 names (a hard link); migrate writes only files the package alone names");
        std::fs::hard_link(package.join("src/a.ft"), package.join("src/again.ft")).unwrap();
        assert!(refused("src/a.ft").contains("a file with 2 names"));
        std::fs::remove_file(package.join("src/again.ft")).unwrap();
        // a dependency whose own module is a link to the package's: the package's file is the dependency's source
        std::os::unix::fs::symlink(package.join("src/a.ft"), lib.join("src/mirror.ft")).unwrap();
        assert_eq!(refused("src/a.ft"), "src/a.ft: a dependency's file; migrate never rewrites a dependency");
        std::fs::remove_file(lib.join("src/mirror.ft")).unwrap();
        assert!(destinations(&package, &["src/a.ft".to_string()], &dependencies).is_ok());
        // nothing is written when one is refused: the dependency and the outside file keep their text
        write(&work.0.join("copy/src/a.ft"), "rewritten");
        write(&work.0.join("copy/project.yaml"), "rewritten");
        let edits = vec![("src/a.ft".to_string(), String::new()), ("project.yaml".to_string(), String::new())];
        assert!(write_back(&package, &work.0.join("copy"), &edits, &dependencies).is_err());
        assert_eq!((read(&package.join("src/a.ft")), read(&work.0.join("outside.yaml"))), ("a".to_string(), "outside".to_string()));
    }

    #[test]
    fn a_dependency_that_cannot_be_resolved_is_refused_never_left_out() {
        let work = work("fortis-migrate-deps-");
        let package = work.0.join("shop");
        write(&package.join("src/a.ft"), "a");
        let gone = work.0.join("gone");
        let refused = destinations(&package, &["src/a.ft".to_string()], std::slice::from_ref(&gone)).err().map(|r| r.0).unwrap_or_default();
        assert_eq!(refused, format!("cannot resolve the dependency {}: No such file or directory (os error 2)", fortis_diag::paths::shown(&gone)));
        write(&work.0.join("plain"), "not a directory");
        let refused = destinations(&package, &["src/a.ft".to_string()], &[work.0.join("plain")]).err().map(|r| r.0).unwrap_or_default();
        assert!(refused.starts_with("cannot resolve the dependency"), "{refused}");
    }

    #[test]
    fn a_failed_write_leaves_every_original_and_no_new_file() {
        // Codex 2's reproduction (X-1336): no space for the second replacement
        let work = work("fortis-migrate-space-");
        let (package, copy, edits) = edited(&work, &["src/a.ft", "src/b.ft", "project.yaml"]);
        let mut made = Vec::new();
        let mut make = |d: &Path, data: &[u8], m: &std::fs::Metadata| {
            if !made.is_empty() {
                return Err(std::io::Error::from_raw_os_error(28));
            }
            made.push(replacement(d, data, m)?);
            Ok(made[0].clone())
        };
        let refused = write_back_with(&package, &copy, &edits, &[], &mut make, &mut |a, b| std::fs::rename(a, b)).err().map(why);
        assert_eq!(refused.as_deref(), Some("writing the package: src/b.ft: No space left on device (os error 28)"));
        assert_eq!((read(&package.join("src/a.ft")), read(&package.join("src/b.ft"))), ("a".to_string(), "b".to_string()));
        assert_eq!(read(&package.join("project.yaml")), "name: shop\nversion: 1.0.0\n");
        assert!(!made[0].exists() && leftovers(&package).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn a_directory_that_refuses_the_new_file_leaves_every_original() {
        use std::os::unix::fs::PermissionsExt;
        let work = work("fortis-migrate-dir-");
        let (package, copy, edits) = edited(&work, &["src/a.ft", "tests/t.ft", "project.yaml"]);
        write(&package.join("tests/t.ft"), "t");
        std::fs::set_permissions(package.join("tests"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = write_back(&package, &copy, &edits, &[]).err().map(why);
        std::fs::set_permissions(package.join("tests"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // the superuser may write there: then all three are written, and the test says nothing more
        if let Some(refused) = refused {
            assert_eq!(refused, "writing the package: tests/t.ft: Permission denied (os error 13)");
            assert_eq!((read(&package.join("src/a.ft")), read(&package.join("tests/t.ft"))), ("a".to_string(), "t".to_string()));
            assert!(leftovers(&package).is_empty());
        }
    }

    #[test]
    fn a_rename_that_fails_part_way_names_the_files_changed() {
        let work = work("fortis-migrate-rename-");
        let (package, copy, edits) = edited(&work, &["src/a.ft", "src/b.ft", "project.yaml"]);
        let mut calls = 0;
        let mut rename = |a: &Path, b: &Path| {
            calls += 1;
            if calls == 2 { Err(std::io::Error::from_raw_os_error(5)) } else { std::fs::rename(a, b) }
        };
        let stopped = write_back_with(&package, &copy, &edits, &[], &mut replacement, &mut rename).err().map(why);
        assert_eq!(stopped.as_deref(), Some("partly: src/b.ft: Input/output error (os error 5); changed: [\"src/a.ft\"]; unchanged: [\"src/b.ft\", \"project.yaml\"]"));
        assert_eq!((read(&package.join("src/a.ft")), read(&package.join("src/b.ft"))), ("rewritten src/a.ft".to_string(), "b".to_string()));
        assert_eq!(read(&package.join("project.yaml")), "name: shop\nversion: 1.0.0\n");
        assert!(leftovers(&package).is_empty());
        // a first rename that fails has changed nothing
        let mut failing = |_: &Path, _: &Path| Err(std::io::Error::from_raw_os_error(5));
        let refused = write_back_with(&package, &copy, &edits[1..], &[], &mut replacement, &mut failing).err().map(why);
        assert_eq!(refused.as_deref(), Some("writing the package: src/b.ft: Input/output error (os error 5)"));
        assert!(leftovers(&package).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn a_replacement_is_a_new_file_with_the_original_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let work = work("fortis-migrate-mode-");
        let (package, copy, edits) = edited(&work, &["src/a.ft"]);
        std::fs::set_permissions(package.join("src/a.ft"), std::fs::Permissions::from_mode(0o640)).unwrap();
        let before = std::fs::metadata(package.join("src/a.ft")).unwrap();
        assert!(write_back(&package, &copy, &edits, &[]).is_ok());
        let after = std::fs::metadata(package.join("src/a.ft")).unwrap();
        assert_eq!((read(&package.join("src/a.ft")), after.mode() & 0o7777, after.uid(), after.nlink()), ("rewritten src/a.ft".to_string(), 0o640, before.uid(), 1));
        assert_ne!(after.ino(), before.ino());
        assert!(leftovers(&package).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn a_group_that_cannot_be_stopped_is_said() {
        // a group that is gone is stopped; any other failure is named in the refusal (X-1336)
        assert_eq!(kill_group(i32::MAX as u32), Ok(()));
        assert!(kill_group(u32::MAX).is_err());
        assert_eq!(past_deadline("check", 1, Ok(())).0, "check did not finish in 1 s");
        assert_eq!(past_deadline("check", 1, Err("Operation not permitted (os error 1)".into())).0,
                   "check did not finish in 1 s, and its process group was not stopped: Operation not permitted (os error 1)");
    }

    #[test]
    fn json_lines_are_the_records_of_the_text_lines() {
        // X-1338: each line is a record, whose text is the line `--format text` prints
        let record = |pairs: &[(&str, &str)]| Json::obj(pairs.iter().map(|(k, v)| (k.to_string(), Json::str(*v))));
        assert_eq!(render(&record(&[("kind", "migrate-plan"), ("package", "shop"), ("message", "no edition stated; migrating to edition 1")])), "shop: no edition stated; migrating to edition 1");
        assert_eq!(render(&record(&[("kind", "migrate-run"), ("package", "shop"), ("stage", "before"), ("message", "check passed")])), "  before: check passed");
        assert_eq!(render(&record(&[("kind", "migrate-edit"), ("package", "shop"), ("path", "src/a.ft"), ("edit", "rewritten by fmt")])), "  src/a.ft: rewritten by fmt");
        assert_eq!(render(&record(&[("kind", "migrate-result"), ("package", "shop"), ("status", "migrated"), ("message", "migrated to edition 1")])), "shop: migrated to edition 1");
        let plan = Json::obj([("kind", Json::str("migrate-plan")), ("package", Json::str("shop")), ("message", Json::str("m")), ("edition", number(None)), ("target", number(Some(1)))]);
        assert_eq!(plan.to_record_line(), r#"{"edition":null,"kind":"migrate-plan","message":"m","package":"shop","target":1}"#);
    }

    #[test]
    fn options_default_to_the_current_directory_and_the_vm() {
        assert_eq!(options(&[], &["vm"]), Ok(Options { directory: None, check: false, backends: vec!["vm"] }));
        let o = options(&args(&["shop", "--check", "--backends", "native,interpreter", "--format", "json"]), &["vm"]).unwrap();
        assert_eq!(o, Options { directory: Some("shop".into()), check: true, backends: vec!["interpreter", "native"] });
        assert_eq!(options(&args(&["--backends=vm"]), &["interpreter"]).unwrap().backends, vec!["vm"]);
        assert_eq!(options(&args(&["--format", "text", "shop"]), &["vm"]).unwrap().directory.as_deref(), Some("shop"));
    }

    #[test]
    fn options_refuse_what_migrate_does_not_take() {
        // a value of `--format` that is no format is refused, never taken for the directory's place (X-1327)
        for bad in [&["--backends", "jit"][..], &["--backends", "vm,vm"], &["--backends"], &["--write"], &["a", "b"],
                    &["--format", "/elsewhere/pkg"], &["--format"], &["pkg", "--format", "yaml"], &["--format", "--check"]] {
            assert!(options(&args(bad), &["vm"]).is_err(), "{bad:?}");
        }
        assert_eq!(options(&args(&["--format", "pkg"]), &["vm"]), Err("--format takes json or text, not pkg".into()));
    }

    #[test]
    fn the_target_is_the_next_edition_this_toolchain_knows() {
        let manifest = |extra: &[(&str, &str)]| {
            let mut m = vec![("name".to_string(), project::MValue::Str("shop".into()))];
            m.extend(extra.iter().map(|(k, v)| (k.to_string(), project::MValue::Str(v.to_string()))));
            m
        };
        assert_eq!(target(&manifest(&[])).unwrap(), ("no edition stated; migrating to edition 1".into(), Some(1)));
        assert_eq!(target(&manifest(&[("edition", "1")])).unwrap(), ("edition 1 is the latest; nothing to do".into(), None));
        let next = edition::with_test_edition(|| target(&manifest(&[("edition", "1")])).unwrap());
        assert_eq!(next, ("edition 1; migrating to edition 2".into(), Some(2)));
        assert!(target(&manifest(&[("edition", "7")])).is_err());
    }

    #[test]
    fn the_working_directory_is_new_private_and_unpredictable() {
        let (a, b) = (work("fortis-migrate-test-"), work("fortis-migrate-test-"));
        assert_ne!(a.0, b.0);
        assert!(a.0.is_dir() && a.0.file_name().unwrap().len() == "fortis-migrate-test-".len() + 16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a.0).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // a directory that exists is never taken over, and never removed
        let planted = std::env::temp_dir().join("fortis-migrate-planted-x");
        let _ = std::fs::create_dir(&planted);
        write(&planted.join("keep"), "keep");
        let c = work("fortis-migrate-planted-");
        assert_ne!(c.0, planted);
        assert!(planted.join("keep").is_file());
        let _ = std::fs::remove_dir_all(&planted);
        let gone = a.0.clone();
        drop(a);
        assert!(!gone.exists());
    }

    /// Run by the deadline test as a child process, never on its own.
    #[test]
    #[ignore]
    fn sleeps_past_a_deadline() {
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn a_run_is_captured_and_a_run_past_its_deadline_is_stopped() {
        let work = work("fortis-migrate-test-");
        let mut quick = Command::new(std::env::current_exe().unwrap());
        quick.arg("--list");
        let done = run_for(quick, "list", &work.0, 60).ok().unwrap();
        assert_eq!(done.code, Some(0));
        assert!(done.stdout.contains("sleeps_past_a_deadline"));
        let mut slow = Command::new(std::env::current_exe().unwrap());
        slow.args(["--ignored", "--exact", "migrate_cmd::tests::sleeps_past_a_deadline"]);
        let started = Instant::now();
        let refused = run_for(slow, "sleep", &work.0, 1).err().map(|r| r.0);
        assert_eq!(refused.as_deref(), Some("sleep did not finish in 1 s"));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// Whether a process is alive (`kill -0`).
    #[cfg(unix)]
    fn alive(pid: &str) -> bool {
        Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    #[test]
    #[cfg(unix)]
    fn a_deadline_ends_every_process_the_run_started() {
        let work = work("fortis-migrate-test-");
        let pid = work.0.join("pid");
        // a run that starts a descendant and waits for it past the deadline
        let script = format!("sleep 30 & echo $! > {}; wait", pid.display());
        let mut command = Command::new("sh");
        command.args(["-c", &script]);
        assert_eq!(run_for(command, "sleep", &work.0, 1).err().map(|r| r.0).as_deref(), Some("sleep did not finish in 1 s"));
        let child = std::fs::read_to_string(&pid).unwrap().trim().to_string();
        let until = Instant::now() + Duration::from_secs(10);
        while alive(&child) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(&child), "the run's descendant {child} outlived its deadline");
    }

    #[test]
    fn sources_are_the_package_modules_in_path_order() {
        let work = work("fortis-migrate-sources-");
        for f in ["src/b.ft", "src/a/z.ft", "tests/t.ft", "src/notes.txt", "other/x.ft"] {
            write(&work.0.join(f), "");
        }
        assert_eq!(sources(&work.0), vec!["src/a/z.ft", "src/b.ft", "tests/t.ft"]);
    }

    #[test]
    fn a_staged_copy_leaves_out_the_package_outputs() {
        let work = work("fortis-migrate-stage-");
        let package = work.0.join("from").join("shop");
        for f in ["project.yaml", "src/a.ft", "build/out", "target/x", ".git/HEAD", "src/build/kept.ft", "fortis.lock"] {
            write(&package.join(f), f);
        }
        let dependency = work.0.join("from").join("lib");
        for f in ["project.yaml", "src/l.ft", "fortis.lock"] {
            write(&dependency.join(f), f);
        }
        let copy = stage(&[package, dependency], &work.0.join("into")).ok().unwrap();
        assert_eq!(copy, work.0.join("into").join("shop"));
        assert!(copy.join("src/a.ft").is_file() && copy.join("src/build/kept.ft").is_file() && copy.join("fortis.lock").is_file());
        assert!(!copy.join("build").exists() && !copy.join("target").exists() && !copy.join(".git").exists());
        // a dependency's own lockfile is no part of the build (the package's alone pins it)
        assert!(work.0.join("into/lib/src/l.ft").is_file() && !work.0.join("into/lib/fortis.lock").exists());
    }

    #[test]
    #[cfg(unix)]
    fn a_staged_copy_holds_fresh_files_and_what_the_digest_reads() {
        use std::os::unix::fs::PermissionsExt;
        let work = work("fortis-migrate-stage-");
        let package = work.0.join("from").join("shop");
        write(&package.join("project.yaml"), "name: shop\nversion: 1.0.0\n");
        write(&package.join("src/a.ft"), "a");
        write(&work.0.join("elsewhere/x.ft"), "x");
        write(&work.0.join("elsewhere/dir/y.ft"), "y");
        std::os::unix::fs::symlink(work.0.join("elsewhere/x.ft"), package.join("src/x.ft")).unwrap();
        std::os::unix::fs::symlink(work.0.join("elsewhere/dir"), package.join("src/dir")).unwrap();
        for f in ["project.yaml", "src/a.ft"] {
            std::fs::set_permissions(package.join(f), std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let copy = stage(std::slice::from_ref(&package), &work.0.join("into")).ok().unwrap();
        // a file link gives its bytes, as the digest reads them; a directory link below a root is no module (4.1, 4.2)
        assert_eq!(std::fs::read_to_string(copy.join("src/x.ft")).unwrap(), "x");
        assert!(!std::fs::symlink_metadata(copy.join("src/x.ft")).unwrap().file_type().is_symlink());
        assert!(!copy.join("src/dir").exists());
        // the copy is this user's to rewrite, whatever the original's mode
        for f in ["project.yaml", "src/a.ft"] {
            assert_ne!(std::fs::metadata(copy.join(f)).unwrap().permissions().mode() & 0o200, 0, "{f}");
        }
        assert_eq!(fortis_names::lock::dir_digest(&copy).ok(), fortis_names::lock::dir_digest(&package).ok());
    }

    #[test]
    #[cfg(unix)]
    fn migrate_writes_only_regular_files_inside_the_package_through_no_link() {
        let work = work("fortis-migrate-dest-");
        let package = work.0.join("shop");
        let dependency = work.0.join("lib");
        write(&package.join("project.yaml"), "m");
        write(&package.join("src/a.ft"), "a");
        write(&dependency.join("src/util.ft"), "dependency");
        write(&work.0.join("outside.ft"), "outside");
        std::os::unix::fs::symlink(dependency.join("src/util.ft"), package.join("src/shared.ft")).unwrap();
        std::os::unix::fs::symlink(work.0.join("outside.ft"), package.join("src/out.ft")).unwrap();
        std::os::unix::fs::symlink(dependency.join("src"), package.join("tests")).unwrap();
        let dependencies = vec![dependency.clone()];
        let refused = |path: &str| destinations(&package, &[path.to_string()], &dependencies).err().map(|r| r.0).unwrap_or_default();
        assert!(refused("src/shared.ft").contains("reached through a link (src/shared.ft)"), "{}", refused("src/shared.ft"));
        assert!(refused("src/out.ft").contains("reached through a link"));
        assert!(refused("tests/util.ft").contains("reached through a link (tests)"));
        assert!(refused("src").contains("not a regular file"));
        assert!(refused("src/missing.ft").contains("os error"));
        // a package directory reached through a link of its own is the package: what lies below it is judged
        let named = work.0.join("named");
        std::os::unix::fs::symlink(&package, &named).unwrap();
        assert!(destinations(&named, &["src/a.ft".to_string()], &dependencies).is_ok());
        // a dependency's directory inside the package is never written
        assert!(destinations(&package, &["src/a.ft".to_string()], &[package.join("src")]).err().unwrap().0.contains("inside a dependency"));
        // nothing is written when any destination is refused
        let copy = work.0.join("copy");
        write(&copy.join("src/a.ft"), "rewritten");
        write(&copy.join("src/shared.ft"), "rewritten");
        let edits = vec![("src/a.ft".to_string(), String::new()), ("src/shared.ft".to_string(), String::new())];
        assert!(write_back(&package, &copy, &edits, &dependencies).is_err());
        assert_eq!(std::fs::read_to_string(package.join("src/a.ft")).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(dependency.join("src/util.ft")).unwrap(), "dependency");
        assert!(write_back(&package, &copy, &edits[..1], &dependencies).is_ok());
        assert_eq!(std::fs::read_to_string(package.join("src/a.ft")).unwrap(), "rewritten");
    }

    #[test]
    #[cfg(unix)]
    fn a_read_only_destination_is_refused_before_anything_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let work = work("fortis-migrate-dest-");
        let package = work.0.join("shop");
        write(&package.join("project.yaml"), "m");
        write(&package.join("src/a.ft"), "a");
        std::fs::set_permissions(package.join("project.yaml"), std::fs::Permissions::from_mode(0o444)).unwrap();
        let copy = work.0.join("copy");
        write(&copy.join("src/a.ft"), "rewritten");
        write(&copy.join("project.yaml"), "rewritten");
        let edits = vec![("src/a.ft".to_string(), String::new()), ("project.yaml".to_string(), String::new())];
        let refused = write_back(&package, &copy, &edits, &[]).err().map(why).unwrap_or_default();
        // the superuser may write a read-only file: then both are written, and the test says nothing more
        if !refused.is_empty() {
            assert!(refused.starts_with("project.yaml: Permission denied"), "{refused}");
            assert_eq!(std::fs::read_to_string(package.join("src/a.ft")).unwrap(), "a");
        }
    }
}
