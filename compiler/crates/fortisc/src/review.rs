//! `fortisc review OLD NEW` and `fortisc review BASE` (v0.9 R5, R6; PROG-PRD-04, -42; X-347): the review view, and
//! `fortisc view --review PATH` (fortis_view::review).
//!
//! The review view leads with what a change does to the guarantees, as `fortisc diff` reports them (authority first),
//! then shows each changed file's lines as a unified diff with its markers painted. `--explain` adds the checker's
//! reason for each change. The records come from `fortisc diff OLD NEW --format json`, run as a separate process so
//! that the view depends only on the published record shape, or from a file of those records (`--records FILE`).
//!
//! On a terminal it prints the view. With `--format json` (or `--json`), or when standard output is not a terminal,
//! it prints the diff's records unchanged, as the batch tool does (PROG-DIA-07, PROG-PRD-52); `--format text` (or
//! `--plain`) prints the view without colour.
//!
//! `fortisc review BASE` reviews the package that holds the current directory (the nearest `project.yaml`): its
//! working tree, uncommitted edits included, against its content at the git revision BASE. BASE's files are read
//! with git into a temporary directory, which is removed when the command ends (X-1204); so its records name each
//! file as the view does, NEW's by its path in the package and BASE's as `BASE:path` (D-1737).
//!
//! Exit status: 0 when both versions check, whether or not anything changed; 1 when either does not (its records are
//! printed); 2 for an invalid invocation (Programme 9.2); 4 when the diff's output is not records the view can read.

use std::collections::BTreeSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use fortis_diag::paths::{canonical, joined, shown};
use fortis_diag::{Json, Record};
use fortis_view::review::{self as rv, Style};

/// How the command prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    /// The diff's records, JSON lines.
    Records,
    /// The view, without colour.
    Text,
    /// The view, coloured for a terminal.
    Terminal,
}

/// What is compared: two paths, or the current package against a git revision.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sides {
    Paths(String, String),
    Base(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    sides: Sides,
    explain: bool,
    records: Option<String>,
    output: Output,
}

const USAGE: &str = "usage: fortisc review OLD NEW | BASE [--explain] [--records FILE] [--format json|text | --json | --plain]";

/// The options of `review`; `tty` is whether standard output is a terminal.
fn parse_args(args: &[String], tty: bool) -> Result<Options, String> {
    let (mut explain, mut records, mut format, mut positional) = (false, None, None::<&str>, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--explain" => explain = true,
            "--json" => format = Some("json"),
            "--plain" => format = Some("text"),
            "--format" | "--records" => {
                let Some(v) = it.next() else { return Err(format!("{a} needs a value")) };
                if a == "--records" {
                    records = Some(v.clone());
                } else if v == "json" || v == "text" {
                    format = Some(if v == "json" { "json" } else { "text" });
                } else {
                    return Err(format!("--format is json or text, not `{v}`"));
                }
            }
            "--" => positional.extend(it.by_ref().cloned()),
            flag if flag.starts_with("--") => return Err(format!("unknown option `{flag}`")),
            _ => positional.push(a.clone()),
        }
    }
    let sides = match positional.as_slice() {
        [base] => Sides::Base(base.clone()),
        [old, new] => Sides::Paths(old.clone(), new.clone()),
        _ => return Err("expected OLD NEW (two files or two package directories) or BASE (a git revision)".into()),
    };
    let output = match format {
        Some("json") => Output::Records,
        Some(_) => Output::Text,
        None if tty => Output::Terminal,
        None => Output::Records,
    };
    Ok(Options { sides, explain, records, output })
}

/// A temporary directory, removed with everything in it when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir, String> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!("fortis-review-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|e| format!("cannot create {}: {e}", shown(&dir)))?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// git in `dir`, without the programs that a repository's own configuration can have it run while it reads: the watcher that
/// `ls-files` would ask for changes (`core.fsmonitor`) and hooks (D-2430). Nothing here shows a diff or a page, so git starts no
/// pager, diff program or text converter. What is left is what any git command there has: a repository that came with its
/// `.git` folder and calls itself a partial clone can have git fetch an object that it lacks, by its own settings.
fn git_command(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-C"]).arg(dir);
    c
}

