//! `fortisc new NAME [--cli|--web|--data|--app]`, which `fortis new` runs: a new folder NAME that holds a package to
//! start from (X-1367, X-1372).
//!
//! The package is a copy of a folder of reference/templates: `program`, or the one its option names. Such a template is
//! a package as it stands, a base (`program`, `cli`, `web`). Another is a layer, the files that it adds to a starter or
//! changes in it: `data` over `cli`, and `app` over `data`. Its starter is the base with each layer written over it in
//! turn. The showcase check runs each starter on every backend, and its name, `starter`, is the one word that changes.
//! NAME is a package name by the manifest's rule (LR 3.3), and one that an import can write: its first word is no
//! keyword, and it is not the standard library's. Nothing is written over or into what exists: the
//! folder is made, or the command stops. The template is read whole before that. An error after it removes the folder,
//! and an interrupt waits until the folder is whole. Exit status (Programme 9.2): 0 written; 1 NAME is refused, or
//! exists; 2 an invalid invocation; 3 the toolchain's templates cannot be read, or the folder cannot be written.
//!
//! `fortisc new [PATH] --upgrade --data|--app` grows the package at PATH, or here, into that starter: it writes the
//! layers the package does not have yet (`grow`), so a package that `--cli` started and `--upgrade` grew is the starter
//! `fortis new` writes, byte for byte. A file that the starter it has now and the one it grows into hold alike is never
//! touched. Another is written when it is missing, or still as the starter it has now wrote it, and is left when it is
//! as the new one writes it; one that the person has changed is in the way, and then nothing is written at all. The
//! exception is `src/errors.ft`, where a package keeps the errors it exports and the person adds theirs (the owner's
//! convention of 9 December 2026): changed, it is kept, and each error the layer adds that it lacks is added at its
//! end, by name; an error it declares otherwise under such a name is in the way (`errors_added`). Exit status: 0
//! grown, or nothing to grow; 1 no package there, or a file or an error in the way; 2 and 3 as above.
//!
//! `AGENTS.md` is two parts (Platform 9.3; X-1416): the person's, and the part `fortis agents --write` generates from
//! the checked package between its markers. Only the person's is compared with the starter's; the generated part is
//! never (the person has regenerated it since). Once the layer's files are written, the part is generated again from
//! the grown package, in this process; a grown package that does not check keeps the new starter's part, and the
//! command's last line says to run `fortis agents --write .` once it checks.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};
use fortis_names::{compat, project};
use fortis_syntax::{characters, lexer};

/// A template's own package name. The word has no other use in a template (tests/python/documentation/test_new_package.py).
const STARTER: &str = "starter";

/// The switch that grows a package instead of starting one (X-1372): its name is written here and nowhere else in
/// the command.
macro_rules! upgrade {
    () => {
        "--upgrade"
    };
}
const UPGRADE: &str = upgrade!();

/// A package `fortis new` can start.
struct Starter {
    /// The option that asks for it; the starter with none is the first.
    option: &'static str,
    /// Its folder of reference/templates.
    folder: &'static str,
    /// The starter whose files this one's folder is written over, a layer's; none for a base.
    over: Option<&'static str>,
    /// The command that runs it, and what that does, for the lines that say what to run next.
    run: (&'static str, &'static str),
}

const STARTERS: [Starter; 5] = [
    Starter { option: "", folder: "program", over: None, run: ("fortis run .", "run it") },
    Starter { option: "--cli", folder: "cli", over: None, run: ("fortis run .", "list its commands") },
    Starter { option: "--web", folder: "web", over: None, run: ("fortis run .", "serve it at http://127.0.0.1:8080") },
    Starter { option: "--data", folder: "data", over: Some("cli"), run: ("FORTIS_DEV_ROOT=. fortis run .", "serve it at http://127.0.0.1:8080, with its notes in notes.db") },
    Starter { option: "--app", folder: "app", over: Some("data"), run: ("FORTIS_DEV_ROOT=. fortis run .", "serve it at http://127.0.0.1:8080, once .env holds its key (README.md)") },
];

/// A starter's folders, its base's first and then each layer's in the order they are written.
fn folders(starter: &Starter) -> Vec<&'static str> {
    let mut chain = vec![starter.folder];
    let mut over = starter.over;
    while let Some(folder) = over {
        chain.insert(0, folder);
        over = STARTERS.iter().find(|s| s.folder == folder).and_then(|s| s.over);
    }
    chain
}

fn stop(status: u8, why: &str) -> ExitCode {
    eprintln!("fortis new: {why}");
    ExitCode::from(status)
}

