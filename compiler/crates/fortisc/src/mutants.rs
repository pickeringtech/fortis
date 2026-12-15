//! `fortisc test --mutants TARGET [--mutants-min N] [--mutants-limit N]` (R29; X-852 to X-854): each mutant is
//! checked and tested by this command's own `test`, on a private copy of the target, as `fortis test --mutants`
//! does with the interpreter (interpreter/mutants.py). The mutants, verdicts and report are fortis_vm::mutants'.
use fortis_diag::paths::{canonical, shown};
use fortis_diag::Json;
use fortis_vm::mutants as m;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const JOBS: usize = 8;

/// The temporary directory, removed however the command ends.
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// (package directory, the file's path relative to it) for a file under a package's src/ or tests/, else None.
fn enclosing_package(path: &Path) -> Option<(PathBuf, String)> {
    let ap = canonical(path).ok()?;
    let mut d = ap.parent()?.to_path_buf();
    loop {
        if d.join("project.yaml").is_file() {
            for folder in ["src", "tests"] {
                if ap.starts_with(d.join(folder)) {
                    return Some((d.clone(), shown(ap.strip_prefix(&d).ok()?)));
                }
            }
            return None;
        }
        d = d.parent()?.to_path_buf();
    }
}

/// Every .ft file under `dir` (relative to `base`, `/`-separated): real directories only are entered, as Python's
/// os.walk enters them.
fn sources(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            sources(&path, base, out);
        } else if !path.is_dir() && path.extension().is_some_and(|x| x == "ft") {
            out.push((shown(path.strip_prefix(base).unwrap()), path));
        }
    }
}

/// What is copied and what is mutated: (package directory or None, the target inside a copy, and each (shown file,
/// path inside a copy, source path) to mutate). Program code is a package's src/; tests/ is test code.
#[allow(clippy::type_complexity)]
fn layout(target: &str) -> (Option<PathBuf>, String, Vec<(String, String, PathBuf)>) {
    let p = Path::new(target);
    if p.is_dir() {
        let pkg = canonical(p).unwrap_or_else(|_| p.to_path_buf());
        let mut found = Vec::new();
        sources(&pkg.join("src"), &pkg, &mut found);
        found.sort();
        let name = pkg.file_name().unwrap().to_string_lossy().into_owned();
        return (Some(pkg), name, found.into_iter().map(|(rel, path)| (rel.clone(), rel, path)).collect());
    }
    if let Some((pkg, rel)) = enclosing_package(p) {
        let name = pkg.file_name().unwrap().to_string_lossy().into_owned();
        let files = if rel.starts_with("tests/") { vec![] } else { vec![(rel.clone(), rel.clone(), canonical(p).unwrap())] };
        return (Some(pkg), format!("{name}/{rel}"), files);
    }
    let name = p.file_name().unwrap().to_string_lossy().into_owned();
    (None, name.clone(), vec![(target.to_string(), name, canonical(p).unwrap_or_else(|_| p.to_path_buf()))])
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() { copy_dir(&src, &dst)? } else { std::fs::copy(&src, &dst).map(|_| ())? }
    }
    Ok(())
}

/// Unix keeps dependency links; Windows copies them without requiring the symlink privilege.
fn link_or_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    { std::os::unix::fs::symlink(from, to) }
    #[cfg(not(unix))]
    { if from.is_dir() { copy_dir(from, to) } else { std::fs::copy(from, to).map(|_| ()) } }
}

/// The entries beside project.yaml, or the file, that hold a folder an application serves (`files:`, X-1366): copied, since a
/// link is never served.
fn served_folders<'a>(sources: impl Iterator<Item = &'a Path>) -> Vec<String> {
    sources.filter_map(|p| fortis_di::application::served_folder(&String::from_utf8_lossy(&std::fs::read(p).ok()?))).collect()
}

