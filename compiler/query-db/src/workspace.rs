//! The workspace (v0.9 R2; Platform 11.4; PROG-AGT-01): one package as an editor or an agent sees it, its files as
//! last read from disk with the buffers an editor holds over them. The language server (`fortis lsp`) and the MCP
//! subset (`fortis mcp`) ask it, and nothing else, for a package's records.
//!
//! - `open(dir)` reads the package directory's inputs: each manifest and lockfile of the package set, and each module.
//! - `set_text(file, text)` holds an editor's buffer over a module; `clear_text(file)` lets the file on disk show
//!   through again. A buffer for a `.ft` file under the `src/` or `tests/` of a package of the set that is not on disk
//!   (an unsaved new module, or one whose file was deleted) is an added module: the records are those of the package
//!   with the buffer saved there (D-1743). Which files are modules, and which layouts are refused, is the package
//!   loader's to say: it is given every held file (`PackageSet::load_with`; X-1293). The package's own `src/` and
//!   `tests/` take a buffer even while its manifest does not load (`unchecked` says why it is not checked then). Any
//!   other file is refused.
//! - **A buffer is dropped only by `clear_text`, the client's word** (D-1922). Nothing read from disk drops one: a
//!   buffer over a module whose file is removed is an added module while the file could be one; a buffer that no
//!   package of the set could hold now (its package's manifest does not load, or no longer depends on it) is kept,
//!   checked by nothing, and is the module's text again as soon as the file is a module once more.
//! - `sync()` re-reads the inputs from disk: changed texts, added and removed modules, edited manifests.
//! - `records()` are exactly `fortisc check DIR`'s records for the package with the texts the workspace holds, the same
//!   records in the same order. `module_records(file)` are `fortisc check FILE`'s for one of its modules: the package
//!   check's records for the module, or one of its two fallbacks (`module_check`, which `fortisc check FILE` calls
//!   too; D-1742). With no buffers held and nothing changed on disk since `sync`, they are the very
//!   records `fortisc check DIR` prints (tests: fortisc/tests/workspace.rs). While the incremental database answers,
//!   they are read from the package's records with no check of the module's own (`module_check_held`; D-2422), and
//!   `formatting` gives what `fortis fmt FILE` reads of the package's check, with at most the module typed again.
//! - `snapshot()` is the SHA-256 of the inputs it holds, each input's path and text, so a reply that carries it names
//!   the state it describes.
//!
//! **The database (v0.9 R1, R2; X-1196).** `records` are the daemon's database's (`db::Db`) over the held texts: the
//! incremental queries for a package they model, the batch check over the held parses for any other, each equal to
//! `fortisc check DIR`'s on every package of the corpus (conformance/tools/daemon_check.py). A buffer is the module's
//! text in the database; `clear_text` gives it the text on disk again. `sync` gives the database each changed text of
//! the package's own modules, and opens it again when the set of modules, a manifest, the lockfile or a dependency's
//! module changed. A package the database refuses (one that uses the Dependency injection kit, full DI being v1.2), or
//! one with an added module, is answered by S0's batch path (X-1194): the calls `fortisc check DIR` makes, over the
//! held texts, each request. The
//! lockfile's digests are always those of the files on disk, as `fortisc check DIR` computes them.
//!
//! **A file outside every package** (R2; D-1695) is a workspace too: `open(file)` holds its one text, and `records` are
//! `fortisc check FILE`'s for it (the syntax judgement, then the module checked on its own, with the unused-import
//! lint and the kits' records), from the held text. A file under a package's `src/` or `tests/` is refused: the
//! workspace for it is its package's.
//!
//! The database holds `Rc`s, so a workspace is used on one thread.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fortis_diag::paths::{canonical, shown};
use fortis_diag::{Json, Record};
use fortis_names::project::ManifestError;
use fortis_names::resolve::{load_graph, manifest_record, rel, PackageSet};
use fortis_types::api::WarningOptions;
use fortis_names::sha256::sha256;

use crate::db::{normal, Db};

/// What formatting a module reads of its package's check (`Workspace::formatting`).
#[derive(Clone, Debug, PartialEq)]
pub enum Formatting<R> {
    /// the package resolver's records have an error, so no module is typed
    Unresolved,
    /// the check gives a record (an unused import's lint aside), so no stage that needs a check with none rewrites a module
    Records,
    /// the check gives none: what the caller read of the module's typer
    Accepted(R),
}

/// One package directory, its inputs as last read from disk, and an editor's buffers over its modules.
pub struct Workspace {
    /// the package directory as the caller named it: record messages that name a path spell it as given
    dir: PathBuf,
    /// every input as last read: each manifest and lockfile of the package set, and each module, by normal path
    disk: BTreeMap<PathBuf, String>,
    /// the modules among `disk`
    modules: BTreeSet<PathBuf>,
    /// an editor's buffers, by normal path
    buffers: BTreeMap<PathBuf, String>,
    /// the root package's own modules among `modules`: a change on disk to any other input opens the database again
    own: BTreeSet<PathBuf>,
    /// the directory of each package of the set, the root's first, by normal path
    packages: Vec<PathBuf>,
    /// the database over the held texts; none when it refuses the package (the batch path answers then)
    db: Option<Db>,
    /// why the database refuses the package as it is on disk (a module that uses the Dependency injection kit, or
    /// one that cannot be read), as `Db::open` says; the daemon refuses such a package (`refusal`)
    refused: Option<String>,
    /// `dir` is a file outside every package, checked alone
    standalone: bool,
}

/// Whether a file is a module of a package (LR 4.2; fortisc's `enclosing_package`): under the `src/` or `tests/` of
/// the nearest directory above it that holds a `project.yaml`.
fn in_package(file: &Path) -> bool {
    module_path(file).is_some()
}

/// A package directory's inputs as read from disk: each manifest and lockfile of its package set, and each module, by
/// normal path; which of them are modules and which are the root package's own; and each package's directory. The
/// workspace's `sync` and the daemon's `edit` read them the same way (D-1749).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    pub disk: BTreeMap<PathBuf, String>,
    pub modules: BTreeSet<PathBuf>,
    pub own: BTreeSet<PathBuf>,
    pub packages: Vec<PathBuf>,
}

impl Inputs {
    /// Read the inputs of the package at `dir`: the modules `check` loads, test-only modules included.
    pub fn read(dir: &Path) -> Inputs {
        let search = crate::db::search_dir(dir);
        let search = search.as_path();
        let mut inputs = Inputs::default();
        let read = |p: &Path, disk: &mut BTreeMap<PathBuf, String>| {
            if let Ok(text) = std::fs::read_to_string(p) {
                disk.insert(normal(p), text);
            }
        };
        match fortis_names::project::with_test_modules(true, || load_graph(dir, search)) {
            Ok((packages, _)) => {
                for (i, (_, p)) in packages.iter().enumerate() {
                    inputs.packages.push(normal(&p.dir));
                    read(&p.dir.join("project.yaml"), &mut inputs.disk);
                    for m in p.modules.values() {
                        read(&m.file, &mut inputs.disk);
                        inputs.modules.insert(normal(&m.file));
                        if i == 0 {
                            inputs.own.insert(normal(&m.file));
                        }
                    }
                }
            }
            // a manifest that does not load is the package's one input; the check reports why it does not load
            Err(_) => read(&dir.join("project.yaml"), &mut inputs.disk),
        }
        read(&dir.join("fortis.lock"), &mut inputs.disk);
        inputs
    }

    /// What changed since `before`: None when nothing did; else whether the database must be opened again (the set of
    /// modules, a manifest, the lockfile or a module of another package changed), and every input whose text changed.
    pub fn changed_since(&self, before: &Inputs) -> Option<(bool, Vec<PathBuf>)> {
        if self.disk == before.disk && self.modules == before.modules {
            return None;
        }
        let edits: BTreeSet<PathBuf> = self.disk.keys().chain(before.disk.keys()).filter(|k| self.disk.get(*k) != before.disk.get(*k)).cloned().collect();
        let structural = self.modules != before.modules || edits.iter().any(|k| !self.own.contains(k));
        Some((structural, edits.into_iter().collect()))
    }
}

/// The package a `.ft` file would be a module of, and its module path: the package walk's own mapping
/// (`fortis_names::project::module_of_file`; X-1293), the nearest directory above it that holds a `project.yaml`, when
/// the file lies under its `src/` (path `a.b` for `src/a/b.ft`) or its `tests/` (`tests.a.b`).
pub fn module_path(file: &Path) -> Option<(PathBuf, String)> {
    fortis_names::project::module_of_file(&normal(file))
}

/// The records of a package check that belong to one module's check: those naming the module (by its path as shown,
/// or by its real file), and every record naming a manifest or a lockfile, without which the module cannot be judged
/// (fortisc's `records_for_file`). `root` is the toolchain checkout a relative record path is read against.
pub fn records_for_file(recs: &[Record], want: Option<&Path>, root: &Path) -> Vec<Record> {
    let shown = want.map(rel);
    let real = want.and_then(|p| canonical(&p).ok());
    recs.iter()
        .filter(|r| {
            let rf = Path::new(&r.file);
            if rf.file_name().is_some_and(|n| n == "project.yaml" || n == "fortis.lock") {
                return true;
            }
            [rf.to_path_buf(), root.join(rf)].iter().any(|candidate| shown.as_ref() == Some(&rel(candidate)) || canonical(&candidate).ok().is_some_and(|path| real.as_ref() == Some(&path)))
        })
        .cloned()
        .collect()
}