/// Why a package cannot be given this name, or None when it can.
fn refusal(name: &str) -> Option<String> {
    let first = name.split('.').next().unwrap_or(name);
    if name.contains(['/', '\\']) {
        Some(format!("{} is a path: `fortis new` takes a package name, and makes the folder where you run it", characters::quote(name)))
    } else if !project::package_name(name) {
        Some(format!("package name {} is not {}", characters::quote(name), project::NAME_GRAMMAR))
    } else if lexer::keywords().contains(first) {
        Some(format!("package name {} begins with the keyword `{first}`, so no import could name the package", characters::quote(name)))
    } else if compat::is_standard(name) {
        Some(format!("package name {} belongs to the standard library, as every name that begins with `fortis.` does", characters::quote(name)))
    } else {
        None
    }
}

/// The nearest name a package can have: `my_app` for `My-App`, `shop` for `apps/shop/` and `my_test` for `test`.
fn suggestion(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).find(|part| !part.is_empty())?;
    if !last.is_ascii() || !last.contains(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let plain: String = last.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c.to_ascii_lowercase() } else { '_' }).collect();
    [plain.clone(), format!("my_{plain}")].into_iter().find(|s| refusal(s).is_none())
}

fn name_record(name: &str, why: String) -> Record {
    let fields = Json::obj([("name", Json::str(name)), ("candidates", Json::strs(suggestion(name)))]);
    Record::new("E-NAM-001", why, "LANG-04-10", &characters::visible(name), 1, 1, fields)
}

/// What a package grown into a starter holds, by its paths: the files of the starter it has now, and of the one it grows
/// into.
type Files = BTreeMap<PathBuf, String>;

/// A template's files, by their paths in it, with the new package's name in place of the template's.
fn template_files(template: &Path, name: &str, out: &mut BTreeMap<PathBuf, String>) -> std::io::Result<()> {
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(template.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                folders.push(path);
            } else {
                out.insert(path, std::fs::read_to_string(entry.path())?.replace(STARTER, name));
            }
        }
    }
    Ok(())
}

/// The files of the starter that `folders` make, by their paths in the package: the base's, with each layer's written
/// over them in turn. On an error, the error and the template that gave it.
fn stage(templates: &Path, folders: &[&str], name: &str) -> Result<Files, (PathBuf, std::io::Error)> {
    let mut out = BTreeMap::new();
    for folder in folders {
        let template = templates.join(folder);
        template_files(&template, name, &mut out).map_err(|e| (template, e))?;
    }
    Ok(out)
}

/// A starter's files, by their paths in the package.
fn files(templates: &Path, starter: &Starter, name: &str) -> Result<Vec<(PathBuf, String)>, (PathBuf, std::io::Error)> {
    Ok(stage(templates, &folders(starter), name)?.into_iter().collect())
}

/// Ctrl-C, a closed terminal and SIGTERM are ignored while this lives, so that none of them leaves half a folder: the
/// few small writes end, and the command with them.
#[cfg(unix)]
struct Uninterrupted([(libc::c_int, libc::sighandler_t); 3]);

#[cfg(unix)]
impl Uninterrupted {
    fn begin() -> Uninterrupted {
        // SAFETY: SIG_IGN is no handler of this process: nothing runs when the signal comes
        Uninterrupted([libc::SIGINT, libc::SIGTERM, libc::SIGHUP].map(|signal| (signal, unsafe { libc::signal(signal, libc::SIG_IGN) })))
    }
}

#[cfg(unix)]
impl Drop for Uninterrupted {
    fn drop(&mut self) {
        for (signal, before) in self.0 {
            // SAFETY: `before` is what `signal` gave for this signal
            unsafe { libc::signal(signal, before) };
        }
    }
}

/// Write the files into `folder`, which this command has just made.
fn write(folder: &Path, files: &[(PathBuf, String)]) -> Result<(), String> {
    for (path, text) in files {
        let path = folder.join(path);
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::OpenOptions::new().write(true).create_new(true).open(&path))
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| format!("cannot write {}: {e}", shown(&path)))?;
    }
    Ok(())
}

/// What `fortis new --help` prints.
const HELP: &str = concat!(
    "\
usage: fortis new NAME [--cli|--web|--data|--app]
       fortis new [PATH] ", upgrade!(), " --data|--app

Start a package in a new folder NAME, and say what to run next. NAME is a package name (my_app, shop.orders), not a
path. The folder is made, or nothing is: a folder or file NAME that exists is left as it is (exit status 1).

  fortis new NAME          a program that greets, with a test
  fortis new NAME --cli    a command-line program: commands that read their arguments, print, and end with exit
                           status 1 and one report when they fail; with tests
  fortis new NAME --web    a web service: JSON endpoints that check what they are sent, health and metrics, tests
                           that send it real requests, and a Dockerfile
  fortis new NAME --data   a web service that keeps its data in SQLite: a model, a migration, JSON endpoints that
                           read and write through the model, /ready that checks the database, and tests; it also runs
                           the commands of --cli's program, which it grows from
  fortis new NAME --app    a web app that the server renders: pages, forms that show an invalid entry again with a
                           message at each field, password sign-in with cookie sessions and CSRF, and tests that act
                           as a browser; it is --data's package with the JSON endpoints made pages

Each has a README.md that says what to run next, and an AGENTS.md that tells an AI agent how to work in it.

Grow a package that --cli or --data started, here or at PATH: ", upgrade!(), " --data gives it a database
and a JSON service, and ", upgrade!(), " --app a web app with sign-in (with the database first, when it has none).
It writes what that starter has and the package does not, so that the package is then that starter, byte for byte,
and prints what it wrote and what to run next. It never writes over a file that you have changed: it then writes
nothing, and lists the files in the way (exit status 1). src/errors.ft, where you keep your errors, is kept as you
wrote it: the layer's errors that it lacks are added at its end, and one you declare otherwise under the same name
is in the way. A package that has the layer already is left as it is.
`fortis upgrade` is another command: it updates the Fortis toolchain itself, and changes no package.
"
);

