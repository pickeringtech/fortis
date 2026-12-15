//! `fortisc agents [DIR] [--application NAME] [--section NAME | --check | --write] [--format json|text]` (Platform
//! 11.4; X-1416, for review), which `fortis agents` runs: a package's briefing for AI agents, the generated part of
//! `DIR/AGENTS.md` (fortis-agents).
//!
//! - DIR is a package directory, `.` when left out; it may stand before or after the switch. A `.ft` file is refused:
//!   a pack belongs to a package.
//! - A package that declares several `application` heads names the one its part describes with `--application`, as
//!   `fortis openapi` does; without it the command exits 2 naming them.
//! - The package is checked first, in every form, as `fortis check` checks it: when the check has an error, the command
//!   prints its records, exits 1, and prints or writes nothing else.
//! - Alone it prints the part as the code stands; `--section NAME` one section whole, past its row cap (a section the
//!   package has nothing for is one line saying why, exit 0). Neither writes anything.
//! - `--check` compares the part `AGENTS.md` holds with the one generated now and writes nothing: `current` exits 0;
//!   `stale` (with a unified difference), `absent` (no file, or no part in it) and `malformed` (markers it cannot read,
//!   or a file `--write` would refuse: a link, not a regular file, not UTF-8) exit 1; exit 3 when the file cannot be
//!   read. With `--format json` it prints one `agents-check` record instead.
//! - `--write` writes the part between the markers, after the file's last line when it has none, or into a new file;
//!   it refuses a link, a file that is not regular or not UTF-8, and malformed markers (exit 1), and keeps every byte
//!   outside the markers. Exit 3 when the file cannot be written.
//! - An invalid invocation is exit status 2 (Programme 9.2). It starts no process and opens no connection.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fortis_agents::gather::NotGathered;
use fortis_agents::markers::{self, State};
use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};

const USAGE: &str = "usage: fortis agents [DIR] [--application NAME] [--section NAME | --check | --write] [--format json|text]";

/// What the command was asked.
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Print,
    Section(String),
    Check,
    Write,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub dir: String,
    pub mode: Mode,
    /// the `application` head the part describes, when the package declares several
    pub application: Option<String>,
}

/// The arguments after `agents`, or why they are invalid.
pub fn parse(args: &[String]) -> Result<Request, String> {
    let (mut dir, mut section, mut check, mut write, mut application) = (None, None, false, false, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => check = true,
            "--write" => write = true,
            "--application" => {
                let Some(name) = args.get(i + 1).filter(|n| !n.starts_with("--")) else { return Err("--application takes the name of an application head".into()) };
                application = Some(name.clone());
                i += 1;
            }
            "--section" => {
                let Some(name) = args.get(i + 1).filter(|n| !n.starts_with("--")) else { return Err(format!("--section takes a section's name: {}", fortis_agents::SECTIONS.join(", "))) };
                section = Some(name.clone());
                i += 1;
            }
            "--format" => {
                if !matches!(args.get(i + 1).map(String::as_str), Some("json" | "text")) {
                    return Err("--format takes json or text".into());
                }
                i += 1;
            }
            a if a.starts_with('-') => return Err(format!("unknown option {a}")),
            a if dir.is_none() => dir = Some(a.to_string()),
            _ => return Err("expected one package directory".into()),
        }
        i += 1;
    }
    let mode = match (section, check, write) {
        (None, false, false) => Mode::Print,
        (Some(s), false, false) => Mode::Section(s),
        (None, true, false) => Mode::Check,
        (None, false, true) => Mode::Write,
        (Some(_), _, _) => return Err("--section prints one section: give it alone, without --check or --write".into()),
        (None, true, true) => return Err("--check and --write are each other's opposites: give one".into()),
    };
    if let Mode::Section(name) = &mode {
        if !fortis_agents::SECTIONS.contains(&name.as_str()) {
            return Err(format!("no section {name}: the sections are {}", fortis_agents::SECTIONS.join(", ")));
        }
    }
    let dir = dir.unwrap_or_else(|| ".".into());
    let p = Path::new(&dir);
    if p.extension().is_some_and(|x| x == "ft") && !p.is_dir() {
        return Err("a pack belongs to a package: run it on the folder that holds project.yaml".into());
    }
    if !p.exists() {
        return Err(format!("{dir}: no such file or directory"));
    }
    if !p.is_dir() || !p.join("project.yaml").is_file() {
        return Err(format!("{dir} is not a package directory: it has no project.yaml (a pack belongs to a package)"));
    }
    Ok(Request { dir, mode, application })
}