/// `git -C dir ARGS`: its standard output, or its first line of complaint.
fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = git_command(dir).args(args).stdin(Stdio::null()).output().map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let said = String::from_utf8_lossy(&out.stderr);
        Err(said.lines().next().unwrap_or("git failed").trim().to_string())
    }
}

/// The nearest directory at or above `from` that holds a `project.yaml`.
fn package_root(from: &Path) -> Option<PathBuf> {
    from.ancestors().find(|d| d.join("project.yaml").is_file()).map(Path::to_path_buf)
}

/// Write the regular files under `rel` (relative to the repository's top) at `commit` into `into`, at the same
/// relative paths. Symbolic links and submodules are left out: a package's sources are regular files (LR 4.1).
/// Returns the paths written, relative to the top.
fn extract(top: &Path, commit: &str, rel: &str, into: &Path) -> Result<Vec<String>, String> {
    let spec = if rel.is_empty() { ".".to_string() } else { rel.to_string() };
    let listing = git(top, &["ls-tree", "-r", "-z", "--full-tree", commit, "--", &spec])?;
    let mut blobs: Vec<(String, String)> = Vec::new();
    for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let fields: Vec<&str> = meta.split(' ').collect();
        if let [mode, "blob", object] = fields.as_slice() {
            if *mode == "100644" || *mode == "100755" {
                blobs.push((object.to_string(), path.to_string()));
            }
        }
    }
    if blobs.is_empty() {
        return Ok(vec![]);
    }
    let mut child = git_command(top)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("git cat-file: no input")?;
    let request: String = blobs.iter().map(|(o, _)| format!("{o}\n")).collect();
    // written from another thread, so a full output pipe never blocks the request
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(request.as_bytes());
    });
    let mut bytes = Vec::new();
    child.stdout.take().ok_or("git cat-file: no output")?.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let _ = writer.join();
    let _ = child.wait();
    let mut at = 0usize;
    let mut written = Vec::new();
    for (object, path) in &blobs {
        let end = bytes[at..].iter().position(|b| *b == b'\n').ok_or("git cat-file: short output")? + at;
        let header = String::from_utf8_lossy(&bytes[at..end]).to_string();
        let size: usize = header.rsplit(' ').next().and_then(|s| s.parse().ok()).ok_or_else(|| format!("git cat-file: `{header}` for {object}"))?;
        let body = bytes.get(end + 1..end + 1 + size).ok_or("git cat-file: short output")?;
        let target = into.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", shown(&parent)))?;
        }
        std::fs::write(&target, body).map_err(|e| format!("cannot write {}: {e}", shown(&target)))?;
        written.push(path.clone());
        at = end + 1 + size + 1;
    }
    Ok(written)
}

/// The two sides of `review BASE`: the package at BASE, read into a temporary directory with the packages it
/// depends on (found beside it, as `fortisc check` finds them), and the package in the working tree.
struct Base {
    _temp: TempDir,
    old: PathBuf,
    new: PathBuf,
    /// the files of the package at BASE, relative to the package
    old_files: Vec<String>,
    /// what the reader sees for the old side's root: `BASE:path/of/package`
    label: String,
}

fn base_sides(rev: &str) -> Result<Base, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let package = package_root(&cwd).ok_or("no project.yaml at or above the current directory: run `review BASE` inside a package, or give OLD NEW")?;
    let top = String::from_utf8_lossy(&git(&package, &["rev-parse", "--show-toplevel"]).map_err(|e| format!("not in a git working tree: {e}"))?).trim().to_string();
    let top = PathBuf::from(top);
    let commit = git(&package, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).map_err(|_| format!("`{rev}` is not a git revision"))?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    let real_package = canonical(&package).map_err(|e| e.to_string())?;
    let real_top = canonical(&top).map_err(|e| e.to_string())?;
    let rel_path = real_package.strip_prefix(&real_top).map_err(|_| "the package is outside its git working tree".to_string())?;
    let rel = joined(&rel_path);
    let temp = TempDir::new()?;
    let files = extract(&top, &commit, &rel, &temp.0)?;
    if !files.iter().any(|f| f == &join(&rel, "project.yaml")) {
        return Err(format!("the package has no project.yaml at `{rev}`"));
    }
    // the dependencies, from the directory beside the package, as LR 4.1 finds them; standard packages need none
    let parent = rel.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_string());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut todo = vec![temp.0.join(&rel)];
    while let Some(dir) = todo.pop() {
        let Ok(p) = fortis_names::project::Package::load(&dir) else { continue };
        for (dep, ver) in p.dependencies {
            if fortis_names::compat::is_standard(&dep) {
                continue;
            }
            for name in [format!("{dep}@{ver}"), dep.clone()] {
                let at = join(&parent, &name);
                if !rel.is_empty() && seen.insert(at.clone()) && !extract(&top, &commit, &at, &temp.0)?.is_empty() {
                    todo.push(temp.0.join(&at));
                    break;
                }
            }
        }
    }
    let old_files = files.iter().filter_map(|f| if rel.is_empty() { Some(f.clone()) } else { f.strip_prefix(&format!("{rel}/")).map(str::to_string) }).collect();
    let label = if rel.is_empty() { format!("{rev}:") } else { format!("{rev}:{rel}/") };
    Ok(Base { old: temp.0.join(&rel), new: package, _temp: temp, old_files, label })
}