/// `fortisc new ARGS...`; `args` are the arguments after the command's name.
pub fn main(args: &[String]) -> ExitCode {
    const USAGE: &str = concat!("usage: fortis new NAME [--cli|--web|--data|--app], or fortis new [PATH] ", upgrade!(), " --data|--app");
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let _ = std::io::stdout().write_all(HELP.as_bytes());
        return ExitCode::SUCCESS;
    }
    let (mut name, mut starter, mut grows) = (None, &STARTERS[0], false);
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        match arg {
            UPGRADE => grows = true,
            _ if arg.starts_with("--") && STARTERS.iter().any(|s| s.option == arg) => {
                let asked = STARTERS.iter().find(|s| s.option == arg).unwrap_or(&STARTERS[0]);
                if !starter.option.is_empty() && starter.option != asked.option {
                    return stop(2, &format!("{} and {} ask for two packages; {USAGE}", starter.option, asked.option));
                }
                starter = asked;
            }
            "--format" => {
                if !matches!(rest.next(), Some("json" | "text")) {
                    return stop(2, "--format needs a value: json or text");
                }
            }
            _ if arg.starts_with('-') => return stop(2, &format!("unknown option {arg}; {USAGE}")),
            _ if name.is_some() => return stop(2, &format!("one name is needed; {USAGE}")),
            _ => name = Some(arg),
        }
    }
    if grows {
        return grow(Path::new(name.unwrap_or(".")), starter);
    }
    let Some(name) = name else { return stop(2, &format!("a name is needed; {USAGE}")) };
    if let Some(why) = refusal(name) {
        crate::emit_records(&[name_record(name, why)], crate::json_output(args));
        return ExitCode::from(1);
    }

    let templates = fortis_names::library::repo_root().join("reference").join("templates");
    let files = match files(&templates, starter, name) {
        Ok(files) => files,
        Err((template, e)) => return stop(3, &format!("cannot read this toolchain's template {}: {e}", shown(&template))),
    };

    let folder = Path::new(name);
    #[cfg(unix)]
    let _whole = Uninterrupted::begin();
    // the one call that finds whether NAME exists also makes it, so nothing can come between the two
    match std::fs::create_dir(folder) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return stop(1, &format!("{name} already exists, and is left as it is")),
        Err(e) => return stop(3, &format!("cannot make {name}: {e}")),
    }
    if let Err(why) = write(folder, &files) {
        return match std::fs::remove_dir_all(folder) {
            Ok(()) => stop(3, &why),
            Err(e) => stop(3, &format!("{why}; and cannot remove {name}: {e}")),
        };
    }

    let (run, does) = starter.run;
    let next = format!("cd {name}\nfortis test .    # run its tests\n{run:<15}  # {does}\n");
    let _ = std::io::stdout().write_all(next.as_bytes());
    ExitCode::SUCCESS
}

/// The name in the manifest of the package in `folder`, or None when there is no package there.
fn package_name(folder: &Path) -> Option<String> {
    project::read_manifest(&folder.join("project.yaml")).ok()?.into_iter().find_map(|(key, value)| match (key.as_str(), value) {
        ("name", project::MValue::Str(name)) => Some(name),
        _ => None,
    })
}

/// How many of `stages`' layers the package in `folder` has: each layer whose new modules under `src/` are all there,
/// from the first.
fn layers_had(folder: &Path, stages: &[Files]) -> usize {
    let had = |pair: &[Files]| pair[1].keys().filter(|path| !pair[0].contains_key(*path) && path.starts_with("src")).all(|path| folder.join(path).is_file());
    stages.windows(2).take_while(|pair| had(pair)).count()
}

/// How a file is written: a new one, one in the place of the file the starter wrote, or the person's own
/// `src/errors.ft` kept, with the errors of the layer that it lacks added at its end (their names).
#[derive(Debug, PartialEq)]
enum Written {
    New,
    Changed,
    Kept(Vec<String>),
}

/// A file to write: its path in the package, its text, and how it is written.
type ToWrite<'a> = (&'a PathBuf, Cow<'a, str>, Written);

