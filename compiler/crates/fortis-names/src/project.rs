//! project.yaml and package loading (Language Reference 4.1-4.3, 4.6): a port of conformance/tools/project.py.

use std::collections::{BTreeMap, BTreeSet};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fortis_diag::paths::{canonical, shown};
use fortis_syntax::characters;
use fortis_syntax::view::{declarations, imports, DeclInfo, ImportInfo, N};
use fortis_syntax::{parse_module_located, Parsed};

/// `specs` and `features` are feature tracing's (v0.9 R11; X-349): read and stored raw here, judged by `fortis trace`.
/// `edition` is the package's edition (LR 4.8; X-1244), judged by `manifest_edition`.
pub const MANIFEST_KEYS: &[&str] = &["schema", "name", "version", "edition", "exports", "dependencies", "entry", "root", "kits", "targets", "lint", "architecture", "specs", "features"];

thread_local! { static TEST_MODULES: Cell<bool> = const { Cell::new(true) }; }

/// Whether this command's projection keeps test-only modules and test bodies (`run` and `build` strip them).
pub fn test_modules_included() -> bool {
    TEST_MODULES.with(Cell::get)
}

/// One command's package projection. Nested checks restore their caller's mode.
pub fn with_test_modules<T>(enabled: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore { fn drop(&mut self) { TEST_MODULES.with(|m| m.set(self.0)); } }
    let _restore = Restore(TEST_MODULES.with(|m| m.replace(enabled)));
    f()
}

/// Whether this command keeps test syntax (`check` and `test`); `run`, `build`, `vm` and `native` do not.
pub fn test_modules_enabled() -> bool { TEST_MODULES.with(Cell::get) }

/// Remove test syntax by grammar identity, preserving source positions.
pub fn program_tree(node: &mut fortis_syntax::Node) {
    use fortis_syntax::Child;
    node.children.retain(|c| !matches!(c, Child::Node(n) if matches!(n.name(), "testDecl" | "propertyDecl" | "examplesBlock")));
    for c in &mut node.children { if let Child::Node(n) = c { program_tree(n); } }
}

pub fn ignored_sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(base) = stack.pop() {
        let entries = std::fs::read_dir(&base).into_iter().flatten().filter_map(Result::ok);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name();
                if entry.file_type().map_or(false, |t| t.is_symlink()) || name == ".git"
                    || (base == dir && (name == "src" || name == "tests")) || path.join("project.yaml").is_file() { continue; }
                stack.push(path);
            } else if source_name(&entry.file_name().to_string_lossy()) { out.push(path); }
        }
    }
    out.sort();
    out
}

/// Whether a file name is a source file's: `NAME.ft`, with a name before the extension (LR 4.2).
pub fn source_name(name: &str) -> bool {
    name.len() > 3 && name.ends_with(".ft")
}

/// The module path of a package-relative file (LR 4.2), written with `/`: `src/a/b.ft` is `a.b` and `tests/a/b.ft` is
/// `tests.a.b`; None for any other file. This, `Layout` and `module_of_file` are the one mapping from files to modules
/// that the package walk, the workspace, the daemon and the servers share (X-1293). The Python loader's `module_key`
/// (conformance/tools/project.py) is this function; tests/cases/names/module_map.json holds their cases.
pub fn module_key(rel: &str) -> Option<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (root, rest) = parts.split_first()?;
    let prefix = match *root {
        "src" => "",
        "tests" => "tests.",
        _ => return None,
    };
    let (last, dirs) = rest.split_last()?;
    if !source_name(last) || dirs.iter().any(|d| d.is_empty() || *d == "." || *d == "..") {
        return None;
    }
    let mut segments: Vec<&str> = dirs.to_vec();
    segments.push(&last[..last.len() - 3]);
    Some(format!("{prefix}{}", segments.join(".")))
}

/// A path with `.` and `..` collapsed lexically, made absolute against the current directory first.
pub fn lexical(path: &Path) -> PathBuf {
    let absolute = absolute_path(path);
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// A path below `dir`, relative to it and written with `/`; None when it is not below it.
fn relative_to(dir: &Path, file: &Path) -> Option<String> {
    let rel = lexical(file).strip_prefix(lexical(dir)).ok()?.to_path_buf();
    let parts: Option<Vec<String>> = rel.components().map(|c| match c {
        std::path::Component::Normal(s) => s.to_str().map(str::to_string),
        _ => None,
    }).collect();
    parts.filter(|p| !p.is_empty()).map(|p| p.join("/"))
}

/// The package a `.ft` file is a module of, and its module path: the nearest directory above it that holds a
/// `project.yaml`, when `module_key` maps the file's path relative to it (LR 4.2). A nested package's files are its own
/// (the walk does not enter it), and a file outside the `src/` and `tests/` of its nearest package is no module.
/// The paths are lexical (`lexical`): nothing is resolved through a link. A file below a directory link under `src/`
/// or `tests/` is no module, since the walk (`Layout::read`) follows no such link (X-1293; D-2022).
pub fn module_of_file(file: &Path) -> Option<(PathBuf, String)> {
    let file = lexical(file);
    let dir = file.ancestors().skip(1).find(|d| d.join("project.yaml").is_file())?;
    let rel = relative_to(dir, &file)?;
    let key = module_key(&rel)?;
    if below_directory_link(dir, &rel) {
        return None;
    }
    Some((dir.to_path_buf(), key))
}

/// Whether a package-relative path (`src/a/b.ft`) lies below a directory link under its root (`src/a` a link), which
/// the walk does not enter. The root itself may be a link, and so may the file: the walk follows both.
pub fn below_directory_link(dir: &Path, rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut at = dir.join(parts[0]);
    for part in parts.iter().take(parts.len().saturating_sub(1)).skip(1) {
        at.push(part);
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// The package a file lies in without being a module of it (LR 4.2): the nearest directory above it that holds a
/// `project.yaml`, when the file is outside that package's `src/` and `tests/` (a script beside the package, checked
/// alone). Its name and the names of its dependencies other than the standard ones, from its manifest; None when the
/// file is a module, lies in no package, or the manifest does not load. An import of one of them from such a file
/// can never resolve, and is refused (X-1293; D-1954).
pub fn outside_package(file: &Path) -> Option<(String, Vec<String>)> {
    let file = lexical(file);
    let dir = file.ancestors().skip(1).find(|d| d.join("project.yaml").is_file())?;
    if module_of_file(&file).is_some() {
        return None;
    }
    let manifest = read_manifest(&dir.join("project.yaml")).ok()?;
    let name = manifest.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("name", MValue::Str(s)) => Some(s.clone()),
        _ => None,
    })?;
    let dependencies = manifest.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("dependencies", MValue::Map(d)) => Some(d.iter().map(|(n, _)| n.clone()).filter(|n| !crate::compat::is_standard(n)).collect()),
        _ => None,
    }).unwrap_or_default();
    Some((name, dependencies))
}