fn join(a: &str, b: &str) -> String {
    if a.is_empty() { b.to_string() } else { format!("{a}/{b}") }
}

/// The files of a directory, relative to it, as `/`-separated paths: hidden entries and build output are left out.
fn walk(dir: &Path) -> Vec<String> {
    fn go(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "build" || name == "target" {
                continue;
            }
            let Ok(kind) = e.file_type() else { continue };
            let path = join(rel, &name);
            if kind.is_dir() {
                go(&e.path(), &path, out);
            } else if kind.is_file() {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, "", &mut out);
    out
}

/// The files of the working tree's package that git would show: tracked and untracked, less what it ignores.
fn worktree_files(package: &Path) -> Vec<String> {
    match git(package, &["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "."]) {
        Ok(out) => {
            let mut files: Vec<String> = out
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).to_string())
                .filter(|p| package.join(p).is_file())
                .collect();
            files.sort();
            files.dedup();
            files
        }
        Err(_) => walk(package),
    }
}

/// The records of the change: from `--records FILE`, or from `fortisc diff`. An `Err` carries the exit status and
/// what to print: the diff's own records when a version does not check.
fn diff_records(old: &Path, new: &Path, opts: &Options) -> Result<String, (u8, String, String)> {
    if let Some(file) = &opts.records {
        return std::fs::read_to_string(file).map_err(|e| (2, String::new(), format!("fortisc review: cannot read {file}: {e}")));
    }
    let me = std::env::current_exe().map_err(|e| (4, String::new(), format!("fortisc review: {e}")))?;
    let mut cmd = Command::new(me);
    cmd.arg("diff").arg(old).arg(new).args(["--format", "json"]);
    if opts.explain {
        cmd.arg("--explain");
    }
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| (4, String::new(), format!("fortisc review: cannot run fortisc diff: {e}")))?;
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string());
    match out.status.code() {
        Some(0) => Ok(stdout),
        Some(code) => Err((u8::try_from(code).unwrap_or(4), stdout, stderr)),
        None => Err((4, stdout, format!("{stderr}fortisc review: fortisc diff was stopped by a signal\n"))),
    }
}

/// A record with every `file` in it (its own, `old`'s and each `explain`'s) written by `shown`.
fn rewrite_paths(record: Json, shown: &dyn Fn(&str) -> String) -> Json {
    match record {
        Json::Obj(map) => Json::Obj(map.into_iter().map(|(k, v)| {
            let v = match (k.as_str(), v) {
                // a guarantee's place, and a summary's two roots
                ("file" | "old" | "new", Json::Str(p)) => Json::Str(Some(shown(&p)).filter(|s| !s.is_empty()).unwrap_or_else(|| ".".into())),
                (_, v @ (Json::Obj(_) | Json::Arr(_))) => rewrite_paths(v, shown),
                (_, v) => v,
            };
            (k, v)
        }).collect()),
        Json::Arr(items) => Json::Arr(items.into_iter().map(|i| rewrite_paths(i, shown)).collect()),
        other => other,
    }
}

/// Text to standard output; a reader that has gone away ends the output quietly.
fn print(text: &str) {
    let _ = std::io::stdout().write_all(text.as_bytes());
}

/// A file's text, or `None` when it is absent or not UTF-8.
fn text_of(path: &Path) -> Option<String> {
    std::fs::read(path).ok().and_then(|b| String::from_utf8(b).ok())
}