/// What stops a package from growing: the files in the way, and each error of the layer that the person's
/// `src/errors.ft` declares otherwise, with the line it does there.
#[derive(Debug, Default, PartialEq)]
struct InWay {
    files: Vec<PathBuf>,
    errors: Vec<(String, usize)>,
}

/// The module where a package keeps the errors it exports (the owner's convention of 9 December 2026), and adds its
/// own to: growing a package keeps it, and adds the layer's errors to it, instead of writing over it.
const ERRORS: &str = "src/errors.ft";

/// A top-level declaration of a module's text that has a type's name (an `error`, a class, an enum, a type and the
/// like): its name, whether it is an `error`, its tokens (its layout and comments aside), the line its name is on, and
/// its text, from its documentation comment (the `//` lines directly above it) to the end of its last line.
struct Declared {
    name: String,
    error: bool,
    tokens: Vec<(fortis_syntax::Kind, String)>,
    line: usize,
    text: String,
}

/// The declarations of a module's text that have a type's name, or None when it does not parse.
fn declared(src: &str) -> Option<Vec<Declared>> {
    use fortis_syntax::view::{DECL_KINDS, N};
    use fortis_syntax::Kind;
    let parsed = fortis_syntax::parse_written(src).ok()?;
    let lines: Vec<&str> = src.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let mut out = Vec::new();
    for decl in N::new(&parsed.root, &parsed.toks).kids_iter().filter_map(|c| c.node()).filter(|n| n.name() == "declaration") {
        let Some(inner) = decl.kids_iter().filter_map(|c| c.node()).find(|n| DECL_KINDS.iter().any(|(rule, _)| *rule == n.name())) else { continue };
        let Some(name) = inner.direct_tokens().into_iter().find(|t| matches!(t.kind, Kind::Upper | Kind::Lower)).filter(|t| t.kind == Kind::Upper) else { continue };
        let tokens: Vec<&fortis_syntax::Token> = decl.tokens().into_iter().filter(|t| t.kind != Kind::Nl).collect();
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else { continue };
        let mut start = first.line;
        while start > 1 && lines.get(start - 2).is_some_and(|line| line.trim_start().starts_with("//")) {
            start -= 1;
        }
        let text = lines.get(start - 1..last.line.min(lines.len()))?.join("\n");
        out.push(Declared { name: name.text.clone(), error: inner.name() == "errorDecl", tokens: tokens.iter().map(|t| (t.kind, t.text.clone())).collect(), line: name.line, text });
    }
    Some(out)
}

/// The names a module's imports bind, with the line each does (`import demo.other { NoSuchNote }`), or None when it
/// does not parse: an error the layer adds under such a name would collide with the import (Antigravity's review of 10
/// December).
fn imported(src: &str) -> Option<Vec<(String, usize)>> {
    use fortis_syntax::view::N;
    use fortis_syntax::Kind;
    let parsed = fortis_syntax::parse_written(src).ok()?;
    let mut out = Vec::new();
    for imp in N::new(&parsed.root, &parsed.toks).find_all("import") {
        let mut inside = false;
        for t in imp.tokens() {
            match t.text.as_str() {
                "{" => inside = true,
                "}" => inside = false,
                _ if inside && t.kind == Kind::Upper => out.push((t.text.clone(), t.line)),
                _ => {}
            }
        }
    }
    Some(out)
}

/// The person's `src/errors.ft`, `held`, with the errors that the layer adds or changes added at its end, each by its
/// name, after a blank line: an error of `after`'s that `before` (the starter the package has) does not hold alike, and
/// that `held` does not declare. One that `before` holds alike is the person's to keep or remove, as a file the two
/// starters hold alike is. Ok with the text and the names added; Err with each of those errors that `held` declares
/// otherwise, and the line it does there; None when a text does not parse.
fn errors_added(before: Option<&str>, after: &str, held: &str) -> Option<Result<(String, Vec<String>), Vec<(String, usize)>>> {
    let (layer, had, mine, names) = (declared(after)?, before.map_or(Some(Vec::new()), declared)?, declared(held)?, imported(held)?);
    let (mut added, mut clashes) = (Vec::new(), Vec::new());
    for error in layer.iter().filter(|d| d.error && !had.iter().any(|h| h.name == d.name && h.tokens == d.tokens)) {
        match (mine.iter().find(|m| m.name == error.name), names.iter().find(|(n, _)| *n == error.name)) {
            (Some(m), _) if m.tokens == error.tokens => {}
            (Some(m), _) => clashes.push((error.name.clone(), m.line)),
            (None, Some((_, line))) => clashes.push((error.name.clone(), *line)),
            (None, None) => added.push(error),
        }
    }
    if !clashes.is_empty() {
        return Some(Err(clashes));
    }
    let newline = if held.contains("\r\n") { "\r\n" } else { "\n" };
    let mut text = held.to_string();
    for error in &added {
        if !text.is_empty() && !text.ends_with('\n') {
            text += newline;
        }
        if !text.is_empty() && !text.ends_with(&format!("{newline}{newline}")) {
            text += newline;
        }
        text += &error.text.replace('\n', newline);
        text += newline;
    }
    Some(Ok((text, added.iter().map(|error| error.name.clone()).collect())))
}