/// The package of `outside_package`'s that an import path names: the longest prefix of the path that is the package's
/// name or one of its dependencies'.
pub fn outside_import(path: &[String], package: &(String, Vec<String>)) -> Option<String> {
    (1..=path.len()).rev().map(|i| path[..i].join(".")).find(|p| *p == package.0 || package.1.contains(p))
}

/// A package's source layout (LR 4.2): each source file under its `src/` and `tests/`, by its package-relative path
/// written with `/` (and the path it is read at), and whether `src/tests/` and `tests/` are directories. `Package::load`
/// reads it from disk; the workspace adds the files an editor holds that are not on disk (an unsaved module), so that
/// the held texts are judged by the very rules that judge them saved (X-1293; D-1950).
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub files: BTreeMap<String, PathBuf>,
    pub src_tests: bool,
    pub tests: bool,
}

impl Layout {
    /// The layout on disk: the walk of `src/` and `tests/`, which follows no directory link below them and does not
    /// enter a nested package (a directory holding a `project.yaml`: LR 4.2).
    pub fn read(dir: &Path) -> Layout {
        let mut layout = Layout {
            src_tests: dir.join("src").join("tests").is_dir(),
            tests: dir.join("tests").is_dir(),
            ..Layout::default()
        };
        for root in ["src", "tests"] {
            let mut stack = vec![(dir.join(root), root.to_string())];
            while let Some((d, rel)) = stack.pop() {
                if d.join("project.yaml").is_file() {
                    continue;
                }
                let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&d).map(|rd| rd.filter_map(Result::ok).collect()).unwrap_or_default();
                for entry in entries {
                    let p = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    let here = format!("{rel}/{name}");
                    if p.is_dir() {
                        if !p.is_symlink() {
                            stack.push((p, here));
                        }
                    } else if module_key(&here).is_some() {
                        layout.files.insert(here, p);
                    }
                }
            }
        }
        layout
    }

    /// Add a file that is not on disk, as if saved there (an editor's unsaved module): true when it is a source file
    /// of the package at `dir` (`module_of_file` places it there). Its path is spelled from `dir`, as the walk spells
    /// the files it finds.
    pub fn add(&mut self, dir: &Path, file: &Path) -> bool {
        let Some((owner, _)) = module_of_file(file) else { return false };
        if owner != lexical(dir) {
            return false;
        }
        let Some(rel) = relative_to(dir, file) else { return false };
        if rel.starts_with("src/tests/") {
            self.src_tests = true;
        }
        if rel.starts_with("tests/") {
            self.tests = true;
        }
        self.files.entry(rel.clone()).or_insert_with(|| dir.join(&rel));
        true
    }

    /// The modules: (module path, file, test-only), in module path order; or the refusal, `E-NAM-011` at the
    /// manifest (LR 4.2): `tests/` beside `src/tests/`, or a module path two files give (a test-only path an ordinary
    /// file also gives, or two files of one root such as `src/a.b.ft` and `src/a/b.ft`), naming both. Of several
    /// collisions, the first module path's is reported.
    pub fn modules(&self, dir: &Path) -> Result<Vec<(String, PathBuf, bool)>, ManifestError> {
        if self.tests && self.src_tests {
            return Err(ManifestError(format!("E-NAM-011: {}/project.yaml: `tests/` and `src/tests/` cannot coexist: both use the package's tests module path", shown(&dir))));
        }
        let mut by_key: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for rel in self.files.keys() {
            if let Some(key) = module_key(rel) {
                by_key.entry(key).or_default().push(rel);
            }
        }
        let mut out = Vec::new();
        for (key, rels) in by_key {
            let test = |r: &&String| r.starts_with("tests/");
            if rels.len() > 1 {
                let message = match (rels.iter().find(|r| !test(r)), rels.iter().find(|r| test(r))) {
                    (Some(src), Some(tests)) => format!("test-only module path {key} also belongs to src/: {tests} and {src}"),
                    _ => format!("module path {key} is given by two files, {} and {}; a module path names one file", rels[0], rels[1]),
                };
                return Err(ManifestError(format!("E-NAM-011: {}/project.yaml: {message}", shown(&dir))));
            }
            let rel = rels[0];
            out.push((key, self.files[rel].clone(), test(&rel)));
        }
        Ok(out)
    }
}

/// Absolute I/O path, retaining parent components for the OS to resolve after links.
pub fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) }
}

/// A path made absolute, with `.` collapsed and each `..` collapsed as the operating system resolves it: lexically
/// when no symbolic link comes before it, so the spelling is kept, and through the links when one does, so
/// `alias/link/..` with `alias/link` a link to `real/sub` is `real` (D-2119; X-1108, X-1275). A path that does not
/// resolve collapses lexically. conformance/tools/project.py's `resolve_parents`; tests/cases/names/search_dir.json.
pub fn resolve_parents(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut linked = false;
    for c in absolute_path(path).components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if linked {
                    if let Ok(real) = canonical(&out) {
                        out = real;
                        linked = false;
                    }
                }
                out.pop();
            }
            c => {
                out.push(c.as_os_str());
                linked = linked || std::fs::symlink_metadata(&out).is_ok_and(|m| m.file_type().is_symlink());
            }
        }
    }
    out
}