/// `fortisc review ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String]) -> ExitCode {
    let opts = match parse_args(args, std::io::stdout().is_terminal()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("fortisc review: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // the two roots, the files to compare and what the reader sees for the old root
    let base;
    let (old, new, old_label, pairs): (PathBuf, PathBuf, String, Vec<(String, Option<PathBuf>, Option<PathBuf>)>) = match &opts.sides {
        Sides::Paths(o, n) => {
            let (op, np) = (PathBuf::from(o), PathBuf::from(n));
            let (Ok(om), Ok(nm)) = (std::fs::metadata(&op), std::fs::metadata(&np)) else {
                eprintln!("fortisc review: {} does not exist\n{USAGE}", if op.exists() { n } else { o });
                return ExitCode::from(2);
            };
            if om.is_dir() != nm.is_dir() {
                eprintln!("fortisc review: OLD and NEW must both be files or both be package directories");
                return ExitCode::from(2);
            }
            if om.is_dir() {
                let (of, nf) = (walk(&op), walk(&np));
                let all: BTreeSet<String> = of.iter().chain(nf.iter()).cloned().collect();
                let pairs = all.into_iter().map(|f| (f.clone(), of.contains(&f).then(|| op.join(&f)), nf.contains(&f).then(|| np.join(&f)))).collect();
                (op.clone(), np.clone(), format!("{}/", shown(o).trim_end_matches('/')), pairs)
            } else {
                let name = np.file_name().map_or(n.clone(), |s| s.to_string_lossy().to_string());
                let parent = |p: &Path| p.parent().filter(|x| !x.as_os_str().is_empty()).map_or(PathBuf::from("."), Path::to_path_buf);
                let label = op.parent().filter(|x| !x.as_os_str().is_empty()).map_or(String::new(), |x| format!("{}/", shown(&x)));
                (parent(&op), parent(&np), label, vec![(name, Some(op.clone()), Some(np.clone()))])
            }
        }
        Sides::Base(rev) => {
            base = match base_sides(rev) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("fortisc review: {e}");
                    return ExitCode::from(2);
                }
            };
            let nf = worktree_files(&base.new);
            let all: BTreeSet<String> = base.old_files.iter().chain(nf.iter()).cloned().collect();
            let pairs = all.into_iter().map(|f| (f.clone(), base.old_files.contains(&f).then(|| base.old.join(&f)), nf.contains(&f).then(|| base.new.join(&f)))).collect();
            (base.old.clone(), base.new.clone(), base.label.clone(), pairs)
        }
    };
    let (diff_old, diff_new) = match &opts.sides {
        Sides::Paths(o, n) => (PathBuf::from(o), PathBuf::from(n)),
        Sides::Base(_) => (old.clone(), new.clone()),
    };
    let text = match diff_records(&diff_old, &diff_new, &opts) {
        Ok(t) => t,
        Err((code, stdout, stderr)) => {
            eprint!("{stderr}");
            if code == 1 {
                // a version does not check: its records, as the batch tool prints them
                for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
                    let record = Json::parse(line).ok().and_then(|j| Record::from_json(&j));
                    match record {
                        Some(r) if opts.output != Output::Records => print(&format!("{}\n", r.render_text())),
                        _ => print(&format!("{line}\n")),
                    }
                }
            } else {
                print(&stdout);
            }
            return ExitCode::from(code);
        }
    };
    let records = match rv::parse_records(&text) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("fortisc review: the diff's records: {e}");
            return ExitCode::from(if opts.records.is_some() { 2 } else { 4 });
        }
    };
    let (real_old, real_new) = (canonical(&old).ok(), canonical(&new).ok());
    // what the reader sees for a record's path: relative to NEW's root, or OLD's root behind its label
    let shown = |p: &str| -> String {
        let real = canonical(p).ok();
        let under = |root: &Option<PathBuf>| real.as_ref().zip(root.as_ref()).and_then(|(r, root)| r.strip_prefix(root).ok().map(fortis_diag::paths::shown));
        if let Some(rel) = under(&real_new) {
            return rel;
        }
        if let Some(rel) = under(&real_old) {
            return format!("{old_label}{rel}");
        }
        p.to_string()
    };
    if opts.output == Output::Records {
        // BASE's files are read into a directory removed when the command ends, so in the BASE form every path is
        // written as the view writes it: NEW's relative to the package, BASE's as `BASE:path` (D-1737); two paths
        // are the diff's own paths, as given
        let lines = text.lines().filter(|l| !l.trim().is_empty());
        let out: String = match &opts.sides {
            Sides::Base(_) => lines.map(|l| match Json::parse(l) {
                Ok(j) => format!("{}\n", rewrite_paths(j, &shown).to_record_line()),
                Err(_) => format!("{l}\n"),
            }).collect(),
            Sides::Paths(..) => lines.map(|l| format!("{l}\n")).collect(),
        };
        print(&out);
        return ExitCode::SUCCESS;
    }
    let style = Style { color: opts.output == Output::Terminal, explain: opts.explain };
    let mut out = rv::guarantees(&records, style, &shown);
    for (name, o, n) in &pairs {
        let (ot, nt) = (o.as_deref().map(text_of), n.as_deref().map(text_of));
        let header = match (o, n) {
            (None, _) => format!("{name} (new file)"),
            (_, None) => format!("{name} (deleted)"),
            _ => name.clone(),
        };
        let (ot, nt) = match (ot, nt) {
            (Some(None), _) | (_, Some(None)) => {
                if std::fs::read(o.as_deref().unwrap_or(Path::new(""))).ok() != std::fs::read(n.as_deref().unwrap_or(Path::new(""))).ok() {
                    out.push(String::new());
                    out.push(format!("{header}: not UTF-8 text, and it differs"));
                }
                continue;
            }
            (ot, nt) => (ot.flatten().unwrap_or_default(), nt.flatten().unwrap_or_default()),
        };
        if o.is_some() && n.is_some() && ot == nt {
            continue;
        }
        let ft = name.ends_with(".ft");
        let (op, np) = (ft.then(|| fortis_view::parse(&ot)).flatten(), ft.then(|| fortis_view::parse(&nt)).flatten());
        let mut old_side = rv::Side::new(&ot, op.as_ref());
        let mut new_side = rv::Side::new(&nt, np.as_ref());
        // each version's coerced arguments, as the view marks them (LR 8.5; D-3002)
        if let (Some(path), Some(src)) = (o.as_deref(), op.as_ref()) {
            add_coerced(&mut old_side.markers, path, &ot, src);
        }
        if let (Some(path), Some(src)) = (n.as_deref(), np.as_ref()) {
            add_coerced(&mut new_side.markers, path, &nt, src);
        }
        if let (Some(path), Ok(toks)) = (o, fortis_syntax::lexer::lex(&ot)) {
            let real = canonical(&path).ok();
            let this = |f: &str| canonical(f).ok() == real && real.is_some();
            old_side.weakened = rv::weakened_words(&records.changes, &this, &toks);
        }
        let hunks = rv::line_diff(&old_side.lines, &new_side.lines, 3);
        if hunks.is_empty() {
            continue;
        }
        out.push(String::new());
        out.extend(rv::hunk_lines(&header, &hunks, &old_side, &new_side, style));
    }
    print(&out.iter().map(|l| format!("{l}\n")).collect::<String>());
    ExitCode::SUCCESS
}