/// The check's error records of the package, as `fortis check` gives them.
fn refused(dir: &Path) -> Vec<Record> {
    crate::EMITTED_WARNINGS.with(|seen| seen.borrow_mut().clear());
    let mut records = crate::command_records(dir, &fortis_types::api::WarningOptions::default());
    crate::with_di_records(&mut records, dir);
    records.retain(|r| r.severity == "error");
    records
}

/// The facts of the package at `dir` for its head `application`, from its check; Err holds the check's error records,
/// or why the head is not named.
pub fn facts(dir: &Path, application: Option<&str>) -> Result<fortis_agents::Facts, NotGathered> {
    let first = refused(dir);
    if !first.is_empty() {
        return Err(NotGathered::Records(first));
    }
    fortis_agents::gather(dir, application)
}

/// The generated part of the package at `dir`, or why there is none.
pub fn generate(dir: &Path, application: Option<&str>) -> Result<String, NotGathered> {
    facts(dir, application).map(|f| fortis_agents::part(&f))
}

/// Prints why there is no part: the check's records, or a usage message (exit 2).
fn not_gathered(not: NotGathered, as_json: bool) -> ExitCode {
    match not {
        NotGathered::Records(records) => {
            crate::emit_records(&records, as_json);
            ExitCode::FAILURE
        }
        NotGathered::Usage(why) => {
            eprintln!("fortis agents: {why}");
            ExitCode::from(2)
        }
    }
}

/// `AGENTS.md` of `dir`, and as a message names it: below the directory as the command line wrote it (`written`),
/// and `AGENTS.md` alone for the working directory.
fn file_name(dir: &Path, written: &str) -> (PathBuf, String) {
    let path = dir.join("AGENTS.md");
    let w = Path::new(written);
    let here = w.components().all(|c| matches!(c, std::path::Component::CurDir)) || written.is_empty();
    let name = if here { "AGENTS.md".to_string() } else { shown(w.join("AGENTS.md")) };
    (path, name)
}

fn out(text: &str) {
    // a closed pipe ends the command quietly
    let _ = std::io::stdout().write_all(text.as_bytes());
}

/// One `agents-check` record (reference/schemas/agents.schema.json).
fn check_record(state: &str, file: &str, line: Option<usize>, message: &str, diff: &str) -> Json {
    Json::obj([
        ("kind", Json::str("agents-check")),
        ("state", Json::str(state)),
        ("file", Json::str(file)),
        ("line", line.map_or(Json::Null, |l| Json::Int(l as i64))),
        ("message", Json::str(message)),
        ("diff", Json::str(diff)),
    ])
}

/// What `--check` found in a file: its state, the line it names, the message and the difference.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub state: &'static str,
    pub line: Option<usize>,
    pub message: String,
    pub diff: String,
}

/// Why `--check` judged nothing.
#[derive(Debug)]
pub enum NotChecked {
    /// the package does not check, or its head is not named
    Gathered(NotGathered),
    /// the file cannot be read
    Io(String),
}