/// Another migration of the package's that has the number of the migration at `path`, which would make the two one
/// number twice (Platform 5.3): `migrations/0001_mine.sql` for `migrations/0001_notes_by_text.sql`.
fn same_number(folder: &Path, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let number = name.get(..5).filter(|n| n.ends_with('_') && n[..4].bytes().all(|b| b.is_ascii_digit()))?;
    let parent = path.parent()?;
    let held = std::fs::read_dir(folder.join(parent)).ok()?;
    held.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).find(|other| other != name && other.starts_with(number)).map(|other| parent.join(other))
}

/// The file that holds a generated part (X-1416), whose text outside the part alone is compared.
const AGENTS: &str = "AGENTS.md";

/// A text without its generated part (the lines from its `BEGIN fortis agents` line to its `END` line), or None when
/// its markers are malformed.
fn human_part(text: &str) -> Option<String> {
    match fortis_agents::markers::find(text) {
        Ok(None) => Some(text.to_string()),
        Ok(Some(span)) => {
            let lines = fortis_agents::markers::lines(text);
            Some(lines[..span.begin].iter().chain(&lines[span.end + 1..]).map(|l| format!("{l}\n")).collect())
        }
        Err(_) => None,
    }
}

/// Whether the package's `held` text is still as the starter wrote `wrote`: byte for byte, or for `AGENTS.md`, outside
/// its generated part.
fn as_written(path: &Path, held: &[u8], wrote: &str) -> bool {
    if held == wrote.as_bytes() {
        return true;
    }
    path == Path::new(AGENTS) && std::str::from_utf8(held).ok().and_then(human_part).is_some_and(|h| Some(h) == human_part(wrote))
}

/// What growing a package that holds `before`'s starter into `after`'s does to the package in `folder`: the files to
/// write, or what is in the way. A file the two starters hold alike is the person's to keep, changed or not; one the
/// package holds as `after` has it is left. `src/errors.ft` changed by the person is kept, with the layer's errors that
/// it lacks added (`errors_added`); one it declares otherwise is in the way, and so is the file when it does not parse.
fn changes<'a>(folder: &Path, before: &Files, after: &'a Files) -> std::io::Result<Result<Vec<ToWrite<'a>>, InWay>> {
    let (mut writes, mut in_way) = (Vec::new(), InWay::default());
    for (path, text) in after {
        if before.get(path) == Some(text) {
            continue;
        }
        if path.starts_with("migrations") {
            in_way.files.extend(same_number(folder, path));
        }
        if folder.join(path).is_dir() {
            in_way.files.push(path.clone());
            continue;
        }
        match std::fs::read(folder.join(path)) {
            Err(e) if e.kind() == ErrorKind::NotFound => writes.push((path, Cow::Borrowed(text.as_str()), Written::New)),
            Err(e) => return Err(e),
            Ok(held) if held == text.as_bytes() => {}
            Ok(held) if before.get(path).is_some_and(|wrote| as_written(path, &held, wrote)) => writes.push((path, Cow::Borrowed(text.as_str()), Written::Changed)),
            Ok(held) if path.as_path() == Path::new(ERRORS) => {
                match std::str::from_utf8(&held).ok().and_then(|held| errors_added(before.get(path).map(String::as_str), text, held)) {
                    Some(Ok((_, added))) if added.is_empty() => {}
                    Some(Ok((kept, added))) => writes.push((path, Cow::Owned(kept), Written::Kept(added))),
                    Some(Err(clashes)) => in_way.errors.extend(clashes),
                    None => in_way.files.push(path.clone()),
                }
            }
            Ok(_) => in_way.files.push(path.clone()),
        }
    }
    Ok(if in_way == InWay::default() { Ok(writes) } else { Err(in_way) })
}