/// The directory a package's dependencies are found in (LR 4.1): the one that holds the package directory, the
/// parent of `resolve_parents`'s path, so `.`, `..` and an absolute spelling of one package search one directory
/// (X-1275), and a `..` after a link searches beside the package the operating system resolves (D-2119). Every
/// command of fortisc, the workspace and the daemon take it here; conformance/tools/project.py's `search_dir`.
pub fn search_dir(dir: &Path) -> PathBuf {
    let resolved = resolve_parents(dir);
    resolved.parent().map_or(resolved.clone(), Path::to_path_buf)
}

/// A package's file, opened for reading, and only a regular one (a link to one included): a pipe that another process puts in its
/// place after the walk has looked at it is opened without waiting for its other end, seen here and refused, so no command
/// hangs on it. conformance/tools/project.py's `open_regular`.
pub fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK and O_NOCTTY, as fortis-runtime's confined opens name them; a regular file is read the same with them
        open.custom_flags(if cfg!(any(target_os = "macos", target_os = "ios")) { 0x4 | 0x2_0000 } else { 0o4000 | 0o400 });
    }
    let file = open.open(path)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(std::io::Error::other("not a regular file")) }
}

/// Validate the walked tree before excluding digest outputs; never hide a failed read. A refusal names the entry. A file of `src/`
/// or `tests/` is read whole; of any other, whose size nothing bounds (a site's video, a sparse file), the first part (X-1366).
pub fn package_files(dir: &Path) -> Result<Vec<PathBuf>, ManifestError> {
    use std::io::Read;
    let named = |path: &Path| shown(path.strip_prefix(dir).unwrap_or(path));
    let unreadable = |path: &Path| ManifestError(format!("{}/project.yaml: cannot read package entry{}", shown(&dir), if path == dir { String::new() } else { format!(" {}", named(path)) }));
    let mut out = vec![];
    let mut stack = vec![(dir.to_path_buf(), true)];
    while let Some((base, included)) = stack.pop() {
        let entries = match std::fs::read_dir(&base) {
            Ok(entries) => entries,
            Err(e) if base == dir && e.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(&base).is_err() => continue,
            Err(_) => return Err(unreadable(&base)),
        };
        let mut entries = entries.collect::<Result<Vec<_>, _>>().map_err(|_| unreadable(&base))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            if name.to_str().is_none() {
                return Err(ManifestError(format!("{}/project.yaml: package file names must be UTF-8: {}", shown(&dir), named(&path))));
            }
            // Lock readability is E-NAM-020, judged by the lock reader.
            if base == dir && name == "fortis.lock" { continue; }
            let metadata = std::fs::metadata(&path).map_err(|_| unreadable(&path))?;
            let keep = included && !(base == dir && (name == "fortis.lock" ||
                (metadata.is_dir() && [".git", "build", "target"].iter().any(|n| name == *n))));
            if metadata.is_dir() {
                if !entry.file_type().map_err(|_| unreadable(&path))?.is_symlink() || (base == dir && (name == "src" || name == "tests")) {
                    stack.push((path, keep));
                }
            } else if keep {
                if !metadata.is_file() { return Err(unreadable(&path)); }
                let mut file = open_regular(&path).map_err(|_| unreadable(&path))?;
                let mut buffer = [0u8; 65536];
                let source = path.strip_prefix(dir).is_ok_and(|p| p.starts_with("src") || p.starts_with("tests"));
                while file.read(&mut buffer).map_err(|_| unreadable(&path))? != 0 && source {}
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug)]
pub struct ManifestError(pub String);

#[derive(Clone, Debug)]
pub enum MValue {
    Str(String),
    List(Vec<String>),
    Map(Vec<(String, String)>),
}

/// A manifest line without its comment (LR 4.1; X-1328): a `#` outside quotes that begins the line's text or follows a
/// blank (fortis-syntax's table) starts a comment running to the line's end, as in YAML, so a value never holds one
/// (`edition: 1  # may be left out` states edition 1). A quote, `"` or `'`, runs to the next of the same character.
/// conformance/tools/project.py's `without_comment`.
pub fn without_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut previous: Option<char> = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && previous.is_none_or(characters::blank) => return &line[..i],
            None => {}
        }
        previous = Some(c);
    }
    line
}

/// Why a value written quoted is malformed, or None (LR 4.1; X-1337): a value that opens a quote, `"` or `'`, ends at
/// the next of the same character, and only blanks and a comment may follow it on its line, so `"1.0.0"#v` and
/// `"1.0.0` are refused rather than read with their quotes. conformance/tools/project.py's `quote_problem`.
pub fn quote_problem(v: &str) -> Option<&'static str> {
    let v = characters::trim(v);
    let mut chars = v.char_indices();
    let (_, q) = chars.next().filter(|(_, c)| *c == '"' || *c == '\'')?;
    match chars.find(|(_, c)| *c == q) {
        None => Some("has no closing quote"),
        Some((end, _)) if end + q.len_utf8() != v.len() => Some("has text after its closing quote"),
        Some(_) => None,
    }
}

/// A one-value key's or an entry's value, unquoted; a malformed quote is refused at its line (X-1337).
fn quoted_value(path: &Path, number: usize, key: &str, v: &str) -> Result<String, ManifestError> {
    match quote_problem(v) {
        Some(problem) => Err(ManifestError(format!("{}:{number}: the value of `{key}` {problem}; a quoted value ends at its closing quote, and only blanks and a comment follow it", shown(&path)))),
        None => Ok(unquote(v)),
    }
}

fn unquote(v: &str) -> String {
    let v = characters::trim(v);
    let b: Vec<char> = v.chars().collect();
    if b.len() >= 2 && b[0] == b[b.len() - 1] && (b[0] == '"' || b[0] == '\'') {
        return b[1..b.len() - 1].iter().collect();
    }
    v.to_string()
}