/// `--check` of the file at `path` against the part `generate` gives. The package is checked first, whatever the
/// file holds; the file is read as `--write` reads it, so one `--write` refuses (a link, not a regular file, not UTF-8)
/// is `malformed`, never read through.
pub fn check_file(path: &Path, generate: impl FnOnce() -> Result<String, NotGathered>) -> Result<Checked, NotChecked> {
    let checked = |state, line, message: &str, diff: String| Ok(Checked { state, line, message: message.to_string(), diff });
    let generated = generate().map_err(NotChecked::Gathered)?;
    let held = match markers::inspect(path).map_err(NotChecked::Io)? {
        markers::Found::Nothing => None,
        markers::Found::Refused { line, why } => return checked("malformed", line, &why, String::new()),
        markers::Found::Text(t) => Some(t),
    };
    match held.as_deref().map(markers::find) {
        Some(Err(m)) => return checked("malformed", Some(m.line), &format!("{}; keep one part, between one BEGIN and one END", m.message), String::new()),
        None | Some(Ok(None)) => return checked("absent", None, "no generated part; fortis agents --write adds one", String::new()),
        Some(Ok(Some(_))) => {}
    }
    match markers::state(held.as_deref(), &generated) {
        State::Current => checked("current", None, "the generated part is current", String::new()),
        State::Stale { line, diff } => checked("stale", Some(line), "the generated part is out of date; run fortis agents --write", diff),
        State::Absent => checked("absent", None, "no generated part; fortis agents --write adds one", String::new()),
        State::Malformed(m) => checked("malformed", Some(m.line), &m.message, String::new()),
    }
}

/// Why `--write` wrote nothing.
#[derive(Debug)]
pub enum NotWritten {
    /// a link, not a regular file, not UTF-8, or malformed markers: (the line, when one is to blame, and why)
    Refused(Option<usize>, String),
    /// the package does not check, or its head is not named
    Gathered(NotGathered),
    /// the file cannot be written
    Io(String),
}

/// `--write` of the file at `path` with the part `generate` gives: whether it changed it. The file is judged before
/// anything is generated, and written beside itself and renamed into place.
pub fn write_file(path: &Path, generate: impl FnOnce() -> Result<String, NotGathered>) -> Result<bool, NotWritten> {
    let held = markers::readable(path).map_err(|why| NotWritten::Refused(None, why))?;
    let text = held.clone().unwrap_or_default();
    if let Err(m) = markers::find(&text) {
        return Err(NotWritten::Refused(Some(m.line), m.message));
    }
    let generated = generate().map_err(NotWritten::Gathered)?;
    let new = markers::written(&text, &generated).map_err(|m| NotWritten::Refused(Some(m.line), m.message))?;
    if held.as_deref() == Some(new.as_str()) {
        return Ok(false);
    }
    markers::replace(path, &new).map_err(|e| NotWritten::Io(e.to_string()))?;
    Ok(true)
}