/// Copy a served folder with its links as links, so a folder that cannot be served is refused in the copy too.
fn copy_served(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (src, dst, kind) = (e.path(), to.join(e.file_name()), e.file_type()?);
        if kind.is_dir() {
            copy_served(&src, &dst)?;
        } else if kind.is_symlink() {
            link_or_copy(&std::fs::read_link(&src)?, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// A private copy for one worker: the package's project.yaml, src/, tests/ and the folder its application serves copied,
/// every other entry of the package linked, and the package's siblings (its dependencies) linked beside it.
fn workspace(tmp: &Path, i: usize, pkg: &Option<PathBuf>, target: &str) -> std::io::Result<PathBuf> {
    let w = tmp.join(format!("w{i}"));
    std::fs::create_dir_all(&w)?;
    let Some(pkg) = pkg else {
        std::fs::copy(target, w.join(Path::new(target).file_name().unwrap()))?;
        // a single file's snapshot files, beside it (LR 14, X-860)
        let snapshots = Path::new(target).parent().unwrap_or(Path::new(".")).join("snapshots");
        if snapshots.is_dir() {
            copy_dir(&snapshots, &w.join("snapshots"))?;
        }
        for e in served_folders(std::iter::once(Path::new(target))) {
            let from = Path::new(target).parent().unwrap_or(Path::new(".")).join(&e);
            if from.is_dir() {
                copy_served(&from, &w.join(e))?;
            }
        }
        return Ok(w);
    };
    let mut modules = Vec::new();
    sources(&pkg.join("src"), pkg, &mut modules);
    let served = served_folders(modules.iter().map(|(_, p)| p.as_path()));
    let name = pkg.file_name().unwrap();
    if let Some(parent) = pkg.parent() {
        for e in std::fs::read_dir(parent)?.flatten() {
            if e.file_name() != name {
                link_or_copy(&e.path(), &w.join(e.file_name()))?;
            }
        }
    }
    let copy = w.join(name);
    std::fs::create_dir_all(&copy)?;
    for e in std::fs::read_dir(pkg)?.flatten() {
        let (src, dst) = (e.path(), copy.join(e.file_name()));
        match e.file_name().to_str() {
            Some("project.yaml" | "src" | "tests") => {
                if src.is_dir() { copy_dir(&src, &dst)? } else { std::fs::copy(&src, &dst).map(|_| ())? }
            }
            Some(n) if src.is_dir() && served.iter().any(|s| s == n) => copy_served(&src, &dst)?,
            _ => link_or_copy(&src, &dst)?,
        }
    }
    Ok(w)
}

/// The environment of one `test` run: `FORTIS_TEST_STEPS=count` reports the steps the run took and its largest region
/// the budget does not count; a mutant's run gets its allowance in `FORTIS_TEST_ALLOWANCE`, which bounds the whole
/// run, and its regions' ceiling in `FORTIS_TEST_CEILING` (X-870, X-874, X-879).
fn run_env(cmd: &mut Command, allowance: Option<(&str, &str)>) {
    cmd.env("FORTIS_TEST_STEPS", "count").env_remove("FORTIS_TEST_ALLOWANCE").env_remove("FORTIS_TEST_CEILING");
    if let Some((a, c)) = allowance {
        cmd.env("FORTIS_TEST_ALLOWANCE", a).env("FORTIS_TEST_CEILING", c);
    }
}

/// One `test` run in workspace `w`: (exit status, None when it ran out of time; stdout; stderr; how long it took).
/// `allowance` is a mutant's allowance and regions' ceiling; None for the unmutated run (X-870, X-874, X-879).
fn run_tests(w: &Path, target: &str, args: &[String], timeout: Option<Duration>, coverage: bool, allowance: Option<(&str, &str)>) -> (Option<i32>, String, String, Duration) {
    let start = Instant::now();
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    run_env(&mut cmd, allowance);
    cmd.current_dir(w).args(["test", target, "--format", "json"]);
    if coverage {
        cmd.arg("--coverage");
    }
    let Ok(mut child) = cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else {
        return (Some(2), String::new(), "cannot start the test run".into(), start.elapsed());
    };
    let drain = |mut s: Box<dyn Read + Send>| std::thread::spawn(move || { let mut t = String::new(); let _ = s.read_to_string(&mut t); t });
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().or(Some(3)),
            Ok(None) if timeout.is_some_and(|t| start.elapsed() > t) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break Some(3),
        }
    };
    (code, out.join().unwrap_or_default(), err.join().unwrap_or_default(), start.elapsed())
}

/// {shown file: {line: hit}} from the coverage records of the unmutated run.
fn covered_lines(stdout: &str) -> BTreeMap<String, BTreeMap<i64, bool>> {
    let mut out: BTreeMap<String, BTreeMap<i64, bool>> = BTreeMap::new();
    for line in stdout.lines().filter(|l| l.starts_with('{')) {
        let Ok(r) = Json::parse(line) else { continue };
        if r.get("kind").and_then(Json::as_str) != Some("coverage") || r.get("module").and_then(Json::as_str) == Some("total") {
            continue;
        }
        let lines = out.entry(r.get("file").and_then(Json::as_str).unwrap_or_default().to_string()).or_default();
        for h in r.get("line_hits").and_then(Json::as_arr).cloned().unwrap_or_default() {
            let (Some(n), Some(hit)) = (h.get("line").and_then(Json::as_i64), h.get("hit").and_then(Json::as_bool)) else { continue };
            let was = lines.get(&n).copied().unwrap_or(false);
            lines.insert(n, was || hit);
        }
    }
    out
}

/// exit 0; 1 when the tests fail before mutation or the score is below --mutants-min; 2 for an invalid invocation
pub fn main(args: &[String], as_json: bool) -> ExitCode {
    let command = "fortisc test";
    let ((_, minimum, limit), rest) = match m::options(args) {
        Ok(o) => o,
        Err(e) => { eprintln!("{command}: {e}"); return ExitCode::from(2); }
    };
    if let Some(refused) = rest.iter().find(|a| m::REFUSED.contains(&a.as_str())) {
        eprintln!("{command}: --mutants cannot be combined with {refused}");
        return ExitCode::from(2);
    }
    let (mut targets, mut forwarded) = (Vec::new(), Vec::new());
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if a == "--format" {
            it.next();
        } else if m::VALUED.contains(&a.as_str()) {
            forwarded.push(a.clone());
            forwarded.push(it.next().cloned().unwrap_or_default());
        } else if a.starts_with("--") {
            forwarded.push(a.clone());
        } else {
            targets.push(a.clone());
        }
    }
    if targets.len() != 1 {
        eprintln!("{command}: --mutants takes one file or package");
        return ExitCode::from(2);
    }
    let target = &targets[0];
    if !Path::new(target).exists() {
        eprintln!("{command}: {target}: no such file or directory");
        return ExitCode::from(2);
    }
    let (pkg, inside, files) = layout(target);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let scratch = Scratch(std::env::temp_dir().join(format!("fortis-mutants-{}-{nanos}", std::process::id())));
    let mut texts = BTreeMap::new();
    let mut mutants = Vec::new();
    let mut rels = Vec::new();
    for (shown, rel, path) in &files {
        let src = crate::read_source_or_exit(path);
        // a module that does not parse: the unmutated run reports it
        for mu in m::enumerate_source(&src, shown).unwrap_or_default() {
            mutants.push(mu);
            rels.push(rel.clone());
        }
        texts.insert(rel.clone(), src);
    }
    let keep = m::limited((0..mutants.len()).collect(), limit);
    let mutants: Vec<m::Mutant> = keep.iter().map(|i| mutants[*i].clone()).collect();
    let rels: Vec<String> = keep.iter().map(|i| rels[*i].clone()).collect();
    let base = match workspace(&scratch.0, 0, &pkg, target) {
        Ok(w) => w,
        Err(e) => { eprintln!("{command}: cannot copy {target}: {e}"); return ExitCode::from(2); }
    };
    let (code, out, err, took) = run_tests(&base, &inside, &forwarded, None, true, None);
    if code != Some(0) {
        if as_json {
            print!("{out}");
            eprint!("{err}");
        }
        eprintln!("{command}: the tests do not pass before any mutation; run `{command} {target}` and fix them first");
        return ExitCode::from(1);
    }
    let coverage = covered_lines(&out);
    // a backstop only: the step allowance below ends every runaway mutant alike, so load never decides a verdict (D-1069)
    let timeout = Duration::from_millis(m::mutant_millis(took.as_millis().min(u64::MAX as u128) as u64));
    // a mutant's whole run may take twice the steps the unmutated run took, plus a margin: one that never ends
    // runs out of them, on every runner alike, well before the time limit (X-870)
    let allowance = m::mutant_steps(m::steps_taken(&err)).to_string();
    // and each region the budget does not count twice the unmutated run's largest, plus the margin (X-879)
    let ceiling = m::mutant_ceiling(m::region_taken(&err)).to_string();
    let allowance = (allowance.as_str(), ceiling.as_str());
    let mut statuses: Vec<Option<&'static str>> = vec![None; mutants.len()];
    let mut pending = Vec::new();
    for (i, mu) in mutants.iter().enumerate() {
        // coverage names a package's module relative to the package, and a standalone module by its file name
        if coverage.get(&rels[i]).and_then(|l| l.get(&(mu.line as i64))) == Some(&false) {
            statuses[i] = Some("no-coverage");
        } else {
            pending.push(i);
        }
    }
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(JOBS).min(pending.len());
    let mut spaces = vec![base];
    for k in 1..workers {
        match workspace(&scratch.0, k, &pkg, target) {
            Ok(w) => spaces.push(w),
            Err(e) => { eprintln!("{command}: cannot copy {target}: {e}"); return ExitCode::from(2); }
        }
    }
    let work = Mutex::new(pending.into_iter().rev().collect::<Vec<_>>());
    let results = Mutex::new(statuses);
    std::thread::scope(|s| {
        for w in spaces.iter().take(workers.max(1)) {
            let (work, results, mutants, rels, texts, pkg, inside, forwarded) = (&work, &results, &mutants, &rels, &texts, &pkg, &inside, &forwarded);
            s.spawn(move || loop {
                let Some(i) = work.lock().unwrap().pop() else { break };
                let rel = &rels[i];
                let path = match pkg { Some(p) => w.join(p.file_name().unwrap()).join(rel), None => w.join(rel) };
                let written = m::apply(&texts[rel], &mutants[i]).ok().filter(|text| std::fs::write(&path, text).is_ok());
                let verdict = if written.is_some() {
                    let (code, out, _, _) = run_tests(w, inside, forwarded, Some(timeout), false, Some(allowance));
                    let _ = std::fs::write(&path, &texts[rel]);
                    m::classify(code, &out)
                } else {
                    "stillborn"
                };
                results.lock().unwrap()[i] = Some(verdict);
            });
        }
    });
    let statuses: Vec<&str> = results.into_inner().unwrap().into_iter().map(|s| s.unwrap_or("stillborn")).collect();
    let records: Vec<Json> = mutants.iter().zip(&statuses).map(|(mu, s)| m::record(mu, s)).collect();
    let total = m::summary(&statuses);
    if as_json {
        for r in records.iter().chain(std::iter::once(&total)) {
            println!("{}", r.to_record_line());
        }
    } else {
        println!("{}", m::text(&records, &total));
    }
    let (detected, killable) = m::score(&m::counts(&statuses));
    drop(scratch);
    if m::below(minimum, detected, killable) { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn linked_or_copied_worker_keeps_dependencies_and_private_sources() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../build")
            .join(format!("mutants-portable-{}", std::process::id()));
        let scratch = Scratch(base.clone());
        let app = base.join("packages/app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("project.yaml"), "name: app\n").unwrap();
        std::fs::write(app.join("src/main.ft"), "func main() {}\n").unwrap();
        std::fs::create_dir_all(base.join("packages/dep")).unwrap();
        std::fs::write(base.join("packages/dep/project.yaml"), "name: dep\n").unwrap();
        std::fs::write(app.join("asset.txt"), "asset").unwrap();
        let w = workspace(&base.join("workers"), 0, &Some(app.clone()), "app").unwrap();
        assert_eq!(std::fs::read_to_string(w.join("dep/project.yaml")).unwrap(), "name: dep\n");
        assert_eq!(std::fs::read_to_string(w.join("app/asset.txt")).unwrap(), "asset");
        std::fs::write(w.join("app/src/main.ft"), "changed").unwrap();
        assert_eq!(std::fs::read_to_string(app.join("src/main.ft")).unwrap(), "func main() {}\n");
        drop(scratch);
    }

    fn env(allowance: Option<(&str, &str)>) -> Vec<(String, Option<String>)> {
        let mut cmd = Command::new("true");
        run_env(&mut cmd, allowance);
        let show = |v: Option<&OsStr>| v.map(|v| v.to_string_lossy().into_owned());
        let mut out: Vec<_> = cmd.get_envs().map(|(k, v)| (k.to_string_lossy().into_owned(), show(v))).collect();
        out.sort();
        out
    }

    #[test]
    fn a_mutants_allowance_has_its_own_variable_and_the_unmutated_run_counts() {
        // X-874: the allowance never travels in FORTIS_TEST_STEPS, so the regions' ceilings stay the case limit
        // X-879: a mutant's regions' ceiling has its own variable too
        let count = ("FORTIS_TEST_STEPS".to_string(), Some("count".to_string()));
        let var = |k: &str, v: Option<&str>| (k.to_string(), v.map(str::to_string));
        assert_eq!(env(None), vec![var("FORTIS_TEST_ALLOWANCE", None), var("FORTIS_TEST_CEILING", None), count.clone()]);
        assert_eq!(env(Some(("10002", "10040"))), vec![var("FORTIS_TEST_ALLOWANCE", Some("10002")), var("FORTIS_TEST_CEILING", Some("10040")), count]);
        assert_eq!((m::region_taken("fortis-test-steps: 9\nfortis-test-region: 20\n"), m::region_taken("")), (20, 0));
        assert_eq!((m::mutant_ceiling(20), m::mutant_ceiling(0), m::mutant_ceiling(4_000_000)), (10_040, 10_000, 5_000_000));
    }
}