/// `fortisc check FILE`'s check of a module `file` of the package at `dir`, over the package set as loaded (from disk
/// by `fortisc check FILE`, over the held texts by the workspace): the one per-module path the batch command, the
/// language server and the MCP subset share (D-1742). The file's findings are the package check's findings for it,
/// with the manifest-level records; checking the file alone would resolve its imports against nothing (D-51.8). Its
/// two fallbacks, for a module the package check stops before judging:
/// - a sibling that does not parse stops the package check before this module's imports are checked: the module is
///   reported as not name-checked (`E-NAM-001` on the manifest), never accepted;
/// - a sibling's name error stops the package check before its type pass: this module is still type-checked, and its
///   type records are given (`options`, when given, are the lint settings of that pass).
pub fn module_check(loaded: Result<PackageSet, ManifestError>, dir: &Path, file: &Path, options: Option<&WarningOptions>) -> Vec<Record> {
    let root = fortis_names::library::repo_root();
    let want = fortis_names::project::absolute_path(file);
    match loaded {
        Err(e) => vec![manifest_record(&e, &rel(&dir.join("project.yaml")))],
        Ok(mut ps) => {
            let named = ps.run();
            let mut mine = records_for_file(&named, Some(&want), &root);
            // a warning, the lockfile's or the file's own, judges nothing: the file is checked as it is without one (D-2362)
            let judged = mine.iter().any(|r| r.severity == "error");
            if !judged && named.iter().any(|r| r.code.starts_with("E-SYN")) {
                let manifest = rel(&dir.join("project.yaml"));
                mine.push(Record::new(
                    "E-NAM-001",
                    fortis_names::resolve::NOT_NAME_CHECKED,
                    "LANG-04-03",
                    &manifest,
                    1,
                    1,
                    Json::obj([("name", Json::str("")), ("candidates", Json::strs(Vec::<String>::new()))]),
                ));
            } else if !judged {
                let records = match options {
                    Some(options) => fortis_types::check::check_package_set_linted(&ps, options),
                    None => fortis_types::check::check_package_set(&ps),
                };
                mine.extend(records_for_file(&records, Some(&want), &root));
            }
            mine
        }
    }
}

/// How `verify` writes a package set's directory in the records it compares.
const PACKAGES: &str = "<packages>/";

/// Record lines with every spelling of each directory of `dirs` written `PACKAGES`: as given, absolute and lexical, and as
/// `rel` names it (repository-relative inside the toolchain checkout); the longest first, each JSON-escaped and
/// followed by `/`.
fn neutral_lines(lines: Vec<String>, dirs: &[&Path]) -> Vec<String> {
    let mut spellings: Vec<String> = dirs
        .iter()
        .flat_map(|dir| [shown(dir), shown(normal(dir)), rel(dir)])
        .filter(|s| !s.is_empty() && s != ".")
        .map(|s| {
            let quoted = Json::str(&s).to_line();
            format!("{}/", &quoted[1..quoted.len() - 1])
        })
        .collect();
    spellings.sort_by_key(|s| std::cmp::Reverse(s.len()));
    spellings.dedup();
    lines.into_iter().map(|line| spellings.iter().fold(line, |l, s| l.replace(s.as_str(), PACKAGES))).collect()
}

/// Copy a package directory for `saved_records`: every file below it (a file link's contents), its `src/` and
/// `tests/` through a link to them as the walk follows one, and every other directory link kept a link to the
/// directory it names, which the walk does not follow in the copy either (D-2022: `src/tests` a link still counts
/// as `src/tests/`); the root's version-control metadata is left out, as every walk leaves it.
fn copy_package(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (path, name) = (entry.path(), entry.file_name());
        let link = entry.file_type()?.is_symlink();
        if path.is_dir() {
            if name == ".git" {
                continue;
            }
            if link && !(name == "src" || name == "tests") {
                keep_link(&path, &to.join(&name))?;
                continue;
            }
            copy_tree(&path, &to.join(&name))?;
        } else if path.is_file() {
            std::fs::copy(&path, to.join(&name))?;
        }
    }
    Ok(())
}