fn check(dir: &Path, written: &str, application: Option<&str>, as_json: bool) -> ExitCode {
    let (path, name) = file_name(dir, written);
    match check_file(&path, || generate(dir, application)) {
        Ok(c) => {
            let text = match (c.state, c.line) {
                ("absent", _) => format!("{name} has {}\n", c.message),
                ("malformed", Some(line)) => format!("{name}:{line}: {}\n", c.message),
                ("malformed", None) => format!("{name}: {}\n", c.message),
                _ => format!("{name}: {}\n{}", c.message, c.diff),
            };
            if as_json {
                out(&format!("{}\n", check_record(c.state, &name, c.line, &c.message, &c.diff).to_record_line()));
            } else {
                out(&text);
            }
            if c.state == "current" { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Err(NotChecked::Gathered(not)) => not_gathered(not, as_json),
        Err(NotChecked::Io(e)) => {
            eprintln!("fortis agents: cannot read {name}: {e}");
            ExitCode::from(3)
        }
    }
}

fn write(dir: &Path, written: &str, application: Option<&str>, as_json: bool) -> ExitCode {
    let (path, name) = file_name(dir, written);
    match write_file(&path, || generate(dir, application)) {
        Ok(changed) => {
            out(&format!("{name}: generated part {}\n", if changed { "written" } else { "unchanged" }));
            ExitCode::SUCCESS
        }
        Err(NotWritten::Refused(Some(line), why)) => {
            eprintln!("{name}:{line}: {why}; nothing written");
            ExitCode::FAILURE
        }
        Err(NotWritten::Refused(None, why)) => {
            eprintln!("{why}; nothing written");
            ExitCode::FAILURE
        }
        Err(NotWritten::Gathered(not)) => not_gathered(not, as_json),
        Err(NotWritten::Io(e)) => {
            eprintln!("fortis agents: cannot write {name}: {e}");
            ExitCode::from(3)
        }
    }
}

/// `fortisc agents ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String], as_json: bool) -> ExitCode {
    let request = match parse(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("fortis agents: {e}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    // the operand named once, as every command names it (D-2030, X-1275)
    let named = crate::normal_operands(&["agents".to_string(), request.dir.clone()], &[]);
    let dir = PathBuf::from(named.get(1).cloned().unwrap_or_else(|| request.dir.clone()));
    if let Some(record) = crate::path_refusal(&dir) {
        crate::emit_records(&[record], as_json);
        return ExitCode::FAILURE;
    }
    let application = request.application.as_deref();
    match request.mode {
        Mode::Print => match generate(&dir, application) {
            Ok(part) => {
                out(&part);
                ExitCode::SUCCESS
            }
            Err(not) => not_gathered(not, as_json),
        },
        Mode::Section(name) => match facts(&dir, application) {
            Ok(f) => match fortis_agents::section(&f, &name) {
                Ok(text) => {
                    out(&text);
                    ExitCode::SUCCESS
                }
                Err((why, unknown)) => {
                    if unknown {
                        eprintln!("fortis agents: {why}");
                        return ExitCode::from(2);
                    }
                    out(&format!("{why}\n"));
                    ExitCode::SUCCESS
                }
            },
            Err(not) => not_gathered(not, as_json),
        },
        Mode::Check => check(&dir, &request.dir, application, as_json),
        Mode::Write => write(&dir, &request.dir, application, as_json),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// A folder of the system's temporary directory, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("fortisc-agents-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The table's part (the part generated now) and a stale one.
    fn part(row: &str) -> String {
        format!("{}\n## This package, from the checked code\n{row}\n{}\n", markers::BEGIN, markers::END)
    }

    fn expand(text: &str, crlf: bool) -> String {
        let eol = |t: String| if crlf { t.replace('\n', "\r\n") } else { t };
        text.replace("{part}", &eol(part("row new"))).replace("{old}", &eol(part("row old"))).replace("{begin}", markers::BEGIN).replace("{end}", markers::END)
    }

    /// tests/cases/agents/markers.json: what `--check` and `--write` do with each file.
    fn marker_case(input: &Json, expect: &Json) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let s = Scratch::new(&format!("m{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let path = s.0.join("AGENTS.md");
        let crlf = input.get("crlf") == Some(&Json::Bool(true));
        let text = input.get("text").and_then(Json::as_str).map(|t| expand(t, crlf));
        if input.get("directory") == Some(&Json::Bool(true)) {
            std::fs::create_dir(&path).unwrap();
        } else if let Some(bytes) = input.get("bytes").and_then(Json::as_arr) {
            std::fs::write(&path, bytes.iter().filter_map(Json::as_i64).map(|b| b as u8).collect::<Vec<u8>>()).unwrap();
        } else if let Some(t) = &text {
            if input.get("link") == Some(&Json::Bool(true)) {
                std::fs::write(s.0.join("elsewhere.md"), t).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(s.0.join("elsewhere.md"), &path).unwrap();
                #[cfg(not(unix))]
                return;
            } else {
                std::fs::write(&path, t).unwrap();
            }
        }
        let generated = || Ok(part("row new"));
        let c = check_file(&path, generated).unwrap();
        assert_eq!(c.state, expect.get("check").and_then(Json::as_str).unwrap(), "{c:?}");
        assert_eq!(c.line, expect.get("line").and_then(Json::as_i64).map(|l| l as usize), "{c:?}");
        let before = std::fs::read(&path).ok();
        let wrote = write_file(&path, generated);
        match expect.get("write").and_then(Json::as_str).unwrap() {
            "written" => assert_eq!(wrote.unwrap(), true),
            "unchanged" => assert_eq!(wrote.unwrap(), false),
            _ => {
                assert!(matches!(wrote, Err(NotWritten::Refused(..))), "{wrote:?}");
                assert_eq!(std::fs::read(&path).ok(), before, "a refused write changes nothing");
                assert!(path.is_dir() == (input.get("directory") == Some(&Json::Bool(true))), "a refused write changes nothing");
            }
        }
        if let Some(after) = expect.get("after").and_then(Json::as_str) {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expand(after, crlf));
            assert_eq!(check_file(&path, generated).unwrap().state, "current", "written, the file is current");
        }
        // nothing else was written beside it
        let mut left: Vec<String> = std::fs::read_dir(&s.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        left.sort();
        left.retain(|f| f != "elsewhere.md");
        assert!(left.len() <= 1 && left.iter().all(|f| f == "AGENTS.md"), "{left:?}");
    }

    fortis_testkit::case_tests!("agents/markers.json", marker_case;
        current_after_human_text, stale_after_human_text, stale_before_human_text, no_file, no_markers, no_markers_no_last_line_end,
        markers_only_in_a_fence, a_fence_before_the_part, carriage_returns_current, carriage_returns_stale, spaces_around_markers,
        begin_without_end, end_without_begin, two_begins, two_ends, a_newer_format, another_begin_line, another_end_line,
        a_symbolic_link, a_directory, not_utf8);

    /// The command on a copy of the web starter: absent, written, current, unchanged; the person's text kept; stale
    /// after an edit inside the part; and a package that does not check writes nothing.
    #[test]
    fn the_command_keeps_a_package_current() {
        let root = fortis_names::library::repo_root();
        let s = Scratch::new("web");
        for f in ["project.yaml", "src/main.ft", "src/errors.ft"] {
            let to = s.0.join(f);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(root.join("reference/templates/web").join(f), &to).unwrap();
        }
        let path = s.0.join("AGENTS.md");
        std::fs::write(&path, "# Working here\n\nThe person's text.\n").unwrap();
        let dir = s.0.clone();
        assert_eq!(check_file(&path, || generate(&dir, None)).unwrap().state, "absent");
        assert_eq!(write_file(&path, || generate(&dir, None)).unwrap(), true);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Working here\n\nThe person's text.\n\n<!-- BEGIN fortis agents v1"), "{text}");
        assert_eq!(check_file(&path, || generate(&dir, None)).unwrap().state, "current");
        assert_eq!(write_file(&path, || generate(&dir, None)).unwrap(), false);
        // an edit of the person's text leaves the part current; one inside the part does not
        std::fs::write(&path, text.replace("The person's text.", "Their words.")).unwrap();
        assert_eq!(check_file(&path, || generate(&dir, None)).unwrap().state, "current");
        std::fs::write(&path, text.replace("- **Routes:** 2,", "- **Routes:** 3,")).unwrap();
        let stale = check_file(&path, || generate(&dir, None)).unwrap();
        assert_eq!((stale.state, stale.line), ("stale", Some(17)));
        assert!(stale.diff.contains("-- **Routes:** 3,") && stale.diff.contains("+- **Routes:** 2,"), "{}", stale.diff);
        assert_eq!(main(&args(&["--check", &dir.display().to_string()]), true), ExitCode::FAILURE);
        assert_eq!(main(&args(&["--write", &dir.display().to_string()]), true), ExitCode::SUCCESS);
        assert_eq!(main(&args(&["--check", &dir.display().to_string()]), true), ExitCode::SUCCESS);
        // a package that does not check: its records, and nothing written
        std::fs::write(s.0.join("src/main.ft"), "func main() {\n  let x: Int = \"no\"\n}\n").unwrap();
        let held = std::fs::read(&path).unwrap();
        assert!(matches!(write_file(&path, || generate(&dir, None)), Err(NotWritten::Gathered(NotGathered::Records(r))) if !r.is_empty()));
        assert!(matches!(check_file(&path, || generate(&dir, None)), Err(NotChecked::Gathered(NotGathered::Records(_)))));
        // checked first, whatever the file holds: with no AGENTS.md, the records too, never `absent`
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(check_file(&path, || generate(&dir, None)), Err(NotChecked::Gathered(NotGathered::Records(_)))));
        assert_eq!(main(&args(&["--check", &dir.display().to_string()]), true), ExitCode::FAILURE);
        std::fs::write(&path, &held).unwrap();
        assert_eq!(main(&args(&["--write", &dir.display().to_string()]), true), ExitCode::FAILURE);
        assert_eq!(std::fs::read(&path).unwrap(), held);
    }

    /// A write that fails leaves the file as it was (exit status 3).
    #[cfg(unix)]
    #[test]
    fn a_failed_write_leaves_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let s = Scratch::new("readonly");
        let path = s.0.join("AGENTS.md");
        std::fs::write(&path, "# Working here\n").unwrap();
        std::fs::set_permissions(&s.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        // a user the permission does not stop (root) cannot see the failure
        if std::fs::write(s.0.join("probe"), "").is_ok() {
            return;
        }
        assert!(matches!(write_file(&path, || Ok(part("row new"))), Err(NotWritten::Io(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Working here\n");
    }

    /// A file that cannot be read is no `absent` file: `--check` says it cannot read it (exit status 3).
    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_not_absent() {
        use std::os::unix::fs::PermissionsExt;
        let s = Scratch::new("unreadable");
        let path = s.0.join("AGENTS.md");
        std::fs::write(&path, "# Working here\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        // a user the permission does not stop (root) reads it anyway
        if std::fs::read(&path).is_ok() {
            return;
        }
        assert!(matches!(check_file(&path, || Ok(part("row new"))), Err(NotChecked::Io(_))));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn invalid_invocations_are_refused() {
        let root = fortis_names::library::repo_root();
        let web = root.join("reference/templates/web").display().to_string();
        for bad in [
            vec!["--check", "--write", web.as_str()],
            vec!["--section", "routes", "--check", web.as_str()],
            vec!["--section"],
            vec!["--section", "nothing", web.as_str()],
            vec![web.as_str(), web.as_str()],
            vec!["--bogus", web.as_str()],
            vec!["--format", "yaml", web.as_str()],
            vec!["--application", web.as_str()],
            vec![web.as_str(), "--application"],
        ] {
            assert!(parse(&args(&bad)).is_err(), "{bad:?}");
        }
        let file = root.join("reference/templates/web/src/main.ft").display().to_string();
        assert!(parse(&args(&[&file])).unwrap_err().contains("a pack belongs to a package"));
        assert!(parse(&args(&[&root.join("compiler").display().to_string()])).unwrap_err().contains("no project.yaml"));
        assert!(parse(&args(&["no/such/dir"])).is_err());
        assert_eq!(main(&args(&["--check", "--write"]), true), ExitCode::from(2));
        // the directory may stand before or after the switch
        assert_eq!(parse(&args(&["--check", &web])).unwrap(), Request { dir: web.clone(), mode: Mode::Check, application: None });
        assert_eq!(parse(&args(&[&web, "--section", "routes"])).unwrap(), Request { dir: web.clone(), mode: Mode::Section("routes".into()), application: None });
        assert_eq!(parse(&args(&[&web, "--application", "App", "--check"])).unwrap(), Request { dir: web.clone(), mode: Mode::Check, application: Some("App".into()) });
    }
}