/// Write each file beside its place first, and then move them all into place, so that a write that fails leaves the
/// package as it was. The folders a new file needs are made, and those it made are removed again when a write fails.
fn write_over(folder: &Path, writes: &[ToWrite]) -> Result<(), String> {
    let (mut made, mut written): (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>) = (Vec::new(), Vec::new());
    let mut failed = None;
    for (path, text, _) in writes {
        let place = folder.join(path);
        let parents: Vec<&Path> = place.ancestors().skip(1).take_while(|parent| *parent != folder).collect();
        for parent in parents.into_iter().rev() {
            if failed.is_none() && !parent.exists() {
                match std::fs::create_dir(parent) {
                    Ok(()) => made.push(parent.to_path_buf()),
                    Err(e) => failed = Some(format!("cannot make {}: {e}", shown(parent))),
                }
            }
        }
        if failed.is_some() {
            break;
        }
        let temporary = place.with_file_name(format!("{}.fortis-new", place.file_name().unwrap_or_default().to_string_lossy()));
        let wrote = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).and_then(|mut file| file.write_all(text.as_bytes()));
        match wrote {
            Ok(()) => written.push((temporary, place)),
            Err(e) => {
                let _ = std::fs::remove_file(&temporary);
                failed = Some(format!("cannot write {}: {e}", shown(&temporary)));
                break;
            }
        }
    }
    if let Some(why) = failed {
        for (temporary, _) in &written {
            let _ = std::fs::remove_file(temporary);
        }
        for folder in made.iter().rev() {
            let _ = std::fs::remove_dir(folder);
        }
        return Err(why);
    }
    for (temporary, place) in &written {
        std::fs::rename(temporary, place).map_err(|e| format!("cannot move {} to {}: {e}", shown(temporary), shown(place)))?;
    }
    Ok(())
}