/// The manifest quotas (PROG-SEC-01): a manifest past them is refused with `E-LIM-003` before it is read.
pub const MAX_MANIFEST_BYTES: usize = 1 << 20;
pub const MAX_MANIFEST_LINES: usize = 10_000;

/// Split one balanced flow map or list, keeping quoted commas inside items.
pub fn architecture_parts(raw: &str, opening: char) -> Result<Vec<&str>, String> {
    let bad = || "malformed architecture block".to_string();
    let (mut stack, mut quote, mut escaped, mut start, mut parts, mut closed) =
        (Vec::new(), None, false, 1, Vec::new(), false);
    let mut previous = None;
    for (i, c) in raw.char_indices() {
        let prev = previous; previous = Some(c);
        if let Some(q) = quote {
            if escaped { escaped = false; }
            else if c == '\\' && q == '"' { escaped = true; }
            else if c == q { quote = None; }
            continue;
        }
        if c == '#' && (i == 0 || prev.is_some_and(characters::blank)) { break; }
        if closed {
            if !characters::blank(c) { return Err(bad()); }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '[' | '{' => {
                if stack.is_empty() && (i != 0 || c != opening) { return Err(bad()); }
                stack.push(c);
            }
            ']' | '}' => {
                if stack.pop() != Some(if c == ']' { '[' } else { '{' }) { return Err(bad()); }
                if stack.is_empty() { parts.push(&raw[start..i]); closed = true; }
            }
            ',' if stack.len() == 1 => { parts.push(&raw[start..i]); start = i + 1; }
            _ => (),
        }
    }
    if quote.is_some() || !stack.is_empty() || !closed { return Err(bad()); }
    Ok(parts.into_iter().map(characters::trim).filter(|p| !p.is_empty()).collect())
}

/// Scan a complete inline architecture map before duplicate-key validation (LR 4.7).
pub fn architecture_pairs(raw: &str) -> Result<Vec<(String, String)>, String> {
    let bad = || "malformed architecture block".to_string();
    architecture_parts(raw, '{')?.into_iter().map(|p| {
        let (k, v) = p.split_once(':').ok_or_else(bad)?;
        if characters::trim(k).is_empty() || characters::trim(v).is_empty() { return Err(bad()); }
        Ok((unquote(k), characters::trim(v).to_string()))
    }).collect()
}

/// Each key's shape (LR 4.1; X-1229, D-1766). `lint`, `specs`, `features` and `edition` are judged by their own
/// readers below, and `architecture` by the architecture checker (E-ARC-004, LR 4.7). conformance/tools/project.py's
/// `MANIFEST_SHAPES` is this table.
pub const MANIFEST_SHAPES: &[(&str, &str)] = &[
    ("schema", "value"), ("name", "value"), ("version", "value"), ("entry", "value"), ("root", "value"),
    ("exports", "list"), ("kits", "list"), ("targets", "list"), ("dependencies", "section"),
];

/// How a value is written on its line: nothing (a section follows), a flow list, a flow map, or one value.
fn written_kind(value: &str) -> &'static str {
    if value.is_empty() { "section" } else if value.starts_with('[') { "list" } else if value.starts_with('{') { "map" } else { "value" }
}