/// A version's arguments that a coercion converts (LR 8.5; D-3002), checked in the package the file is a module of,
/// added to its markers in source order.
fn add_coerced(marks: &mut Vec<rv::Marker>, path: &Path, text: &str, src: &fortis_view::Source) {
    let file = fortis_diag::paths::shown(path);
    marks.extend(fortis_view::coercion_markers(text, src, &file, crate::package_dir_of(path).as_deref()));
    marks.sort_by_key(|m| (m.line, m.column));
}

/// `fortisc view --review PATH...`: each file's markers, routine ones dimmed and exceptional ones highlighted
/// (PROG-PRD-04); `args` are the view's arguments, `--review` among them. Highlighted on a terminal, plain text
/// otherwise, JSON lines with `--json`: `fortis view`'s `line` records, each with its `markers`.
pub fn view(args: &[String]) -> ExitCode {
    let (mut json, mut plain, mut files) = (false, false, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--review" => {}
            "--json" => json = true,
            "--plain" => plain = true,
            "--format" => match it.next().map(String::as_str) {
                Some("json") => json = true,
                Some("text") => plain = true,
                other => {
                    eprintln!("fortisc view --review: --format is json or text, not `{}`", other.unwrap_or(""));
                    return ExitCode::from(2);
                }
            },
            flag if flag.starts_with("--") => {
                eprintln!("fortisc view --review: `{flag}` does not go with --review\nusage: fortisc view --review [--json | --plain] PATH|GLOB...");
                return ExitCode::from(2);
            }
            _ => files.push(a.clone()),
        }
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for f in &files {
        crate::view_paths(f, &mut paths);
    }
    if paths.is_empty() {
        eprintln!("fortisc view --review: no .ft files match");
        return ExitCode::from(2);
    }
    let style = Style { color: std::io::stdout().is_terminal() && !json && !plain, explain: false };
    let mut unparsed = 0;
    for p in &paths {
        if let Some(record) = crate::path_refusal(p) {
            crate::emit_records(&[record], json);
            return ExitCode::FAILURE;
        }
        let shown = fortis_diag::paths::shown(p);
        let text = crate::read_source_or_exit(p);
        let marks = match fortis_view::parse(&text) {
            Some(src) => {
                let mut marks = rv::markers(&src);
                add_coerced(&mut marks, p, &text, &src);
                marks
            }
            None => {
                eprintln!("{shown}: does not parse, so its markers are not shown; `fortisc check` reports why");
                unparsed += 1;
                vec![]
            }
        };
        let mut out = String::new();
        if json {
            for l in fortis_view::lines(&text) {
                out.push_str(&rv::marker_line_json(&shown, &l, &marks));
                out.push('\n');
            }
        } else {
            if paths.len() > 1 {
                let title = format!("=== {shown}");
                out.push_str(&if style.color { format!("\u{1b}[1m{title}\u{1b}[0m\n") } else { format!("{title}\n") });
            }
            for l in rv::marker_view(&text, &marks, style) {
                out.push_str(&l);
                out.push('\n');
            }
        }
        print(&out);
    }
    if unparsed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_two_forms_and_their_outputs() {
        let o = parse_args(&args(&["old", "new", "--explain"]), true).unwrap();
        assert_eq!(o, Options { sides: Sides::Paths("old".into(), "new".into()), explain: true, records: None, output: Output::Terminal });
        let o = parse_args(&args(&["main"]), false).unwrap();
        assert_eq!((o.sides, o.output), (Sides::Base("main".into()), Output::Records));
        assert_eq!(parse_args(&args(&["main", "--format", "text"]), false).unwrap().output, Output::Text);
        assert_eq!(parse_args(&args(&["main", "--plain"]), true).unwrap().output, Output::Text);
        assert_eq!(parse_args(&args(&["a", "b", "--json"]), true).unwrap().output, Output::Records);
        assert_eq!(parse_args(&args(&["a", "b", "--records", "r.jsonl"]), true).unwrap().records.as_deref(), Some("r.jsonl"));
        assert_eq!(parse_args(&args(&["--", "--odd", "b"]), true).unwrap().sides, Sides::Paths("--odd".into(), "b".into()));
    }

    #[test]
    fn invalid_invocations_say_why() {
        assert!(parse_args(&args(&[]), true).unwrap_err().starts_with("expected OLD NEW"));
        assert!(parse_args(&args(&["a", "b", "c"]), true).is_err());
        assert_eq!(parse_args(&args(&["a", "b", "--format", "yaml"]), true).unwrap_err(), "--format is json or text, not `yaml`");
        assert_eq!(parse_args(&args(&["a", "b", "--records"]), true).unwrap_err(), "--records needs a value");
        assert_eq!(parse_args(&args(&["a", "b", "--tui"]), true).unwrap_err(), "unknown option `--tui`");
    }

    #[test]
    fn walking_leaves_out_hidden_entries_and_build_output() {
        let t = TempDir::new().unwrap();
        for f in ["project.yaml", "src/a.ft", "src/b/c.ft", ".git/x", "build/y", "target/z", "src/.hidden.ft"] {
            let p = t.0.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        assert_eq!(walk(&t.0), vec!["project.yaml", "src/a.ft", "src/b/c.ft"]);
        assert_eq!(package_root(&t.0.join("src/b")), Some(t.0.clone()));
        let dir = t.0.clone();
        drop(t);
        assert!(!dir.exists(), "the temporary directory goes with its guard");
    }

    #[test]
    fn joins_keep_an_empty_root_empty() {
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("x/y", "a"), "x/y/a");
    }
}