/// Copy a directory: its files (a file link's contents), the directories below it that are not links, and each
/// directory link as a link to the directory it names.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if entry.file_type()?.is_symlink() {
                keep_link(&path, &to.join(entry.file_name()))?;
            } else {
                copy_tree(&path, &to.join(entry.file_name()))?;
            }
        } else if path.is_file() {
            std::fs::copy(&path, to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// A directory link in a copy: a link to the directory the original names, resolved, so that a relative link still
/// names it from the scratch directory.
fn keep_link(original: &Path, at: &Path) -> std::io::Result<()> {
    let target = canonical(original).or_else(|_| std::fs::read_link(original))?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(&target, at);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(&target, at);
    #[cfg(not(any(unix, windows)))]
    return Ok(());
}

/// Whether a path below `root` passes through a link on its way: a held text is never written through one into the
/// directory it names (`saved_records`).
fn through_link(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return true };
    let mut at = root.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        at.push(part.as_os_str());
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

impl Workspace {
    /// Open the package at `dir` (a directory; its manifest is judged by `records`, as `fortisc check DIR` judges it),
    /// or a file outside every package.
    pub fn open(dir: &Path) -> Result<Workspace, String> {
        if dir.is_file() && !in_package(dir) {
            let mut ws = Workspace::empty(dir, true);
            ws.read_disk();
            return Ok(ws);
        }
        if !dir.is_dir() {
            return Err(format!("{}: not a package directory; the workspace serves a package directory (v0.9 R2)", shown(&dir)));
        }
        Workspace::package(dir)
    }

    /// Open `dir` as a package directory, never as a file checked alone: the daemon's workspace. A path that holds no
    /// package is answered as `fortisc check DIR` answers it, with its manifest's record.
    pub fn package(dir: &Path) -> Result<Workspace, String> {
        let mut ws = Workspace::empty(dir, false);
        ws.read_disk();
        ws.reopen();
        Ok(ws)
    }

    fn empty(dir: &Path, standalone: bool) -> Workspace {
        Workspace { dir: dir.to_path_buf(), disk: BTreeMap::new(), modules: BTreeSet::new(), buffers: BTreeMap::new(), own: BTreeSet::new(), packages: Vec::new(), db: None, refused: None, standalone }
    }

    /// Open the database again from disk, with the buffers over it; none when it refuses the package or a buffer.
    fn reopen(&mut self) {
        if self.standalone {
            return;
        }
        // an added module is no module of the database: the batch path answers while one is held (and the package
        // is refused only for what `Db::open` would refuse on disk)
        if self.buffers.keys().any(|k| !self.modules.contains(k) && self.addable(k)) {
            self.db = None;
            self.refused = self.modules.iter().find(|m| self.disk.get(*m).is_some_and(|t| fortis_di::scan::uses_di(t))).map(|m| format!("{}: {}", rel(m), crate::db::DI_REFUSAL));
            return;
        }
        match fortis_names::project::with_test_modules(true, || Db::open(&self.dir)) {
            Ok(db) => {
                self.db = Some(db);
                self.refused = None;
            }
            Err(e) => {
                self.db = None;
                self.refused = Some(e);
                return;
            }
        }
        // a buffer that no package of the set could hold now is kept, and checked by nothing (D-1922)
        let held: Vec<(PathBuf, String)> = self.buffers.iter().filter(|(k, _)| self.modules.contains(*k)).map(|(k, t)| (k.clone(), t.clone())).collect();
        for (key, text) in held {
            if !self.give(&key, &text) {
                self.db = None;
                return;
            }
        }
    }

    /// Why the database refuses the package as it is on disk (`Db::open`'s reason: a module that uses the Dependency
    /// injection kit, or one that cannot be read); the batch path answers such a package, and the daemon refuses it.
    pub fn refusal(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// Why a buffer over `file` is held but not checked: the package's manifest does not load, so no module is
    /// checked until it does (D-1743; the language server says so). None when the package set loads.
    pub fn unchecked(&self, file: &Path) -> Option<String> {
        (!self.standalone && self.packages.is_empty()).then(|| format!("{} is not checked: the manifest {} does not load", shown(file), shown(self.dir.join("project.yaml"))))
    }

    /// The database over the held texts, when it answers (not while S0's batch path does).
    pub fn database(&self) -> Option<&Db> {
        self.db.as_ref()
    }

    /// Give the database a module's text; false when it refuses it (the batch path answers from then on).
    fn give(&mut self, key: &Path, text: &str) -> bool {
        let Some(db) = self.db.as_mut() else { return true };
        let Some(f) = db.module_of(&shown(&key)) else { return false };
        if db.module_text(f) == text {
            return true;
        }
        fortis_names::project::with_test_modules(true, || db.set_source(f, text)).is_ok()
    }

    /// The package directory, as the caller named it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether a file that is no module on disk would be one, saved: a source file that the package walk's mapping
    /// (`module_path`) places in the package directory, whatever its manifest holds now (D-1922), or in another
    /// package of the set. Whether it may be one (a module path another file gives, `tests/` beside `src/tests/`) is
    /// the loader's to judge, with the file added to the package's layout (`loaded`; X-1293).
    fn addable(&self, key: &Path) -> bool {
        !self.standalone && module_path(key).is_some_and(|(dir, _)| dir == normal(&self.dir) || self.packages.contains(&dir))
    }

    /// Hold an editor's text for a module of the package set; `records` and `snapshot` then read it instead of the
    /// file. A buffer for a file that `addable` accepts is an added module (D-1743). Any other file is refused.
    pub fn set_text(&mut self, file: &Path, text: &str) -> Result<(), String> {
        let key = normal(file);
        if !self.modules.contains(&key) && !self.addable(&key) {
            return Err(match self.unchecked(file) {
                Some(why) => why,
                None => format!("{} is not a module of the package set, nor a .ft file under the src/ or tests/ of one of its packages", shown(&file)),
            });
        }
        if !self.give(&key, text) {
            self.db = None;
        }
        self.buffers.insert(key, text.to_string());
        Ok(())
    }

    /// Drop the editor's text for a file, so that the file as last read from disk shows through (an added module is
    /// gone with its buffer).
    pub fn clear_text(&mut self, file: &Path) {
        let key = normal(file);
        if self.buffers.remove(&key).is_some() {
            let text = self.disk.get(&key).cloned().unwrap_or_default();
            // a database that refused a buffer is tried again without it
            if self.db.is_none() || !self.modules.contains(&key) || !self.give(&key, &text) {
                self.reopen();
            }
        }
    }

    /// Whether the workspace holds a buffer over `file`.
    pub fn holds(&self, file: &Path) -> bool {
        self.buffers.contains_key(&normal(file))
    }

    /// Re-read every input from disk. A changed text is read again; an added or removed module, or an edited manifest,
    /// changes the set of inputs, which is read again whole. Returns whether anything changed. Every buffer is kept
    /// (D-1922): one over a module whose file is gone is an added module while its file could be one (D-1743).
    pub fn sync(&mut self) -> bool {
        let (before, modules_before) = (self.disk.clone(), self.modules.clone());
        let changed = self.read_disk();
        if !changed {
            return false;
        }
        // the package's own modules whose text changed under no buffer are edits; anything else opens it again
        let edits: Vec<PathBuf> = self.disk.keys().chain(before.keys()).filter(|k| self.disk.get(*k) != before.get(*k)).cloned().collect::<BTreeSet<_>>().into_iter().collect();
        let structural = self.modules != modules_before || self.db.is_none() || edits.iter().any(|k| !self.own.contains(k));
        if structural {
            self.reopen();
        } else {
            let unbuffered: Vec<PathBuf> = edits.into_iter().filter(|k| !self.buffers.contains_key(k)).collect();
            for k in unbuffered {
                let text = self.disk.get(&k).cloned().unwrap_or_default();
                if !self.give(&k, &text) {
                    self.reopen();
                    break;
                }
            }
        }
        true
    }

    /// Read every input from disk (`sync`'s reading); whether anything changed.
    fn read_disk(&mut self) -> bool {
        if self.standalone {
            let key = normal(&self.dir);
            let mut disk = BTreeMap::new();
            if let Ok(text) = std::fs::read_to_string(&self.dir) {
                disk.insert(key.clone(), text);
            }
            let changed = disk != self.disk;
            self.disk = disk;
            self.modules = BTreeSet::from([key.clone()]);
            self.own = BTreeSet::from([key]);
            return changed;
        }
        let inputs = Inputs::read(&self.dir);
        let changed = inputs.disk != self.disk || inputs.modules != self.modules;
        self.disk = inputs.disk;
        self.modules = inputs.modules;
        self.own = inputs.own;
        self.packages = inputs.packages;
        changed
    }

    /// The text the workspace holds for a file: its buffer, else its text as last read from disk.
    fn held(&self, key: &Path) -> Option<&String> {
        self.buffers.get(key).or_else(|| self.disk.get(key))
    }

    /// The SHA-256 (hex) of the inputs the workspace holds: for each, in path order, its path (repository-relative
    /// inside the toolchain checkout, as records name it), its byte length and its text.
    pub fn snapshot(&self) -> String {
        self.snapshot_with(&[])
    }

    /// `fortisc check DIR`'s records for the package with the texts the workspace holds.
    pub fn records(&self) -> Vec<Record> {
        self.check().0
    }

    /// `records`, with what the database ran for them (nothing for a batch path).
    pub fn check(&self) -> (Vec<Record>, crate::package::Ran) {
        // `check` keeps test modules and test syntax (fortisc's `main`)
        fortis_names::project::with_test_modules(true, || match &self.db {
            _ if self.standalone => (self.file_records(), Default::default()),
            Some(db) => {
                let (recs, ran) = db.check();
                ((*recs).clone(), ran)
            }
            None => (self.batch_records(), Default::default()),
        })
    }

    /// Every module file of the database as it names them (`src/a.ft`, `../dep/src/b.ft`); none while S0's batch path
    /// answers.
    pub fn module_files(&self) -> Vec<String> {
        self.db.as_ref().map(Db::module_files).unwrap_or_default()
    }

    /// The deep comparison (the daemon's `verify`; SP-12 design 9), at most 20 differences: the database's own, when
    /// it answers (its memos against a fresh database's, its records against a fresh batch check over its texts); then
    /// the records against **the batch check of the package saved**: a scratch copy of the package set's directories
    /// with every held text written over its file, checked from disk by S0's batch path with nothing held, so that
    /// nothing of the overlay under test judges it (`saved_records`; D-1922, D-1950). It is made whichever path
    /// answers, the database's or the batch path's. A file outside every package has nothing to compare.
    pub fn verify(&self) -> Vec<String> {
        if self.standalone {
            return Vec::new();
        }
        fortis_names::project::with_test_modules(true, || {
            let mut out = self.db.as_ref().map(Db::verify).unwrap_or_default();
            let mine: Vec<String> = self.check().0.iter().map(Record::to_json_line).collect();
            let saved = self.saved_records();
            // the batch check elaborated other files: give the kits' registry the database's texts again
            if let Some(Db::Incremental(p)) = &self.db {
                p.reelaborate();
            }
            match saved {
                Err(e) => out.push(format!("the saved copy could not be checked: {e}")),
                Ok(theirs) => {
                    let mine = self.neutral(mine);
                    let (mine, theirs) = self.comparable(mine, theirs);
                    if mine != theirs {
                        out.push(format!("records: {} here, {} from the batch check of the package saved with the held texts", mine.len(), theirs.len()));
                        out.extend(mine.iter().filter(|x| !theirs.contains(x)).take(5).map(|x| format!("here only: {x}")));
                        out.extend(theirs.iter().filter(|x| !mine.contains(x)).take(5).map(|x| format!("the batch check only: {x}")));
                    }
                }
            }
            out.truncate(20);
            out
        })
    }

    /// The records `verify` compares, each written with its package set's directory as `<packages>/` (`neutral`). A
    /// lockfile pins its dependencies' digests as they are on disk (the module documentation's rule), so while a held
    /// text lies in a dependency, the lockfile's records are left out of both.
    fn comparable(&self, mine: Vec<String>, theirs: Vec<String>) -> (Vec<String>, Vec<String>) {
        let root = normal(&self.dir);
        let in_dependency = self.buffers.keys().any(|k| self.packages.iter().skip(1).any(|p| *p != root && k.starts_with(p)));
        let (true, Some(name)) = (in_dependency && root.join("fortis.lock").exists(), root.file_name()) else { return (mine, theirs) };
        let quoted = Json::str(shown(name)).to_line();
        let lock = format!("\"{PACKAGES}{}/fortis.lock\"", &quoted[1..quoted.len() - 1]);
        let keep = |l: &String| !l.contains(&format!("\"file\": {lock}")) && !l.contains(&format!("\"file\":{lock}"));
        (mine.into_iter().filter(keep).collect(), theirs.into_iter().filter(keep).collect())
    }

    /// Record lines with every spelling of the package set's directory (the package directory's parent, where the
    /// resolver finds its dependencies) written `<packages>/`: as the caller named it, absolute, and as records name
    /// a path inside the toolchain checkout. A record names a module's file through `rel` and a correction names it as
    /// the package directory was given, so the package and its saved copy are compared in one spelling (`verify`).
    fn neutral(&self, lines: Vec<String>) -> Vec<String> {
        let search = crate::db::search_dir(&self.dir);
        // a package named with a `..` after a link: its files keep the spelling of its lexical parent (D-2119)
        let lexical = normal(&self.dir).parent().map_or(search.clone(), Path::to_path_buf);
        let lines = neutral_lines(lines, &[&search, &lexical]);
        // a file named through the caller's relative spelling of the package directory (`./src/a.ft` for `fortisd .`)
        // is in the package's own directory under `<packages>/` (D-2024)
        let (true, Some(name)) = (self.dir.is_relative(), normal(&self.dir).file_name().map(|n| shown(&n))) else { return lines };
        let quoted = |s: &str| {
            let q = Json::str(s).to_line();
            q[..q.len() - 1].to_string()
        };
        let (from, to) = (format!("{}/", quoted(&shown(&self.dir))), format!("{}/", quoted(&format!("{PACKAGES}{name}"))));
        lines.into_iter().map(|l| l.replace(&from, &to)).collect()
    }

    /// The batch check of the package saved with the held texts (`verify`): each directory of the package set (the
    /// package directory alone while its manifest does not load) is copied into a scratch directory, every held text
    /// of a file in one of them written over the copy's file, and S0's batch path checks the copy of the package from
    /// disk, with no buffer. The records name the files as the workspace names them: the scratch directory's spelling
    /// is replaced by the package set's search directory's.
    fn saved_records(&self) -> Result<Vec<String>, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COPIES: AtomicUsize = AtomicUsize::new(0);
        let root = normal(&self.dir);
        let search = crate::db::search_dir(&self.dir);
        // the package directory, then every directory the resolver may look at for a dependency a manifest names
        // (`name@version`, then `name`), so that a dependency found nowhere, or an identity two directories hold, is
        // judged in the copy as it is here
        let mut dirs: Vec<PathBuf> = vec![root.clone()];
        let mut i = 0;
        while i < dirs.len() {
            if let Ok(manifest) = fortis_names::project::read_manifest(&dirs[i].join("project.yaml")) {
                if let Some((_, fortis_names::project::MValue::Map(deps))) = manifest.iter().find(|(k, _)| k == "dependencies") {
                    for (dep, version) in deps {
                        if fortis_names::compat::is_standard(dep) {
                            continue;
                        }
                        for candidate in [search.join(format!("{dep}@{version}")), search.join(dep)] {
                            let candidate = normal(&candidate);
                            if candidate.is_dir() && !dirs.contains(&candidate) {
                                dirs.push(candidate);
                            }
                        }
                    }
                }
            }
            i += 1;
        }
        let scratch = std::env::temp_dir().join(format!("fortis-verify-{}-{}", std::process::id(), COPIES.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&scratch);
        struct Remove(PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _remove = Remove(scratch.clone());
        let mut copies = Vec::new();
        for d in &dirs {
            let (true, Some(name)) = (*d == root || d.starts_with(&search), d.file_name()) else { continue };
            copy_package(d, &scratch.join(name)).map_err(|e| format!("{}: {e}", shown(&d)))?;
            copies.push((d.clone(), scratch.join(name)));
        }
        // a held text is written into its package's copy when that package is one of the set (a buffer no package of
        // the set holds is checked by nothing here, and nothing in the copy)
        for (key, text) in &self.buffers {
            let Some((from, to)) = copies.iter().find(|(d, _)| key.starts_with(d) && (*d == root || self.packages.contains(d))) else { continue };
            let target = to.join(key.strip_prefix(from).unwrap_or(key));
            if through_link(to, &target) {
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", shown(&parent)))?;
            }
            std::fs::write(&target, text).map_err(|e| format!("{}: {e}", shown(&target)))?;
        }
        let copy = Workspace::empty(&scratch.join(root.file_name().ok_or("the package directory has no name")?), false);
        let records = copy.batch_records();
        Ok(neutral_lines(records.iter().map(Record::to_json_line).collect(), &[&scratch]))
    }
    /// The package set as `fortisc check` loads it with the held texts saved: the loader takes every held file, so
    /// an unsaved module is a module, or the package's refusal, by the loader's own rules (X-1293; D-1950); then the
    /// held texts are given (`overlay`).
    fn loaded(&self) -> Result<PackageSet, ManifestError> {
        let mut ps = self.load_set()?;
        self.overlay(&mut ps);
        Ok(ps)
    }

    /// The package set as the loader reads it with the held files added to its packages' layouts, before any held
    /// text is given.
    fn load_set(&self) -> Result<PackageSet, ManifestError> {
        let search = crate::db::search_dir(&self.dir);
        let held: Vec<PathBuf> = self.buffers.keys().cloned().collect();
        PackageSet::load_with(&self.dir, &search, &held)
    }

    /// `fortisc check FILE`'s records for a module of this package (a file `module_path` places in the package
    /// directory, on disk or held as an added module), with the texts the workspace holds (D-1742): fortisc's
    /// `command_records` for the file with no flags (the lint settings of the manifest, the shared per-module check
    /// `module_check` with both fallbacks, the unused-import lint for this file alone, repository-relative paths),
    /// then the kits' records for the file named `shown` (as the command names the file it was given), then each
    /// warning once. For a file outside every package (`open(file)`), its `records`. Err for any other file.
    pub fn module_records(&self, file: &Path, shown: &str) -> Result<Vec<Record>, String> {
        let package = (!self.standalone && matches!(self.db, Some(Db::Incremental(_)))).then(|| self.records());
        self.module_records_with(package.as_deref(), file, shown)
    }

    /// `module_records`, with `package` the records `records` gave for the texts the workspace holds now, when the caller
    /// has them: the language server checks the package, then each of its open modules (D-2422). While the incremental
    /// database answers, a module's records are read from the package's and from what the same request's queries gave
    /// beside them (`module_check_held`), with no check of its own; otherwise, and when `package` is None, the module
    /// is checked as `fortisc check FILE` checks it (`module_check`).
    pub fn module_records_with(&self, package: Option<&[Record]>, file: &Path, shown: &str) -> Result<Vec<Record>, String> {
        if self.standalone {
            return if normal(file) == normal(&self.dir) { Ok(self.records()) } else { Err(format!("{} is not the file this workspace checks", fortis_diag::paths::shown(file))) };
        }
        let key = normal(file);
        if !module_path(&key).is_some_and(|(dir, _)| dir == normal(&self.dir)) {
            return Err(format!("{} is not a module of the package {}", fortis_diag::paths::shown(file), fortis_diag::paths::shown(&self.dir)));
        }
        let want = fortis_names::project::absolute_path(file);
        let root = fortis_names::library::repo_root();
        if let Some(recs) = package.and_then(|package| self.module_check_held(package, &key, &want, &root)) {
            return Ok(recs);
        }
        let mut recs = fortis_names::project::with_test_modules(true, || {
            // fortisc's `lint_policy_applies`: the linted check when a manifest of the set configures lints, or when the
            // set does not load
            let loaded = self.loaded();
            let linted = loaded.as_ref().map_or(true, |ps| ps.packages.iter().any(|(_, p)| p.lint.configured));
            if linted {
                module_check(loaded, &self.dir, file, Some(&WarningOptions::default()))
            } else {
                let mut recs = fortis_names::resolver::with_import_lints(false, || module_check(loaded, &self.dir, file, None));
                recs.retain(|r| r.code != "E-NAM-007" || !records_for_file(std::slice::from_ref(r), Some(&want), &root).is_empty());
                recs
            }
        });
        for r in &mut recs {
            if Path::new(&r.file).is_absolute() {
                r.file = rel(Path::new(&r.file));
            }
        }
        // the kits' records for the module (fortisc's `with_di_records` for a file), named as the command names it
        let _ = fortis_di::source_text(file, self.held(&key).cloned().unwrap_or_default());
        fortis_di::report_with(&mut recs, &[file.to_path_buf()], &|_: &Path| shown.to_string());
        let mut seen = HashSet::new();
        recs.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
        Ok(recs)
    }

    /// `fortisc check FILE`'s records for the module at `key` (`want`, absolute; `root`, the toolchain checkout), read from
    /// `package`, the package's records for the held texts, which the incremental database gave in a request whose
    /// queries also gave `ModuleCheckParts` (D-2422). None when the database did not answer that request by its queries,
    /// when a kit recorded a finding for a module (its records then stand in for the module's own), and when the module's
    /// check would type the package that the package's check stopped before typing: those are `module_check`'s.
    ///
    /// It is `module_check` with no lint settings (an incremental package has none), followed by `module_records`' own
    /// steps, case by case. The package's records are the package resolver's (`PackageSet::run`), then, unless one is an
    /// error, every module's, then, unless one is an error, every module's unused-import lints, each moved by the kits'
    /// origins once. So the records that name the module or a manifest are:
    /// - when the resolver's records have an error: the resolver's records for the module, which the module's check
    ///   gives alone when one is an error. When none is, and a module does not parse, it adds the record that the module
    ///   is not name-checked; and when every module parses, it types the package, which is left to `module_check`;
    /// - otherwise: the resolver's records and every module's for the module, as the module's check gives them, and the
    ///   module's lints when nothing in the package is an error. The module's check gives its lints when none of its own
    ///   records is an error, so they are added from the request's lints when the package has an error elsewhere.
    fn module_check_held(&self, package: &[Record], key: &Path, want: &Path, root: &Path) -> Option<Vec<Record>> {
        let Some(Db::Incremental(p)) = &self.db else { return None };
        if !self.modules.contains(key) {
            return None;
        }
        let parts = p.module_check_parts()?;
        if parts.kit_findings {
            return None;
        }
        let mut mine = records_for_file(package, Some(want), root);
        let judged = mine.iter().any(|r| r.severity == "error");
        if parts.resolver_failed {
            if !judged {
                if !package.iter().any(|r| r.code.starts_with("E-SYN")) {
                    return None;
                }
                let mut r = Record::new(
                    "E-NAM-001",
                    fortis_names::resolve::NOT_NAME_CHECKED,
                    "LANG-04-03",
                    &rel(&self.dir.join("project.yaml")),
                    1,
                    1,
                    Json::obj([("name", Json::str("")), ("candidates", Json::strs(Vec::<String>::new()))]),
                );
                if Path::new(&r.file).is_absolute() {
                    r.file = rel(Path::new(&r.file));
                }
                mine.push(r);
            }
        } else if !judged && package.iter().any(|r| r.severity == "error") {
            mine.extend(records_for_file(&parts.lints, Some(want), root));
        }
        let mut seen = HashSet::new();
        mine.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
        Some(mine)
    }

    /// What formatting the module at `file`, whose text is `src`, reads of its package's check (fortis-fmt's `Settled`;
    /// D-2422), from the incremental database and with no check of the package: whether the package resolves, whether its
    /// check has a record, and, when it has none, what `then` reads of the module's typer (after the final pass, with the
    /// parse of `src` the module was typed over). The database answers only for the package as `fortis fmt FILE` reads
    /// it: every input as it is on disk now, but `src` in place of the module's file, held by the workspace; and only for
    /// a module that the kits do not elaborate, as that command checks the text as it is written. None otherwise, and
    /// whenever the database could not give the package's records by its queries.
    pub fn formatting<R>(&self, file: &Path, src: &str, then: impl for<'b> FnOnce(&fortis_types::typer::Typer<'b>, &fortis_syntax::Parsed) -> R) -> Option<Formatting<R>> {
        let (false, Some(db @ Db::Incremental(p))) = (self.standalone, &self.db) else { return None };
        let key = normal(file);
        if !self.modules.contains(&key) || crate::db::kit_relevant(src) || self.held(&key).map(String::as_str) != Some(src) {
            return None;
        }
        let f = db.module_of(&shown(&key))?;
        if p.module_text(f) != src {
            return None;
        }
        let now = Inputs::read(&self.dir);
        if now.modules != self.modules || now.disk.keys().ne(self.disk.keys()) || now.disk.iter().any(|(k, t)| *k != key && self.held(k) != Some(t)) {
            return None;
        }
        fortis_names::project::with_test_modules(true, || {
            let package = self.records();
            let parts = p.module_check_parts()?;
            if parts.kit_findings {
                return None;
            }
            if parts.resolver_failed {
                return Some(Formatting::Unresolved);
            }
            // the package's records are the resolver's and every module's, then the lints, which formatting does not read
            let lints: HashSet<String> = parts.lints.iter().map(Record::to_json_line).collect();
            if !package.iter().all(|r| lints.contains(&r.to_json_line())) {
                return Some(Formatting::Records);
            }
            let parsed = fortis_syntax::parse_module(src).ok()?;
            p.type_module(f, &parsed, |ty| then(ty, &parsed)).map(Formatting::Accepted)
        })
    }

    /// The snapshot of the inputs the workspace holds and of `extra` files an answer also read (D-1746): each extra
    /// file that is not an input, as it is on disk now, in the same form. With no such file, `snapshot()`.
    pub fn snapshot_with(&self, extra: &[PathBuf]) -> String {
        let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
        for key in self.disk.keys().chain(self.buffers.keys()) {
            texts.insert(key.clone(), self.held(key).cloned().unwrap_or_default());
        }
        for f in extra {
            let key = normal(f);
            if !texts.contains_key(&key) {
                if let Ok(text) = std::fs::read_to_string(&key) {
                    texts.insert(key, text);
                }
            }
        }
        let mut bytes = Vec::new();
        for (key, text) in &texts {
            bytes.extend(rel(key).as_bytes());
            bytes.push(0);
            bytes.extend((text.len() as u64).to_be_bytes());
            bytes.extend(text.as_bytes());
        }
        sha256(&bytes)
    }

    /// `fortisc check FILE`'s records for a file outside every package, from its held text: `check_file` (the kits'
    /// elaboration, the syntax judgement, the module checked on its own) under the unused-import lint
    /// (`linted_records`), then `with_di_records` and `emit_records`.
    fn file_records(&self) -> Vec<Record> {
        let file = self.dir.as_path();
        let named = shown(file);
        let raw = self.held(&normal(file)).cloned().unwrap_or_default();
        let mut recs = fortis_names::resolver::with_import_lints(false, || {
            let src = fortis_di::source_text(file, raw);
            // a file is a module, as `fortisc check` reads it (D-1731)
            let judged = fortis_syntax::check::judge_module(&named, &src);
            if !judged.ok {
                return judged.records;
            }
            match judged.parsed {
                Some(parsed) => fortis_types::check::check_parsed(&parsed, &named),
                None => vec![],
            }
        });
        fortis_di::report_with(&mut recs, &[file.to_path_buf()], &|f: &Path| shown(f));
        let mut seen = HashSet::new();
        recs.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
        recs
    }

    /// How the records are answered: `incremental` or `batch` (the database's), `fallback` (S0's batch path, for a
    /// package the database refuses), or `file` (a file outside every package).
    pub fn mode(&self) -> &'static str {
        if self.standalone {
            return "file";
        }
        self.db.as_ref().map_or("fallback", Db::mode)
    }

    /// S0's batch path: fortisc's `command_records` for a package directory with no flags, then its
    /// `with_di_records`, then `emit_records`'s rule that a warning is given once.
    fn batch_records(&self) -> Vec<Record> {
        let dir = self.dir.as_path();
        // fortisc's `lint_policy_applies`: the linted check when a manifest of the set configures lints, or when the
        // set does not load
        let linted = self.load_set().map_or(true, |ps| ps.packages.iter().any(|(_, p)| p.lint.configured));
        let mut recs = if linted {
            // fortis_types::check::check_package_dir_linted
            match self.load_set() {
                Err(e) => vec![manifest_record(&e, &rel(&dir.join("project.yaml")))],
                Ok(mut ps) => {
                    self.overlay(&mut ps);
                    let mut records = ps.run();
                    if !records.iter().any(|r| r.severity == "error") {
                        records.extend(fortis_types::check::check_package_set_linted(&ps, &Default::default()));
                    }
                    records
                }
            }
        } else {
            // fortis_types::check::check_package_dir, with the unused-import lint `check` adds
            fortis_names::resolver::with_import_lints(false, || match self.load_set() {
                Err(e) => vec![manifest_record(&e, &rel(&dir.join("project.yaml")))],
                Ok(mut ps) => {
                    self.overlay(&mut ps);
                    let r = ps.run();
                    if r.iter().any(|r| r.severity == "error") {
                        return r;
                    }
                    let mut records = r;
                    records.extend(fortis_types::check::check_package_set(&ps));
                    records
                }
            })
        };
        for r in &mut recs {
            if Path::new(&r.file).is_absolute() {
                r.file = rel(Path::new(&r.file));
            }
        }
        // the Dependency injection kit's records, for every module of the set (fortisc's `with_di_records`)
        let files: Vec<PathBuf> = self
            .loaded()
            .map(|ps| ps.packages.iter().flat_map(|(_, p)| p.modules.values().map(|m| m.file.clone())).collect())
            .unwrap_or_default();
        for f in &files {
            let text = match self.held(&normal(f)) {
                Some(t) => t.clone(),
                None => std::fs::read_to_string(f).unwrap_or_default(),
            };
            let _ = fortis_di::source_text(f, text);
        }
        fortis_di::report_with(&mut recs, &files, &|f: &Path| rel(f));
        // a warning already given is not given again (fortisc's `emit_records`)
        let mut seen = HashSet::new();
        recs.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
        recs
    }

    /// Parse each held text that differs from the file the package set just read over that module, as the set's
    /// `parse_all` parses a module: elaborated by the kits within the set's model packages, test syntax kept or
    /// dropped as the set keeps it. An added module is already a module of the set: the loader took its file
    /// (`load_set`; D-1743, X-1293); nothing here decides which files are modules.
    fn overlay(&self, ps: &mut PackageSet) {
        let stale: Vec<(usize, String)> = ps.packages.iter().enumerate().flat_map(|(i, (_, p))| {
            p.modules.iter().filter(|(_, m)| self.held(&normal(&m.file)).is_some_and(|t| std::fs::read_to_string(&m.file).ok().as_ref() != Some(t))).map(move |(k, _)| (i, k.clone()))
        }).collect();
        if stale.is_empty() {
            return;
        }
        let model_packages = ps.packages.iter().map(|(_, p)| fortis_di::models::SourcePackage {
            dir: p.dir.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
            root: p.root.clone(),
            exports: p.exports.iter().cloned().collect(),
            dependencies: p.dependencies.iter().cloned().collect(),
            modules: p.modules.iter().map(|(name, m)| (name.clone(), m.file.clone())).collect(),
        }).collect();
        fortis_di::models::with_packages(model_packages, || {
            for (i, key) in stale {
                let p = &mut ps.packages[i].1;
                let include = p.include_tests;
                let Some(m) = p.modules.get_mut(&key) else { continue };
                let text = self.held(&normal(&m.file)).cloned().unwrap_or_default();
                let src = fortis_di::source_text(&m.file, text);
                m.parsed = None;
                m.error = None;
                match fortis_syntax::parse_module_located(&src) {
                    Ok(mut parsed) => {
                        if !include {
                            fortis_names::project::program_tree(&mut parsed.root);
                        }
                        m.parsed = Some(Arc::new(parsed));
                    }
                    Err(e) => m.error = Some(e),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(records: &[Record]) -> Vec<String> {
        records.iter().map(Record::to_json_line).collect()
    }

    /// A scratch package under the system's temporary directory, removed when dropped.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str, files: &[(&str, &str)]) -> Scratch {
            let dir = std::env::temp_dir().join(format!("fortis-s0-workspace-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            Scratch(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const MANIFEST: &str = "name: shop\nversion: 1.0.0\nentry: main\n";
    const MAIN: &str = "import shop.prices { price }\n\nfunc main() {\n  let total = price(2)\n}\n";
    const PRICES: &str = "export pure func price(n: Int) Int => n\n";

    fn shop(tag: &str) -> Scratch {
        Scratch::new(tag, &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/prices.ft", PRICES)])
    }

    /// With nothing held over the files, the records are the batch check's, from the library calls
    /// (fortisc/tests/workspace.rs compares them with the command's output).
    #[test]
    fn records_equal_the_batch_check_with_no_buffers() {
        let root = fortis_names::library::repo_root();
        for package in ["acme.app", "architecture.application-adapter", "t6.lint.strict", "t3.ignored"] {
            let dir = root.join("conformance/packages").join(package);
            let ws = Workspace::open(&dir).unwrap();
            let batch = if package == "t6.lint.strict" {
                fortis_types::check::check_package_dir_linted(&dir, dir.parent().unwrap(), &Default::default())
            } else {
                fortis_names::resolver::with_import_lints(false, || fortis_types::check::check_package_dir(&dir, dir.parent().unwrap()))
            };
            // the command names a file relative to the repository, as `command_records` does, and gives a warning once
            let mut seen = HashSet::new();
            let batch: Vec<Record> = batch
                .into_iter()
                .map(|mut r| {
                    if Path::new(&r.file).is_absolute() {
                        r.file = rel(Path::new(&r.file));
                    }
                    r
                })
                .filter(|r| r.severity != "warning" || seen.insert(r.to_json_line()))
                .collect();
            assert_eq!(lines(&ws.records()), lines(&batch), "{package}");
        }
    }

    #[test]
    fn a_buffer_is_checked_and_cleared() {
        let s = shop("buffer");
        let mut ws = Workspace::open(&s.0).unwrap();
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        let main = s.0.join("src/main.ft");
        ws.set_text(&main, "func main() {\n  let total = missing(2)\n}\n").unwrap();
        let held = ws.records();
        assert!(held.iter().any(|r| r.code == "E-NAM-001" && r.file.ends_with("src/main.ft") && r.line == 2), "{:?}", lines(&held));
        // the same text saved and checked from disk gives the same records
        std::fs::write(&main, "func main() {\n  let total = missing(2)\n}\n").unwrap();
        let saved = Workspace::open(&s.0).unwrap();
        assert_eq!(lines(&saved.records()), lines(&held));
        std::fs::write(&main, MAIN).unwrap();
        ws.clear_text(&main);
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
    }

    /// `fortisc check DIR`'s records over the files on disk (fortis_types' calls, as in the first test).
    fn on_disk(dir: &Path) -> Vec<String> {
        let mut saved = Workspace::open(dir).unwrap();
        saved.db = None;
        lines(&saved.records())
    }

    #[test]
    fn the_database_answers_and_a_package_it_refuses_falls_back() {
        let s = shop("modes");
        let mut ws = Workspace::open(&s.0).unwrap();
        assert_eq!(ws.mode(), "incremental");
        let main = s.0.join("src/main.ft");
        // a buffer that uses the Dependency injection kit: the batch path answers, and equals the file saved
        let di = "export class Clock {\n  inject now: Int\n}\n\nfunc main() {}\n";
        ws.set_text(&main, di).unwrap();
        assert_eq!(ws.mode(), "fallback");
        let held = lines(&ws.records());
        std::fs::write(&main, di).unwrap();
        assert_eq!(held, on_disk(&s.0));
        // the file restored and the buffer dropped, the database answers again
        std::fs::write(&main, MAIN).unwrap();
        ws.clear_text(&main);
        assert_eq!(ws.mode(), "incremental");
        assert_eq!(lines(&ws.records()), on_disk(&s.0));
        let root = fortis_names::library::repo_root();
        assert_eq!(Workspace::open(&root.join("conformance/packages/acme.app")).unwrap().mode(), "batch");
    }

    #[test]
    fn sync_gives_the_database_edits_and_opens_it_again_for_a_dependency() {
        let s = Scratch::new("deps", &[
            ("shop/project.yaml", "name: shop\nversion: 1.0.0\nentry: main\ndependencies:\n  prices: 1.0.0\n"),
            ("shop/src/main.ft", "import prices { price }\n\nfunc main() {\n  let total = price(2)\n  discard total\n}\n"),
            ("prices/project.yaml", "name: prices\nversion: 1.0.0\nroot: prices\nexports: [prices]\n"),
            ("prices/src/prices.ft", "export pure func price(n: Int) Int => n\n"),
        ]);
        let shop = s.0.join("shop");
        let mut ws = Workspace::open(&shop).unwrap();
        assert_eq!(ws.mode(), "batch");
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        // a dependency's module changed on disk
        std::fs::write(s.0.join("prices/src/prices.ft"), "export pure func price(n: Int) Int => missing\n").unwrap();
        assert!(ws.sync());
        let recs = lines(&ws.records());
        assert!(recs.iter().any(|r| r.contains("prices.ft")), "{recs:?}");
        assert_eq!(recs, on_disk(&shop));
        // the package's own module changed on disk, under a buffer and then not
        let main = shop.join("src/main.ft");
        ws.set_text(&main, "func main() {}\n").unwrap();
        std::fs::write(&main, "import prices { price }\n\nfunc main() {\n  discard price\n}\n").unwrap();
        assert!(ws.sync());
        let held = lines(&ws.records());
        ws.clear_text(&main);
        assert_eq!(lines(&ws.records()), on_disk(&shop));
        std::fs::write(&main, "func main() {}\n").unwrap();
        assert_eq!(held, on_disk(&shop));
    }

    #[test]
    fn a_file_outside_every_package_is_checked_alone() {
        let s = Scratch::new("standalone", &[("notes/one.ft", "import fortis.text { Text }\n\nfunc main() {}\n"), ("shop/project.yaml", MANIFEST), ("shop/src/main.ft", MAIN), ("shop/docs/x.ft", "func f() {}\n")]);
        let one = s.0.join("notes/one.ft");
        let mut ws = Workspace::open(&one).unwrap();
        assert_eq!(ws.mode(), "file");
        let recs = ws.records();
        assert!(recs.iter().any(|r| r.code == "E-NAM-007" && r.file == fortis_diag::paths::shown(&one)), "{:?}", lines(&recs));
        // the held text is checked, and a syntax error is the judgement's record
        ws.set_text(&one, "func main() {\n  let total = missing\n}\n").unwrap();
        assert!(ws.records().iter().any(|r| r.code == "E-NAM-001" && r.line == 2));
        ws.set_text(&one, "func main( {\n").unwrap();
        assert!(ws.records().iter().any(|r| r.code.starts_with("E-SYN")));
        assert!(ws.set_text(&s.0.join("notes/two.ft"), "func f() {}\n").is_err());
        ws.clear_text(&one);
        std::fs::write(&one, "func main() {}\n").unwrap();
        assert!(ws.sync());
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        // a file beside a package's sources, not under its src/ or tests/, is outside it
        assert_eq!(Workspace::open(&s.0.join("shop/docs/x.ft")).unwrap().mode(), "file");
        assert!(Workspace::open(&s.0.join("shop/src/main.ft")).is_err());
    }

    #[test]
    fn a_buffer_that_does_not_parse_is_a_syntax_record() {
        let s = shop("syntax");
        let mut ws = Workspace::open(&s.0).unwrap();
        ws.set_text(&s.0.join("src/prices.ft"), "export pure func price(n: Int) Int => \n").unwrap();
        let recs = ws.records();
        assert!(recs.iter().any(|r| r.code.starts_with("E-SYN") && r.file.ends_with("src/prices.ft")), "{:?}", lines(&recs));
    }

    #[test]
    fn only_a_module_of_the_set_or_an_added_one_takes_a_buffer() {
        let s = shop("refuse");
        let mut ws = Workspace::open(&s.0).unwrap();
        // an unsaved .ft file under src/ or tests/ is an added module (D-1743); anything else is refused
        assert!(ws.set_text(&s.0.join("src/absent.ft"), "func f() {}\n").is_ok());
        assert!(ws.set_text(&s.0.join("tests/absent.ft"), "func f() {}\n").is_ok());
        assert!(ws.set_text(&s.0.join("src/notes.txt"), "x").is_err());
        assert!(ws.set_text(&s.0.join("scripts/tool.ft"), "func f() {}\n").is_err());
        assert!(ws.set_text(&s.0.parent().unwrap().join("elsewhere.ft"), "func f() {}\n").is_err());
        assert!(ws.set_text(&s.0.join("project.yaml"), MANIFEST).is_err());
        // a module named through `.` and `..` is the same module
        assert!(ws.set_text(&s.0.join("src/../src/./prices.ft"), PRICES).is_ok());
        assert!(Workspace::open(&s.0.join("src/main.ft")).is_err());
        assert!(Workspace::open(&s.0.join("absent")).is_err());
    }

    #[test]
    fn snapshot_follows_the_held_texts() {
        let s = shop("snapshot");
        let mut ws = Workspace::open(&s.0).unwrap();
        let first = ws.snapshot();
        assert_eq!(first.len(), 64);
        assert_eq!(Workspace::open(&s.0).unwrap().snapshot(), first);
        let prices = s.0.join("src/prices.ft");
        ws.set_text(&prices, "export pure func price(n: Int) Int => 4\n").unwrap();
        let held = ws.snapshot();
        assert_ne!(held, first);
        // a buffer equal to the file it covers is the same state
        ws.set_text(&prices, PRICES).unwrap();
        assert_eq!(ws.snapshot(), first);
        ws.clear_text(&prices);
        assert_eq!(ws.snapshot(), first);
        // a change on disk shows only after `sync`
        std::fs::write(&prices, "export pure func price(n: Int) Int => 5\n").unwrap();
        assert_eq!(ws.snapshot(), first);
        assert!(ws.sync());
        assert_ne!(ws.snapshot(), first);
        assert!(!ws.sync());
    }

    #[test]
    fn sync_reads_disk_changes_and_structure() {
        let s = shop("sync");
        let mut ws = Workspace::open(&s.0).unwrap();
        // the held text is the one checked until `sync` reads the change on disk
        let prices = s.0.join("src/prices.ft");
        std::fs::write(&prices, "export pure func price(n: Int) Int => missing\n").unwrap();
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        assert!(ws.sync());
        assert!(ws.records().iter().any(|r| r.file.ends_with("src/prices.ft")));
        std::fs::write(&prices, PRICES).unwrap();
        // a module added on disk becomes an input; a buffer over a module whose file is removed stays, as an added
        // module, until it is cleared (D-1743)
        let extra = s.0.join("src/extra.ft");
        std::fs::write(&extra, "export func extra() Int => 1\n").unwrap();
        assert!(ws.sync());
        assert_eq!(ws.mode(), "incremental");
        ws.set_text(&extra, "export func extra() Int => missing\n").unwrap();
        std::fs::remove_file(&extra).unwrap();
        assert!(ws.sync());
        assert!(ws.holds(&extra));
        assert_eq!(ws.mode(), "fallback");
        assert!(ws.records().iter().any(|r| r.code == "E-NAM-001" && r.file.ends_with("src/extra.ft")), "{:?}", lines(&ws.records()));
        ws.clear_text(&extra);
        assert_eq!(ws.mode(), "incremental");
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        // an edited manifest is an input too, and its refusal is a record
        std::fs::write(s.0.join("project.yaml"), "name: shop\n").unwrap();
        assert!(ws.sync());
        let recs = ws.records();
        assert_eq!(recs.len(), 1, "{:?}", lines(&recs));
        assert!(recs[0].file.ends_with("project.yaml") && recs[0].message.contains("manifest lacks version"));
    }

    /// The records of a package directory with some files written, on disk (the batch check, as `on_disk`), the files
    /// restored afterwards.
    fn saved(dir: &Path, files: &[(&Path, Option<&str>)]) -> Vec<String> {
        let before: Vec<Option<String>> = files.iter().map(|(p, _)| std::fs::read_to_string(p).ok()).collect();
        for (p, text) in files {
            match text {
                Some(t) => {
                    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                    std::fs::write(p, t).unwrap()
                }
                None => {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let out = on_disk(dir);
        for ((p, _), old) in files.iter().zip(before) {
            match old {
                Some(t) => std::fs::write(p, t).unwrap(),
                None => {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        out
    }

    /// D-1743: an unsaved new module, in src/ and in tests/, is checked as the package with it saved, and is imported
    /// by the modules that name it; cleared, it is gone.
    #[test]
    fn an_unsaved_new_module_is_an_added_module() {
        let s = shop("added");
        let mut ws = Workspace::open(&s.0).unwrap();
        let (fresh, main, probe) = (s.0.join("src/fresh.ft"), s.0.join("src/main.ft"), s.0.join("tests/probe.ft"));
        let fresh_text = "export func triple(x: Int) Int => x * 3\nfunc bad() Int => missing(1)\n";
        let main_text = "import shop.prices { price }\nimport shop.fresh { triple }\n\nfunc main() {\n  let total = price(triple(2))\n}\n";
        let probe_text = "import shop.fresh { triple }\n\ntest \"triples\" {\n  expect triple(2) == 6\n}\n";
        ws.set_text(&fresh, fresh_text).unwrap();
        ws.set_text(&main, main_text).unwrap();
        ws.set_text(&probe, probe_text).unwrap();
        assert_eq!(ws.mode(), "fallback");
        let held = lines(&ws.records());
        assert!(held.iter().any(|r| r.contains("src/fresh.ft") && r.contains("E-NAM-001")), "{held:?}");
        assert!(!held.iter().any(|r| r.contains("has no module")), "{held:?}");
        assert_eq!(held, saved(&s.0, &[(&fresh, Some(fresh_text)), (&main, Some(main_text)), (&probe, Some(probe_text))]));
        // its own check is `fortisc check FILE`'s, as saved
        let mine: Vec<String> = ws.module_records(&fresh, "fresh.ft").unwrap().iter().map(Record::to_json_line).collect();
        assert!(mine.iter().any(|r| r.contains("E-NAM-001")), "{mine:?}");
        // the snapshot covers the added module
        let with = ws.snapshot();
        ws.clear_text(&fresh);
        ws.clear_text(&probe);
        assert_ne!(ws.snapshot(), with);
        assert_eq!(lines(&ws.records()), saved(&s.0, &[(&main, Some(main_text))]));
        ws.clear_text(&main);
        assert_eq!(ws.mode(), "incremental");
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
    }

    /// D-1922: a buffer is dropped only by `clear_text`. Across a manifest that stops loading and loads again, a held
    /// module's file removed and restored, and a dependency dropped and taken again, the records are always the
    /// batch check of the files on disk with the buffers saved over them, and `verify` finds nothing.
    #[test]
    fn a_buffer_is_kept_until_the_client_clears_it() {
        let s = Scratch::new("kept", &[
            ("shop/project.yaml", "name: shop\nversion: 1.0.0\nentry: main\ndependencies:\n  prices: 1.0.0\n"),
            ("shop/src/main.ft", "import prices { price }\nimport shop.lib { double }\n\nfunc main() {\n  let total = price(double(200))\n  discard total\n}\n"),
            ("shop/src/lib.ft", "export func double(x: Int<0..100>) Int => x * 2\n"),
            ("prices/project.yaml", "name: prices\nversion: 1.0.0\nroot: prices\nexports: [prices]\n"),
            ("prices/src/prices.ft", "export pure func price(n: Int) Int => n\n"),
        ]);
        let shop = s.0.join("shop");
        let (manifest, main, lib, dep) = (shop.join("project.yaml"), shop.join("src/main.ft"), shop.join("src/lib.ft"), s.0.join("prices/src/prices.ft"));
        let good = std::fs::read_to_string(&manifest).unwrap();
        let (widened, narrow) = ("export func double(x: Int<0..1000>) Int => x * 2\n", "export func double(x: Int<0..100>) Int => x * 2\n");
        let mut ws = Workspace::open(&shop).unwrap();
        // on disk, double(200) breaks its refinement; the buffer widens it
        assert!(ws.records().iter().any(|r| r.code == "E-REF-001"), "{:?}", lines(&ws.records()));
        ws.set_text(&lib, widened).unwrap();
        let held = saved(&shop, &[(&lib, Some(widened))]);
        assert_eq!(lines(&ws.records()), held);
        assert!(held.is_empty(), "{held:?}");
        // A: the manifest stops loading (an unknown key), then loads again
        std::fs::write(&manifest, format!("{good}not_a_key: 1\n")).unwrap();
        assert!(ws.sync());
        let refused = lines(&ws.records());
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(ws.holds(&lib));
        // while it does not load, a module's text is held (and checked by nothing), and the records are the manifest's
        let edited = "import prices { price }\nimport shop.lib { double }\n\nfunc main() {\n  let total = price(double(300))\n  discard total\n}\n";
        ws.set_text(&main, edited).unwrap();
        assert!(ws.unchecked(&main).is_some());
        assert_eq!(lines(&ws.records()), refused);
        std::fs::write(&manifest, &good).unwrap();
        assert!(ws.sync());
        assert!(ws.unchecked(&main).is_none());
        assert_eq!(lines(&ws.records()), saved(&shop, &[(&lib, Some(widened)), (&main, Some(edited))]));
        assert_eq!(ws.verify(), Vec::<String>::new());
        // B: the held module's file removed, then restored with its old text: the buffer is its text throughout
        std::fs::remove_file(&lib).unwrap();
        assert!(ws.sync());
        assert_eq!(ws.mode(), "fallback");
        assert_eq!(lines(&ws.records()), saved(&shop, &[(&lib, Some(widened)), (&main, Some(edited))]));
        std::fs::write(&lib, narrow).unwrap();
        assert!(ws.sync());
        assert_eq!(ws.mode(), "batch");
        assert_eq!(lines(&ws.records()), saved(&shop, &[(&lib, Some(widened)), (&main, Some(edited))]));
        assert_eq!(ws.verify(), Vec::<String>::new());
        // a dependency's module held, the dependency dropped from the manifest and taken again
        let renamed = "export pure func price(n: Int) Int => n + missing\n";
        ws.set_text(&dep, renamed).unwrap();
        std::fs::write(&manifest, "name: shop\nversion: 1.0.0\nentry: main\n").unwrap();
        assert!(ws.sync());
        assert!(ws.holds(&dep));
        assert_eq!(lines(&ws.records()), saved(&shop, &[(&lib, Some(widened)), (&main, Some(edited))]));
        std::fs::write(&manifest, &good).unwrap();
        assert!(ws.sync());
        let with_dep = lines(&ws.records());
        assert!(with_dep.iter().any(|r| r.contains("prices.ft") && r.contains("E-NAM-001")), "{with_dep:?}");
        assert_eq!(with_dep, saved(&shop, &[(&lib, Some(widened)), (&main, Some(edited)), (&dep, Some(renamed))]));
        assert_eq!(ws.verify(), Vec::<String>::new());
        // the client's word drops each
        ws.clear_text(&dep);
        ws.clear_text(&main);
        ws.clear_text(&lib);
        assert_eq!(lines(&ws.records()), on_disk(&shop));
    }

    /// D-1742: a module's check is `module_check`'s, with both fallbacks: a sibling that does not parse (the module is
    /// not name-checked) and a sibling's name error (the module is still type-checked).
    #[test]
    fn a_module_check_has_both_fallbacks() {
        let s = Scratch::new("fallbacks", &[
            ("project.yaml", MANIFEST),
            ("src/main.ft", "import shop.lib { double }\n\nfunc main() {\n  let total = double(\"two\")\n}\n"),
            ("src/lib.ft", "export func double(x: Int) Int => x * 2\nexport func oops() Int => \n"),
        ]);
        let mut ws = Workspace::open(&s.0).unwrap();
        let (main, lib) = (s.0.join("src/main.ft"), s.0.join("src/lib.ft"));
        let package = ws.records();
        assert!(package.iter().all(|r| r.file.ends_with("src/lib.ft")), "{:?}", lines(&package));
        let mine = ws.module_records(&main, &main.display().to_string()).unwrap();
        assert_eq!(mine.len(), 1, "{:?}", lines(&mine));
        assert!(mine[0].code == "E-NAM-001" && mine[0].file.ends_with("project.yaml") && mine[0].message == fortis_names::resolve::NOT_NAME_CHECKED);
        // the sibling parses but names a module that does not exist: this module is type-checked
        ws.set_text(&lib, "import shop.nothere { zed }\nexport func double(x: Int) Int => x * 2\n").unwrap();
        let package = ws.records();
        assert!(package.iter().all(|r| r.file.ends_with("src/lib.ft")), "{:?}", lines(&package));
        let mine = ws.module_records(&main, &main.display().to_string()).unwrap();
        assert!(!mine.is_empty() && mine.iter().all(|r| r.file.ends_with("src/main.ft")), "{:?}", lines(&mine));
        // the shared check over the same texts saved
        std::fs::write(&lib, "import shop.nothere { zed }\nexport func double(x: Int) Int => x * 2\n").unwrap();
        let search = s.0.parent().unwrap();
        let disk = fortis_names::project::with_test_modules(true, || fortis_names::resolver::with_import_lints(false, || module_check(PackageSet::load(&s.0, search), &s.0, &main, None)));
        assert_eq!(lines(&mine), lines(&disk));
        // a file of another package, or outside every package, is no module of this one
        assert!(ws.module_records(&s.0.parent().unwrap().join("x.ft"), "x.ft").is_err());
    }

    /// D-2422: after each of a series of edits, every module's records read from the database's answer for the package are
    /// those of the module's own check (`fortisc check FILE`'s path, `module_check`), record for record; and they are read
    /// so in every case but the one where the module's check types a package that the package's check does not.
    #[test]
    fn a_module_s_records_from_the_package_s_are_its_own_check_s() {
        const MAIN: &str = "import shop.lib { double }\nimport shop.util { half }\n\nfunc main() {\n  let a = double(2)\n  let b = half(4)\n}\n";
        const LIB: &str = "export func double(x: Int<0..100>) Int => x * 2\n\nexport func oops(n: Int) String => \"n\"\n";
        const UTIL: &str = "import shop.lib { double }\n\nexport func half(x: Int<0..100>) Int => x / 2\n\nexport func twice(x: Int<0..10>) Int => double(x)\n";
        let s = Scratch::new("held", &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/lib.ft", LIB), ("src/util.ft", UTIL)]);
        let mut ws = Workspace::open(&s.0).unwrap();
        assert_eq!(ws.mode(), "incremental");
        let files = ["src/main.ft", "src/lib.ft", "src/util.ft"].map(|f| s.0.join(f));
        let (main, lib, util) = (&files[0], &files[1], &files[2]);
        let typed_elsewhere = "export func double(x: Int<0..100>) Int => x * 2\n\nexport func oops(n: Int) String => n\n";
        let unused = "import shop.lib { double, oops }\n\nexport func half(x: Int<0..100>) Int => x / 2\n\nexport func twice(x: Int<0..10>) Int => double(x)\n";
        let edits: Vec<(&PathBuf, String, bool)> = vec![
            // (file, its text, whether the database answers each module)
            (lib, typed_elsewhere.to_string(), true),
            (util, unused.to_string(), true),
            (lib, LIB.to_string(), true),
            (main, MAIN.replace("half(4)", "half(\"4\")"), true),
            (main, MAIN.replace("double(2)", "missing(2)"), true),
            (util, "export func half(x: Int) Int =>\n".to_string(), true),
            (main, "import shop.lib { double }\nfunc main( {\n".to_string(), true),
            (main, MAIN.to_string(), true),
            (util, UTIL.to_string(), true),
            (util, UTIL.replace("import shop.lib { double }", "import shop.gone { double }"), false),
            (util, format!("{UTIL}\n// a comment\n"), true),
        ];
        let check = |ws: &Workspace, step: &str, answered: bool| {
            let package = ws.records();
            for f in &files {
                let shown = f.display().to_string();
                let own = ws.module_records_with(None, f, &shown).unwrap();
                let held = ws.module_check_held(&package, &normal(f), &fortis_names::project::absolute_path(f), &fortis_names::library::repo_root());
                match held {
                    Some(held) => assert_eq!(lines(&held), lines(&own), "{step}: {}", f.display()),
                    None => assert!(!answered, "{step}: the database does not answer {}", f.display()),
                }
                assert_eq!(lines(&ws.module_records(f, &shown).unwrap()), lines(&own), "{step}: {}", f.display());
            }
        };
        let codes = |ws: &Workspace, f: &PathBuf| ws.module_records(f, &f.display().to_string()).unwrap().iter().map(|r| r.code.clone()).collect::<Vec<_>>();
        check(&ws, "open", true);
        for (i, (file, text, answered)) in edits.iter().enumerate() {
            ws.set_text(file, text).unwrap();
            check(&ws, &format!("edit {i}"), *answered);
            match i {
                // a module's unused import, while another module has a type error: the package's records have no lint, and
                // the module's check gives it
                1 => {
                    assert!(!ws.records().iter().any(|r| r.code == "E-NAM-007"));
                    assert!(codes(&ws, util).contains(&"E-NAM-007".to_string()));
                }
                2 => assert!(ws.records().iter().any(|r| r.code == "E-NAM-007")),
                // a module that does not parse: each other module is not name-checked
                5 => assert_eq!(codes(&ws, lib), vec!["E-NAM-001".to_string()]),
                _ => {}
            }
        }
    }

    #[test]
    fn inputs_change_and_their_kind() {
        let s = shop("inputs");
        let first = Inputs::read(&s.0);
        assert_eq!(first.modules.len(), 2);
        assert_eq!(first.packages, vec![normal(&s.0)]);
        assert_eq!(Inputs::read(&s.0).changed_since(&first), None);
        std::fs::write(s.0.join("src/prices.ft"), "export pure func price(n: Int) Int => n + 1\n").unwrap();
        let edited = Inputs::read(&s.0);
        assert_eq!(edited.changed_since(&first), Some((false, vec![normal(&s.0.join("src/prices.ft"))])));
        std::fs::write(s.0.join("src/extra.ft"), "func f() {}\n").unwrap();
        assert_eq!(Inputs::read(&s.0).changed_since(&edited).map(|c| c.0), Some(true));
        std::fs::remove_file(s.0.join("src/extra.ft")).unwrap();
        std::fs::write(s.0.join("project.yaml"), "name: shop\nversion: 1.0.1\nentry: main\n").unwrap();
        assert_eq!(Inputs::read(&s.0).changed_since(&edited).map(|c| c.0), Some(true));
    }

    #[test]
    fn module_path_follows_the_package_walk() {
        let s = shop("paths");
        assert_eq!(module_path(&s.0.join("src/a/b.ft")), Some((normal(&s.0), "a.b".to_string())));
        assert_eq!(module_path(&s.0.join("tests/t.ft")), Some((normal(&s.0), "tests.t".to_string())));
        assert_eq!(module_path(&s.0.join("src/../src/./main.ft")), Some((normal(&s.0), "main".to_string())));
        assert_eq!(module_path(&s.0.join("scripts/x.ft")), None);
        assert_eq!(module_path(&s.0.join("src/notes.md")), None);
    }

    /// D-1950 (X-1293): a held file that is no module on disk is added to the package's layout by the loader itself,
    /// so it is refused exactly as the file saved would be (`tests/` beside `src/tests/`, a test-only path an ordinary
    /// file gives, a module path two files give), and `verify`, which checks a saved copy, agrees.
    #[test]
    fn held_files_are_judged_by_the_loader() {
        let s = Scratch::new("held-layout", &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/prices.ft", PRICES), ("src/a.b.ft", "export func q() Int => 1\n"), ("tests/t.ft", "func helper() Int => 1\n")]);
        let mut ws = Workspace::open(&s.0).unwrap();
        assert_eq!(lines(&ws.records()), Vec::<String>::new());
        for (rel, wanted) in [
            ("src/tests/x.ft", "cannot coexist"),
            ("src/tests.t.ft", "test-only module path tests.t also belongs to src/: tests/t.ft and src/tests.t.ft"),
            ("src/a/b.ft", "module path a.b is given by two files, src/a.b.ft and src/a/b.ft"),
        ] {
            let file = s.0.join(rel);
            let text = "export func r() Int => missing\n";
            ws.set_text(&file, text).unwrap();
            let held = lines(&ws.records());
            assert!(held.len() == 1 && held[0].contains("E-NAM-011") && held[0].contains(wanted), "{rel}: {held:?}");
            assert_eq!(held, saved(&s.0, &[(&file, Some(text))]), "{rel}");
            assert_eq!(ws.verify(), Vec::<String>::new(), "{rel}");
            // the file's own check is the package's refusal too
            let mine = lines(&ws.module_records(&file, rel).unwrap());
            assert!(mine.iter().any(|r| r.contains("E-NAM-011")), "{rel}: {mine:?}");
            // `saved` leaves the directories it made, and an empty `src/tests/` is itself the refusal
            let _ = std::fs::remove_dir_all(s.0.join("src/tests"));
            let _ = std::fs::remove_dir_all(s.0.join("src/a"));
            ws.clear_text(&file);
            assert_eq!(lines(&ws.records()), Vec::<String>::new(), "{rel}");
        }
        // a held file in a nested package is no file of this one
        std::fs::create_dir_all(s.0.join("src/inner")).unwrap();
        std::fs::write(s.0.join("src/inner/project.yaml"), "name: inner\nversion: 1.0.0\n").unwrap();
        assert!(ws.set_text(&s.0.join("src/inner/x.ft"), "func f() {}\n").is_err());
    }

    /// D-1950: `verify` checks the package saved (a scratch copy with the held texts written), whichever path answers:
    /// the copy's records are the batch check of those texts on disk, named as the workspace names its files.
    #[test]
    fn verify_checks_a_saved_copy_whichever_path_answers() {
        let s = shop("saved-copy");
        let mut ws = Workspace::open(&s.0).unwrap();
        let (fresh, main) = (s.0.join("src/fresh.ft"), s.0.join("src/main.ft"));
        let fresh_text = "export func f() Int => missing\n";
        let main_text = "import shop.fresh { f }\n\nfunc main() {\n  let n = f()\n}\n";
        ws.set_text(&main, main_text).unwrap();
        assert_eq!(ws.mode(), "incremental");
        assert_eq!(ws.saved_records().unwrap(), ws.neutral(saved(&s.0, &[(&main, Some(main_text))])));
        ws.set_text(&fresh, fresh_text).unwrap();
        assert_eq!(ws.mode(), "fallback");
        let copy = ws.saved_records().unwrap();
        assert!(copy.iter().any(|r| r.contains("src/fresh.ft") && r.contains("E-NAM-001")), "{copy:?}");
        assert_eq!(copy, ws.neutral(saved(&s.0, &[(&fresh, Some(fresh_text)), (&main, Some(main_text))])));
        assert_eq!(ws.verify(), Vec::<String>::new());
    }

    /// A package and its saved copy are compared in one spelling of their directories: as given, absolute, or as
    /// `rel` names it, in a record's file and in a correction's alike.
    #[test]
    fn neutral_lines_write_every_spelling_of_the_directory_once() {
        let root = fortis_names::library::repo_root();
        let dir = root.join("build/some/where");
        let line = format!("{{\"file\": \"build/some/where/p/src/a.ft\", \"correction\": {{\"file\": \"{}/p/src/a.ft\"}}, \"other\": \"library/x.ft\"}}", fortis_diag::paths::shown(&dir));
        let got = neutral_lines(vec![line], &[&dir]);
        assert_eq!(got, vec!["{\"file\": \"<packages>/p/src/a.ft\", \"correction\": {\"file\": \"<packages>/p/src/a.ft\"}, \"other\": \"library/x.ft\"}".to_string()]);
    }

    /// D-1954: a file beside a package, outside its `src/` and `tests/`, is checked alone; its import of the package
    /// is refused at the import, as `fortisc check FILE` refuses it.
    #[test]
    fn a_script_beside_a_package_cannot_import_it() {
        let s = Scratch::new("script", &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/prices.ft", PRICES), ("scripts/tool.ft", "import shop.prices { price }\n\nfunc main() {\n  let n = price(1)\n}\n")]);
        let ws = Workspace::open(&s.0.join("scripts/tool.ft")).unwrap();
        assert_eq!(ws.mode(), "file");
        let recs = ws.records();
        assert!(recs.len() == 1 && recs[0].code == "E-NAM-001" && recs[0].line == 1 && recs[0].column == 8 && recs[0].rule == "LANG-04-01", "{:?}", lines(&recs));
        assert!(recs[0].message.contains("outside the `src/` and `tests/` of package shop"), "{}", recs[0].message);
    }

    /// D-2024: a package directory named with `..` (or as `.`) is the directory `normal` spells: the batch check and
    /// `verify`'s saved copy search one parent for dependencies and name the files alike, so `verify` finds nothing.
    #[test]
    fn a_package_named_through_its_parent_verifies_clean() {
        let s = Scratch::new("parent-spelling", &[("project.yaml", MANIFEST), ("src/main.ft", MAIN), ("src/prices.ft", PRICES)]);
        let mut ws = Workspace::open(&s.0.join("src/..")).unwrap();
        assert_eq!(ws.verify(), Vec::<String>::new());
        ws.set_text(&s.0.join("src/prices.ft"), "export pure func price(n: Int) Int => n + 1\n").unwrap();
        assert_eq!(ws.verify(), Vec::<String>::new());
    }

    /// D-2022: a file below a directory link under `src/` is no module (the walk does not follow the link), so the
    /// workspace refuses to hold it; `verify`'s copy keeps the link a link, so the walk skips it there too, and a
    /// `src/tests` link beside `tests/` is the same refusal in the copy as here.
    #[cfg(unix)]
    #[test]
    fn a_directory_link_below_the_roots_is_no_module_and_stays_a_link_in_the_copy() {
        let s = Scratch::new("dir-link", &[("shop/project.yaml", MANIFEST), ("shop/src/main.ft", MAIN), ("shop/src/prices.ft", PRICES), ("extra/z.ft", "export func z() Int => missing\n")]);
        let shop = s.0.join("shop");
        std::os::unix::fs::symlink("../../extra", shop.join("src/link")).unwrap();
        let mut ws = Workspace::open(&shop).unwrap();
        assert!(ws.set_text(&shop.join("src/link/z.ft"), "export func z() Int => 1\n").is_err());
        assert!(ws.records().is_empty(), "{:?}", lines(&ws.records()));
        assert_eq!(ws.verify(), Vec::<String>::new());
        std::fs::create_dir_all(shop.join("tests")).unwrap();
        std::fs::write(shop.join("tests/t.ft"), "func t() {}\n").unwrap();
        std::os::unix::fs::symlink("../../extra", shop.join("src/tests")).unwrap();
        let ws = Workspace::open(&shop).unwrap();
        assert!(ws.records().iter().any(|r| r.code == "E-NAM-011"), "{:?}", lines(&ws.records()));
        assert_eq!(ws.verify(), Vec::<String>::new());
    }

    #[test]
    fn a_snapshot_covers_the_extra_files_an_answer_reads() {
        let s = Scratch::new("extra", &[("project.yaml", MANIFEST), ("src/main.ft", "func main() {}\n"), ("scripts/tool.ft", "func f() {}\n")]);
        let ws = Workspace::open(&s.0).unwrap();
        let tool = s.0.join("scripts/tool.ft");
        // an input adds nothing; a file that is not one does, as it is on disk now
        assert_eq!(ws.snapshot_with(&[s.0.join("src/main.ft")]), ws.snapshot());
        let before = ws.snapshot_with(&[tool.clone()]);
        assert_ne!(before, ws.snapshot());
        std::fs::write(&tool, "func f() Int => 1\n").unwrap();
        assert_ne!(ws.snapshot_with(&[tool.clone()]), before);
        assert_eq!(ws.snapshot_with(&[s.0.join("absent.ft")]), ws.snapshot());
    }
}