/// The first key, in manifest order, written in a shape its key does not have, as (message, line), or None. A
/// one-value key is one value on its line; a list is `[...]` on its line; `dependencies` is a section whose every line
/// is `NAME: VERSION` (tests/cases/names/manifest_keys.json, shared with conformance/tools/project.py's
/// `manifest_shape`).
pub fn manifest_shape(written: &[(String, String, usize)], entries: &BTreeMap<String, Vec<(String, String, usize)>>) -> Option<(String, usize)> {
    for (key, value, line) in written {
        let kind = written_kind(value);
        match MANIFEST_SHAPES.iter().find(|(k, _)| k == key).map(|(_, s)| *s) {
            Some("value") if kind != "value" => return Some((format!("`{key}` must be one value, written `{key}: VALUE`"), *line)),
            Some("list") if kind != "list" || !value.ends_with(']') => return Some((format!("`{key}` must be a list, written `{key}: [NAME, ...]`"), *line)),
            Some("section") if kind != "section" => return Some((format!("`{key}` must be a section, one `NAME: VERSION` line per dependency"), *line)),
            Some("section") => {
                for (name, version, at) in entries.get(key).map(Vec::as_slice).unwrap_or_default() {
                    if name.is_empty() || written_kind(version) != "value" {
                        return Some((format!("dependency `{name}` must be written `NAME: VERSION`, with one version"), *at));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// What LR 3.3's package name is, as a refusal words it.
pub const NAME_GRAMMAR: &str = "lower-case segments joined by `.`, each a lower-case letter or `_` and then lower-case letters, digits and `_`";

/// LR 3.3's package name: lower-case segments joined by `.`, each a lower-case letter or `_` and then lower-case
/// letters, digits and `_` (D-2035; conformance/tools/project.py's `PACKAGE_NAME`).
pub fn package_name(name: &str) -> bool {
    name.split('.').all(|segment| {
        let mut chars = segment.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_') && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    })
}

pub fn read_manifest(path: &Path) -> Result<Vec<(String, MValue)>, ManifestError> {
    let metadata = std::fs::metadata(path).map_err(|_| ManifestError(format!("{}: cannot read manifest", shown(&path))))?;
    if !metadata.is_file() { return Err(ManifestError(format!("{}: cannot read package entry", shown(&path)))); }
    let text = std::fs::read_to_string(path).map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::InvalidData { "manifest is not UTF-8" } else { "cannot read manifest" };
        ManifestError(format!("{}: {reason}", shown(&path)))
    })?;
    // what a line, a blank and a character are: fortis-syntax's one table, the reference reader's too (X-1298)
    let lines = characters::lines(&text);
    if text.len() > MAX_MANIFEST_BYTES || lines.len() > MAX_MANIFEST_LINES {
        return Err(ManifestError(format!(
            "E-LIM-003: {}: a manifest of {} bytes and {} lines exceeds the budget of {MAX_MANIFEST_BYTES} bytes and {MAX_MANIFEST_LINES} lines",
            shown(&path),
            text.len(),
            lines.len()
        )));
    }
    // a manifest holds no control character and no line separator: the first is refused at its line, so that no
    // reader keeps, drops or splits at what another reads otherwise (LR 4.1; X-1298)
    if let Some((line, column, c)) = characters::first_refused(&text) {
        return Err(ManifestError(format!("{}:{line}: {}; a manifest holds none", shown(&path), characters::refused_message(column, c))));
    }
    let mut out: Vec<(String, MValue)> = Vec::new();
    // each key's value as written and its line, and each section's lines, for their shapes (X-1229)
    let mut written: Vec<(String, String, usize)> = Vec::new();
    let mut entries: BTreeMap<String, Vec<(String, String, usize)>> = BTreeMap::new();
    let mut current: Option<usize> = None;
    for (number, line) in lines.iter().copied().enumerate().map(|(i, l)| (i + 1, l)) {
        // a comment, a whole line or the end of one, is no part of the manifest's text (X-1328)
        let line = without_comment(line);
        if characters::trim(line).is_empty() {
            continue;
        }
        if line.starts_with("  ") && current.is_some() {
            let (k, v) = characters::trim(line).split_once(':').unwrap_or((characters::trim(line), ""));
            let section = out[current.unwrap()].0.clone();
            // a feature's flow line is kept as written, for `fortis trace` to judge (X-1195)
            let raw_value = ["lint", "architecture", "features"].contains(&section.as_str());
            let key = if section == "architecture" { unquote(k) } else { characters::trim(k).to_string() };
            let lines = entries.entry(section.clone()).or_default();
            // a section names each of its keys once, however the key is quoted: a repeat is refused before
            // compatibility and resolution, never read first-wins or last-wins (LR 4.1; X-1207, X-1229, D-1765)
            if lines.iter().any(|(existing, _, _)| unquote(existing) == unquote(&key)) {
                return Err(ManifestError(format!("{}:{number}: duplicate {section} key `{key}`", shown(&path))));
            }
            lines.push((key.clone(), characters::trim(v).to_string(), number));
            let value = if raw_value { characters::trim(v).to_string() } else { quoted_value(path, number, &key, v)? };
            if let MValue::Map(m) = &mut out[current.unwrap()].1 {
                m.push((key, value));
            }
            continue;
        }
        current = None;
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let (k, v) = (characters::trim(k).to_string(), characters::trim(v));
        // a manifest names each top-level key once: a repeat is refused, never read first-wins or last-wins (LR 4.1;
        // X-1225, D-1753), as conformance/tools/project.py's read_manifest refuses it, at the repeated line (D-1910)
        if out.iter().any(|(key, _)| key == &k) {
            return Err(ManifestError(if k == "lint" || k == "architecture" {
                format!("{}:{number}: duplicate {k} section", shown(&path))
            } else if k == "edition" {
                format!("{}:{number}: {}", shown(&path), crate::edition::stated_twice())
            } else {
                format!("{}:{number}: duplicate key `{k}`; a manifest names each key once", shown(&path))
            }));
        }
        if k == "architecture" && unquote(v).starts_with('{') {
            // A malformed scan belongs to E-ARC-004, even if an earlier key repeats.
            if let Ok(pairs) = architecture_pairs(&unquote(v)) {
                let mut seen = std::collections::BTreeSet::new();
                for (key, _) in pairs {
                    if !seen.insert(key.clone()) {
                        return Err(ManifestError(format!("{}:{number}: duplicate architecture key `{key}`", shown(&path))));
                    }
                }
            }
        }
        written.push((k.clone(), v.to_string(), number));
        if v.is_empty() {
            entries.insert(k.clone(), vec![]);
            out.push((k, MValue::Map(vec![])));
            current = Some(out.len() - 1);
        } else if v.starts_with('[') {
            let inner = v.trim_matches(|c| c == '[' || c == ']');
            let items = inner.split(',').filter(|x| !characters::trim(x).is_empty()).map(|x| quoted_value(path, number, &k, x)).collect::<Result<Vec<_>, _>>()?;
            out.push((k, MValue::List(items)));
        } else {
            let value = quoted_value(path, number, &k, v)?;
            out.push((k, MValue::Str(value)));
        }
    }
    for req in ["name", "version"] {
        if !out.iter().any(|(k, _)| k == req) {
            return Err(ManifestError(format!("{}: manifest lacks {req}", shown(&path))));
        }
    }
    for (k, _) in &out {
        if !MANIFEST_KEYS.contains(&k.as_str()) {
            return Err(ManifestError(format!(
                "{}: `{k}` is not a key of fortis.project/v1; configuration cannot add or remove checks, contracts or predicates (PROG-FND-04)",
                shown(&path)
            )));
        }
    }
    if let Some((message, line)) = manifest_shape(&written, &entries) {
        return Err(ManifestError(format!("{}:{line}: {message}", shown(&path))));
    }
    // a package's name is one every import can write and every reader can see (LR 3.3, 4.1; D-2035)
    if let Some((MValue::Str(name), (_, _, line))) = out.iter().find(|(k, _)| k == "name").map(|(_, v)| v).zip(written.iter().find(|(k, _, _)| k == "name")) {
        if !package_name(name) {
            return Err(ManifestError(format!("{}:{line}: package name {} is not {NAME_GRAMMAR}", shown(&path), characters::quote(name))));
        }
    }
    // a refusal of `lint`, `specs` or `features` names the line it concerns: the entry's, else the key's (LR 4.1; X-1298)
    let line_of = |(message, section, entry): (String, &str, Option<String>)| {
        let at = entry.and_then(|e| entries.get(section).and_then(|l| l.iter().find(|(k, _, _)| *k == e || unquote(k) == e).map(|(_, _, n)| *n)));
        let line = at.or_else(|| written.iter().find(|(k, _, _)| k == section).map(|(_, _, n)| *n)).unwrap_or(1);
        ManifestError(format!("{}:{line}: {message}", shown(&path)))
    };
    lint_settings_at(&out).map_err(line_of)?;
    trace_settings_at(&out).map_err(line_of)?;
    // an edition this toolchain does not know is refused before checking (4.8, X-1244), at the key's line, quoting the
    // value as written (D-2084)
    if manifest_edition(&out).is_err() {
        let (written_value, line) = written.iter().find(|(k, _, _)| k == "edition").map(|(_, v, n)| (v.clone(), *n)).unwrap_or_else(|| (String::new(), 1));
        return Err(ManifestError(format!("{}:{line}: {}", shown(&path), crate::edition::refusal(&written_value))));
    }
    Ok(out)
}

/// One feature of the manifest's `features:` section (v0.9 R11; X-349, X-1207): its name, its spec file and the
/// module prefixes that make it up, as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Feature {
    pub name: String,
    pub spec: String,
    pub modules: Vec<String>,
}

/// Feature tracing's manifest keys, their shape checked (X-1207): `specs`, the directories that hold spec Markdown,
/// and `features`, in manifest order. Everything else about them is `fortis trace`'s to judge (E-TRC-004).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TraceSettings {
    pub specs: Vec<String>,
    pub features: Vec<Feature>,
}

/// A path the manifest names for tracing: relative, inside the package, never empty.
fn package_relative(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('/') && !path.contains('\\') && !path.split('/').any(|c| c == "..")
}

/// A module path or prefix: dot-separated names, each a letter or `_` then letters, digits and `_`.
fn module_path(path: &str) -> bool {
    path.split('.').all(|s| {
        let mut cs = s.chars();
        cs.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A feature's name: a lower-case letter, then lower-case letters, digits, `-` and `_`.
fn feature_name(name: &str) -> bool {
    let mut cs = name.chars();
    cs.next().is_some_and(|c| c.is_ascii_lowercase()) && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// The shape of `specs` and `features` (LR 4.1; X-1207). `specs:` is a directory or a list of directories;
/// `features:` is a section with one flow line per feature, `name: { spec: FILE.md, modules: [MODULE, ...] }`, read
/// by the architecture block's flow reader. The paths must stay inside the package. The tables
/// tests/cases/names/manifest_tracing.json and conformance/tools/project.py's `trace_settings` agree with this.
pub fn trace_settings(manifest: &[(String, MValue)]) -> Result<TraceSettings, String> {
    trace_settings_at(manifest).map_err(|(message, _, _)| message)
}

/// `trace_settings`, its refusal with the section and the entry (a feature's name) whose line it concerns.
fn trace_settings_at(manifest: &[(String, MValue)]) -> Result<TraceSettings, (String, &'static str, Option<String>)> {
    let mut out = TraceSettings::default();
    let specs = |m: String| (m, "specs", None);
    match manifest.iter().find(|(k, _)| k == "specs").map(|(_, v)| v) {
        None => {}
        Some(MValue::Str(s)) => out.specs = vec![s.clone()],
        Some(MValue::List(items)) => out.specs = items.clone(),
        Some(MValue::Map(_)) => return Err(specs("`specs` must be a directory or a list of directories".into())),
    }
    if let Some(bad) = out.specs.iter().find(|s| !package_relative(s)) {
        return Err(specs(format!("`specs` entry `{bad}` must be a relative path inside the package")));
    }
    let features = match manifest.iter().find(|(k, _)| k == "features").map(|(_, v)| v) {
        None => return Ok(out),
        Some(MValue::Map(pairs)) => pairs,
        Some(_) => return Err(("`features` must be a section with one line per feature".into(), "features", None)),
    };
    for (name, raw) in features {
        feature(name, raw, &mut out).map_err(|m| (m, "features", Some(name.clone())))?;
    }
    Ok(out)
}

/// The edition a read manifest states (4.8): a manifest without `edition` is edition 1 (X-1244).
pub fn manifest_edition(manifest: &[(String, MValue)]) -> Result<u32, String> {
    match manifest.iter().find(|(key, _)| key == "edition") {
        None => Ok(1),
        Some((_, MValue::Str(value))) => crate::edition::parse(value),
        Some(_) => crate::edition::parse(""),
    }
}

/// One feature's line, judged and added to `out`.
fn feature(name: &str, raw: &str, out: &mut TraceSettings) -> Result<(), String> {
    if !feature_name(name) {
        return Err(format!("feature name `{name}` must start with a lower-case letter and hold only lower-case letters, digits, `-` and `_`"));
    }
    let malformed = || format!("malformed feature `{name}`: write `{name}: {{ spec: FILE.md, modules: [MODULE, ...] }}`");
    let pairs = architecture_pairs(raw).map_err(|_| malformed())?;
    let (mut spec, mut modules) = (None, None);
    for (key, value) in pairs {
        let slot = match key.as_str() {
            "spec" => &mut spec,
            "modules" => &mut modules,
            _ => return Err(format!("feature `{name}`: `{key}` is not a key of a feature, which has `spec` and `modules`")),
        };
        if slot.replace(value).is_some() {
            return Err(format!("feature `{name}`: duplicate key `{key}`"));
        }
    }
    let spec = unquote(&spec.ok_or_else(|| format!("feature `{name}` lacks `spec`"))?);
    let modules = modules.ok_or_else(|| format!("feature `{name}` lacks `modules`"))?;
    if !package_relative(&spec) || !spec.ends_with(".md") {
        return Err(format!("feature `{name}`: spec `{spec}` must be a Markdown file (`.md`) inside the package"));
    }
    let modules: Vec<String> = architecture_parts(&modules, '[').map_err(|_| malformed())?.into_iter().map(unquote).collect();
    if modules.is_empty() {
        return Err(format!("feature `{name}` names no modules"));
    }
    for (i, m) in modules.iter().enumerate() {
        if !module_path(m) {
            return Err(format!("feature `{name}`: `{m}` is not a module path"));
        }
        if modules[..i].contains(m) {
            return Err(format!("feature `{name}` names module `{m}` twice"));
        }
    }
    out.features.push(Feature { name: name.to_string(), spec, modules });
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LintSettings {
    pub configured: bool,
    pub strict: bool,
    pub local: bool,
}

pub fn lint_settings(manifest: &[(String, MValue)]) -> Result<LintSettings, String> {
    lint_settings_at(manifest).map_err(|(message, _, _)| message)
}

/// `lint_settings`, its refusal with the section and the entry (a lint key) whose line it concerns.
fn lint_settings_at(manifest: &[(String, MValue)]) -> Result<LintSettings, (String, &'static str, Option<String>)> {
    let at = |m: String, entry: Option<&str>| (m, "lint", entry.map(str::to_string));
    let Some((_, value)) = manifest.iter().find(|(key, _)| key == "lint") else { return Ok(LintSettings::default()); };
    let MValue::Map(lint) = value else { return Err(at("lint must be a map".into(), None)); };
    for (key, _) in lint {
        if !["level", "enable"].contains(&key.as_str()) { return Err(at(format!("unknown lint key `{key}`"), Some(key))); }
    }
    let get = |key: &str, default: &str| lint.iter().find(|(k, _)| k == key).map(|(_,v)| v.clone()).unwrap_or_else(|| default.into());
    let level = unquote(&get("level", "baseline"));
    if !["baseline", "strict"].contains(&level.as_str()) { return Err(at("lint.level must be baseline or strict".into(), Some("level"))); }
    let enable = get("enable", "[]");
    if !enable.starts_with('[') || !enable.ends_with(']') { return Err(at("lint.enable must be a list of lint names".into(), Some("enable"))); }
    let values: Vec<_> = enable[1..enable.len()-1].split(',').filter(|x| !characters::trim(x).is_empty()).map(unquote).collect();
    for value in &values {
        if value != "no-local-mutation" { return Err(at(format!("unknown lint name `{value}`"), Some("enable"))); }
    }
    Ok(LintSettings { configured: true, strict: level == "strict", local: values.iter().any(|v| v == "no-local-mutation") })
}

pub struct Module {
    pub path: String,
    pub file: PathBuf,
    pub parsed: Option<Arc<Parsed>>,
    /// why the module does not parse, with the file judgement's records for its text (D-1767)
    pub error: Option<fortis_syntax::ModuleError>,
}

impl Module {
    pub fn tree(&self) -> Option<N<'_>> {
        self.parsed.as_ref().map(|p| N::new(&p.root, &p.toks))
    }
    pub fn decls(&self) -> Vec<DeclInfo<'_>> {
        self.tree().map(declarations).unwrap_or_default()
    }
    pub fn imports(&self) -> Vec<ImportInfo<'_>> {
        self.tree().map(imports).unwrap_or_default()
    }
}

pub struct Package {
    pub dir: PathBuf,
    pub name: String,
    pub version: String,
    /// The package's edition (4.8): its modules are judged by it.
    pub edition: u32,
    pub exports: Vec<String>,
    pub entry: Option<String>,
    pub root: Option<String>,
    pub dependencies: Vec<(String, String)>,
    pub modules: BTreeMap<String, Module>,
    pub include_tests: bool,
    pub test_paths: BTreeSet<String>,
    pub ignored: Vec<PathBuf>,
    pub lint: LintSettings,
    pub architecture: Option<MValue>,
}

impl Package {
    /// The codes the errors of the package's modules declare, those of a module that does not parse, or that was not
    /// read yet, included (10.3; X-1364; conformance/tools/error_codes.py's `package_codes`).
    pub fn error_codes(&self) -> BTreeSet<String> {
        let unread = |m: &Module| std::fs::read_to_string(&m.file).ok().and_then(|s| fortis_syntax::lex(&s).ok()).map(|t| fortis_syntax::error_codes::declared(&t)).unwrap_or_default();
        self.modules.values().flat_map(|m| match (&m.error, &m.parsed) {
            (Some(e), _) => e.codes.clone(),
            (None, Some(_)) => fortis_syntax::error_codes::codes_of(&m.decls()),
            (None, None) => unread(m),
        }).collect()
    }

    /// The records of a module's text `src` judged on its own as `file` (`judge_module`), with the code suggested for an
    /// error without one as the package suggests it: from the module's path, and none the package declares (10.3;
    /// X-1364). `fmt` and `trace` read a module so, and refuse it with `check`'s records (X-1297).
    pub fn suggest_code(&self, records: &mut [fortis_diag::Record], module: &str, file: &str, src: &str) {
        use fortis_syntax::error_codes::{code_module, file_module, suggest_again, suggested};
        let Err(fortis_syntax::ModuleError { unnamed: Some((name, _)), codes, .. }) = fortis_syntax::parse_module_located(src) else { return };
        let alone = suggested(&file_module(file), &name, &codes);
        let taken = self.error_codes().union(&codes).cloned().collect();
        let module: Vec<String> = module.split('.').map(str::to_string).collect();
        suggest_again(records, &alone, &suggested(&code_module(&module, &self.name), &name, &taken));
    }

    pub fn load(dir: &Path) -> Result<Package, ManifestError> {
        Package::load_with(dir, &[])
    }

    /// The package at `dir` with `held` files added to its layout as if saved (`Layout::add`): each that is a source
    /// file of this package and not on disk is a module of it, judged by the same rules (X-1293). The workspace's
    /// unsaved modules come in this way, never by a module map of its own.
    pub fn load_with(dir: &Path, held: &[PathBuf]) -> Result<Package, ManifestError> {
        let m = read_manifest(&dir.join("project.yaml"))?;
        package_files(dir)?;
        let get = |k: &str| m.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
        let s = |v: Option<MValue>| match v {
            Some(MValue::Str(s)) => Some(s),
            _ => None,
        };
        let exports = match get("exports") {
            Some(MValue::List(l)) => l,
            _ => vec![],
        };
        let dependencies = match get("dependencies") {
            Some(MValue::Map(m)) => m,
            _ => vec![],
        };
        let include_tests = TEST_MODULES.with(Cell::get);
        let mut modules = BTreeMap::new();
        let mut test_paths = BTreeSet::new();
        let mut layout = Layout::read(dir);
        for file in held {
            layout.add(dir, file);
        }
        for (key, file, test) in layout.modules(dir)? {
            if test {
                test_paths.insert(key.clone());
            }
            if !test || include_tests {
                modules.insert(key.clone(), Module { path: key, file, parsed: None, error: None });
            }
        }
        let package = Package {
            lint: lint_settings(&m).expect("validated manifest"),
            architecture: get("architecture"),
            dir: dir.to_path_buf(),
            name: s(get("name")).unwrap_or_default(),
            version: s(get("version")).unwrap_or_default(),
            edition: manifest_edition(&m).expect("validated manifest"),
            exports,
            entry: s(get("entry")),
            root: s(get("root")),
            dependencies,
            modules,
            include_tests,
            test_paths,
            ignored: if include_tests { ignored_sources(dir) } else { vec![] },
        };
        if let Some(entry) = package.entry.as_ref().filter(|e| package.is_test_path(e)) {
            return Err(ManifestError(format!("{}/project.yaml: entry module {entry} is test-only; the entry must be under src/", shown(&dir))));
        }
        Ok(package)
    }

    /// An exported entry module also has a library role, so formatting preserves its API.
    pub fn migratable_entry(&self, module: &str) -> bool {
        self.entry.as_deref() == Some(module) && !self.exports.iter().any(|m| m == module)
    }

    pub fn is_test_path(&self, path: &str) -> bool {
        self.test_paths.contains(path) || (!self.include_tests && path.starts_with("tests.") && !self.modules.contains_key(path) && !self.dir.join("src/tests").is_dir())
    }

    /// Classify the resolved import, using the manifest's longest package prefix.
    pub fn is_test_import(&self, path: &[String]) -> bool {
        for split in (1..=path.len()).rev() {
            let owner = path[..split].join(".");
            if owner == self.name {
                let module = if split == path.len() { self.root.clone().unwrap_or_default() } else { path[split..].join(".") };
                return self.is_test_path(&module);
            }
            if owner == "fortis" || self.dependencies.iter().any(|(dep, _)| *dep == owner) { return false; }
        }
        false
    }

    pub fn identity(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    pub fn parse_all(&mut self) {
        for m in self.modules.values_mut() {
            // a module is read as the core sees it: elaborated when it uses the DI kit's heads (fortis-di)
            let src = fortis_di::source(std::path::Path::new(&m.file)).unwrap_or_default();
            match parse_module_located(&src) {
                Ok(mut p) => {
                    if !self.include_tests { program_tree(&mut p.root); }
                    m.parsed = Some(Arc::new(p));
                },
                Err(e) => m.error = Some(e),
            }
        }
    }
}

pub fn find_package_dir(search: &Path, name: &str, version: Option<&str>) -> Option<PathBuf> {
    if let Some(v) = version {
        let c = search.join(format!("{name}@{v}"));
        if c.is_dir() {
            return Some(c);
        }
    }
    let c = search.join(name);
    if c.is_dir() {
        Some(c)
    } else {
        None
    }
}


#[cfg(test)]
mod test_modules {
    use super::*;

    #[test]
    fn duplicate_architecture_settings_are_refused() {
        let dir = std::env::temp_dir().join(format!("fortis-architecture-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.yaml");
        for tail in ["architecture:\narchitecture:\n", "architecture:\n  style: hexagonal\n  style: onion\n", "architecture: {style: hexagonal, domain: [a, b], style: onion}\n", "architecture:\n  style: hexagonal\n  \"domain\": []\n  domain: []\n", "architecture:\n  style: hexagonal\n  domain: []\n  'domain': []\n"] {
            std::fs::write(&path, format!("name: shop\nversion: 1.0.0\n{tail}")).unwrap();
            assert!(read_manifest(&path).unwrap_err().0.contains("duplicate architecture"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn indented_architecture_keys_are_unquoted() {
        let dir = std::env::temp_dir().join(format!("fortis-k-architecture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.yaml");
        std::fs::write(&path, "name: shop\nversion: 1\narchitecture:\n  \"style\": hexagonal\n  'domain': [shop.domain]\n").unwrap();
        let manifest = read_manifest(&path).unwrap();
        let architecture = manifest.iter().find(|(key, _)| key == "architecture").unwrap();
        assert!(matches!(&architecture.1, MValue::Map(items) if items == &vec![
            ("style".to_string(), "hexagonal".to_string()),
            ("domain".to_string(), "[shop.domain]".to_string())]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mode_restored_after_nested_panic() {
        with_test_modules(false, || {
            let failure = std::panic::catch_unwind(|| with_test_modules(true, || {
                assert!(TEST_MODULES.with(Cell::get));
                panic!("unwind");
            }));
            assert!(failure.is_err());
            assert!(!TEST_MODULES.with(Cell::get));
        });
        assert!(TEST_MODULES.with(Cell::get));
    }

    #[test]
    fn projection_keeps_function_tokens_and_removes_all_test_bodies() {
        let mut parsed = fortis_syntax::parse_module("func value() Int => (7)\nexamples { test \"example\" { expect true } }\ntest \"separate\" { expect false }\n").unwrap();
        let tokens = |parsed: &fortis_syntax::Parsed| {
            let declarations = declarations(N::new(&parsed.root, &parsed.toks));
            declarations[0].node.tokens().iter().map(|t| (t.text.clone(), t.line, t.col)).collect::<Vec<_>>()
        };
        let before = tokens(&parsed);
        program_tree(&mut parsed.root);
        assert_eq!(declarations(N::new(&parsed.root, &parsed.toks)).iter().map(|d| d.kind).collect::<Vec<_>>(), vec!["func"]);
        assert_eq!(tokens(&parsed), before);
    }
}