/// A path in the package as the templates write it, with `/` on every host.
fn slashed(path: &Path) -> String {
    path.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// The layers of `layers` in words: `the data layer`, `the data and app layers`.
fn named(layers: &[&str]) -> String {
    match layers {
        [one] => format!("the {one} layer"),
        [first @ .., last] => format!("the {} and {last} layers", first.join(", ")),
        [] => "no layer".into(),
    }
}

/// `fortis new [PATH] --upgrade --data|--app`: grow the package in `folder` into `starter`.
fn grow(folder: &Path, starter: &Starter) -> ExitCode {
    if starter.over.is_none() {
        let layered: Vec<&str> = STARTERS.iter().filter(|s| s.over.is_some()).map(|s| s.option).collect();
        return stop(2, &format!("{UPGRADE} grows a package with {}; start a new one with fortis new NAME{}{}", layered.join(" or "), if starter.option.is_empty() { "" } else { " " }, starter.option));
    }
    let Some(name) = package_name(folder) else {
        return stop(1, &format!("{} holds no package, a project.yaml with a name: {UPGRADE} grows one that `fortis new NAME --cli` or `--data` started", shown(folder)));
    };
    let templates = fortis_names::library::repo_root().join("reference").join("templates");
    let chain = folders(starter);
    let mut stages = Vec::new();
    for end in 1..=chain.len() {
        match stage(&templates, &chain[..end], &name) {
            Ok(files) => stages.push(files),
            Err((template, e)) => return stop(3, &format!("cannot read this toolchain's template {}: {e}", shown(&template))),
        }
    }
    let had = layers_had(folder, &stages);
    let adds = &chain[had + 1..];
    if adds.is_empty() {
        let _ = writeln!(std::io::stdout(), "{name} has {} already: nothing was changed", named(&chain[1..]));
        return ExitCode::SUCCESS;
    }
    let writes = match changes(folder, &stages[had], &stages[chain.len() - 1]) {
        Ok(Ok(writes)) => writes,
        Ok(Err(in_way)) => {
            let mut why = Vec::new();
            if !in_way.files.is_empty() {
                let listed: String = in_way.files.iter().map(|path| format!("\n  {}", slashed(path))).collect();
                why.push(format!(
                    "these are in the way, changed since `fortis new` wrote them or a migration with the number of one \
                     it writes:{listed}\nMove each out of the package's folder and run it again, then bring your changes \
                     into the new file."
                ));
            }
            if !in_way.errors.is_empty() {
                let listed: String = in_way.errors.iter().map(|(error, line)| format!("\n  {error} ({ERRORS}:{line})")).collect();
                why.push(format!(
                    "{ERRORS}, which it keeps and adds the layer's errors to, declares or imports these otherwise:{listed}\nGive each of \
                     yours another name, and change its uses, or write it as the layer does; then run it again."
                ));
            }
            return stop(1, &format!(
                "nothing was changed: {UPGRADE} {} writes {}, and {}\n{UPGRADE} grows a package that `fortis new NAME --cli` \
                 or `--data` started.",
                starter.option,
                named(adds),
                why.join("\nAnd ")
            ));
        }
        Err(e) => return stop(3, &format!("cannot read {}: {e}", shown(folder))),
    };
    #[cfg(unix)]
    let _whole = Uninterrupted::begin();
    if let Err(why) = write_over(folder, &writes) {
        return stop(3, &why);
    }
    // the generated part of AGENTS.md, from the grown package (X-1416)
    let regenerated = writes.iter().any(|(path, _, _)| path.as_path() == Path::new(AGENTS)).then(|| regenerate(folder));
    let mut said = format!("{name}: added {}\n", named(adds));
    for (path, _, written) in &writes {
        said += &match written {
            Written::New => format!("  {:<9}{}\n", "new", slashed(path)),
            Written::Changed => format!("  {:<9}{}\n", "changed", slashed(path)),
            Written::Kept(added) => format!("  {:<9}{} ({} added at its end)\n", "kept", slashed(path), added.join(", ")),
        };
    }
    if folder != Path::new(".") {
        said += &format!("cd {}\n", shown(folder));
    }
    let (run, does) = starter.run;
    said += &format!("fortis test .    # run its tests\n{run:<15}  # {does}\n");
    if regenerated == Some(false) {
        said += "AGENTS.md holds the starter's generated part, because the grown package does not check: run fortis agents --write . once it does\n";
    }
    let _ = std::io::stdout().write_all(said.as_bytes());
    ExitCode::SUCCESS
}

/// Generate the part of the grown package's `AGENTS.md` again, in this process: whether it was (the package checks),
/// or the file keeps the starter's part. A file with no part is left as the starter wrote it.
fn regenerate(folder: &Path) -> bool {
    let path = folder.join(AGENTS);
    let Ok(Some(text)) = fortis_agents::markers::readable(&path) else { return false };
    if !matches!(fortis_agents::markers::find(&text), Ok(Some(_))) {
        return true;
    }
    let Ok(part) = crate::agents_cmd::generate(folder, None) else { return false };
    match fortis_agents::markers::written(&text, &part) {
        Ok(new) if new == text => true,
        Ok(new) => fortis_agents::markers::replace(&path, &new).is_ok(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_the_manifest_takes_and_an_import_can_write() {
        for name in ["shop", "shop.orders", "_", "a1_b", "x.test", "tests", "main", "fortis_shop", "fortisan.x"] {
            assert_eq!(refusal(name), None, "{name}");
        }
        for (name, words) in [
            ("", "is not lower-case"), (".", "is not lower-case"), ("..", "is not lower-case"), ("my-app", "is not lower-case"), ("Shop", "is not lower-case"),
            ("2048", "is not lower-case"), ("shop.", "is not lower-case"), ("a b", "is not lower-case"), ("caf\u{e9}", "is not lower-case"), ("shop\n", "is not lower-case"),
            ("./shop", "is a path"), ("/shop", "is a path"), ("shop/", "is a path"), ("a\\b", "is a path"), ("../shop", "is a path"),
            ("test", "the keyword `test`"), ("view.shop", "the keyword `view`"), ("fortis", "the standard library"), ("fortis.shop", "the standard library"),
        ] {
            assert!(refusal(name).is_some_and(|why| why.contains(words)), "{name:?}: {:?}", refusal(name));
        }
    }

    /// X-1416: only the person's part of AGENTS.md is compared with the starter's; the generated part never is.
    #[test]
    fn agents_md_is_compared_outside_its_generated_part() {
        use fortis_agents::markers::{BEGIN, END};
        let wrote = format!("# Working here\n\nText.\n\n{BEGIN}\n## This package\nrow\n{END}\n");
        let regenerated = wrote.replace("row\n", "row\nanother row\n");
        let agents = Path::new(AGENTS);
        assert!(as_written(agents, wrote.as_bytes(), &wrote));
        assert!(as_written(agents, regenerated.as_bytes(), &wrote), "a regenerated part is still as written");
        assert!(!as_written(agents, regenerated.replace("Text.", "Mine.").as_bytes(), &wrote), "a changed human part is in the way");
        assert!(!as_written(agents, format!("{BEGIN}\n").as_bytes(), &wrote), "malformed markers are in the way");
        // any other file is compared byte for byte
        assert!(!as_written(Path::new("README.md"), regenerated.as_bytes(), &wrote));
        assert_eq!(human_part(&wrote).as_deref(), Some("# Working here\n\nText.\n\n"));
        assert_eq!(human_part("no part\n").as_deref(), Some("no part\n"));
    }

    #[test]
    fn a_refusal_suggests_the_nearest_name() {
        for (name, near) in [
            ("my-app", Some("my_app")), ("My App", Some("my_app")), ("apps/shop/", Some("shop")), ("./shop", Some("shop")), ("C:\\work\\Shop", Some("shop")),
            ("test", Some("my_test")), ("2048", Some("my_2048")), ("", None), ("..", None), ("/", None), ("--", None), ("caf\u{e9}", None),
        ] {
            assert_eq!(suggestion(name).as_deref(), near, "{name:?}");
        }
    }

    /// `fortis new --upgrade` keeps the person's `src/errors.ft` and adds the layer's errors that it lacks, by name, at its
    /// end; one that it declares otherwise stops the upgrade (X-1372; the owner's convention of 9 December 2026).
    #[test]
    fn the_persons_errors_are_kept_and_the_layers_added() {
        const HEAD: &str = "// The errors this package exports.\n\n";
        const COMMAND: &str = "export error UnknownCommand {\n  code: \"cli.unknown_command\"\n  payload { name: String }\n}\n";
        const NOTE: &str = "export error NoSuchNote {\n  code: \"notes.no_such_note\"\n  payload { id: Int }\n}\n";
        const MINE: &str = "export error Busy {\n  code: \"tool.busy\"\n}\n";
        const LAID: &str = "export   error NoSuchNote {\n    code:   \"notes.no_such_note\"\n    payload { id : Int }\n}\n";
        let cli = format!("{HEAD}{COMMAND}");
        let data = format!("{HEAD}{COMMAND}\n{NOTE}");
        // (case, the starter's file the package has, the layer's, the person's, Some(Ok(the text kept, the names added)),
        // Some(Err(each error declared otherwise and its line)), or None when a text does not parse)
        type Want = Option<Result<(String, Vec<&'static str>), Vec<(&'static str, usize)>>>;
        let cases: Vec<(&str, Option<String>, String, String, Want)> = vec![
            ("an error of the person's is kept, and the layer's missing one added", Some(cli.clone()), data.clone(), format!("{cli}\n{MINE}"),
             Some(Ok((format!("{cli}\n{MINE}\n{NOTE}"), vec!["NoSuchNote"])))),
            ("the layer's error held alike, in another layout, is not added again", Some(cli.clone()), data.clone(), format!("{cli}\n{MINE}\n{LAID}"),
             Some(Ok((format!("{cli}\n{MINE}\n{LAID}"), vec![])))),
            ("an error of the person's with the layer's name is in the way", Some(cli.clone()), data.clone(),
             format!("{cli}\nexport error NoSuchNote {{\n  code: \"notes.missing\"\n}}\n"), Some(Err(vec![("NoSuchNote", 8)]))),
            ("a class of the person's with the layer's name is in the way", Some(cli.clone()), data.clone(),
             format!("{cli}\nclass NoSuchNote {{\n  id: Int\n}}\n"), Some(Err(vec![("NoSuchNote", 8)]))),
            ("an error both starters hold alike is the person's to change", Some(cli.clone()), data.clone(),
             format!("{HEAD}export error UnknownCommand {{\n  code: \"cli.unknown_command\"\n  payload {{ name: String }}\n  message: \"no `${{name}}`\"\n}}\n"),
             Some(Ok((format!("{HEAD}export error UnknownCommand {{\n  code: \"cli.unknown_command\"\n  payload {{ name: String }}\n  message: \"no `${{name}}`\"\n}}\n\n{NOTE}"), vec!["NoSuchNote"])))),
            ("and to remove", Some(cli.clone()), data.clone(), format!("{HEAD}{MINE}"), Some(Ok((format!("{HEAD}{MINE}\n{NOTE}"), vec!["NoSuchNote"])))),
            ("an error's documentation comment comes with it", Some(cli.clone()), format!("{HEAD}{COMMAND}\n// A note that is not there.\n{NOTE}"), format!("{cli}\n{MINE}"),
             Some(Ok((format!("{cli}\n{MINE}\n// A note that is not there.\n{NOTE}"), vec!["NoSuchNote"])))),
            ("a file without a final line break gains one, then a blank line", Some(cli.clone()), data.clone(), format!("{cli}\n{}", MINE.trim_end()),
             Some(Ok((format!("{cli}\n{MINE}\n{NOTE}"), vec!["NoSuchNote"])))),
            ("a file ending in a blank line gains no second one", Some(cli.clone()), data.clone(), format!("{cli}\n{MINE}\n"),
             Some(Ok((format!("{cli}\n{MINE}\n{NOTE}"), vec!["NoSuchNote"])))),
            ("a file whose lines end CR LF keeps them", Some(cli.clone()), data.clone(), format!("{cli}\n{MINE}").replace('\n', "\r\n"),
             Some(Ok((format!("{cli}\n{MINE}\n{NOTE}").replace('\n', "\r\n"), vec!["NoSuchNote"])))),
            ("an empty file gains the errors alone", Some(cli.clone()), data.clone(), String::new(), Some(Ok((format!("{NOTE}"), vec!["NoSuchNote"])))),
            ("with no file in the starter, each of the layer's errors is its own", None, data.clone(), MINE.to_string(),
             Some(Ok((format!("{MINE}\n{COMMAND}\n{NOTE}"), vec!["UnknownCommand", "NoSuchNote"])))),
            ("a file that does not parse is read no further", Some(cli.clone()), data.clone(), format!("{cli}\nexport error {{\n"), None),
            ("a name the file imports that the layer declares is in the way", Some(cli.clone()), data.clone(),
             format!("import demo.other {{ NoSuchNote }}\n{cli}"), Some(Err(vec![("NoSuchNote", 1)]))),
        ];
        for (case, before, after, held, want) in cases {
            let got = errors_added(before.as_deref(), &after, &held);
            let want = want.map(|w| w.map(|(text, names)| (text, names.into_iter().map(String::from).collect::<Vec<_>>())).map_err(|e| e.into_iter().map(|(n, l)| (n.to_string(), l)).collect::<Vec<_>>()));
            assert_eq!(got, want, "{case}");
        }
    }
}
