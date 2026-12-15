//! The daemon's database (v0.9 R1, X-1196): one package directory, as `fortisc check DIR` judges it, kept in memory
//! with the texts the daemon was given. The daemon (`daemon.rs`) and the workspace (`workspace.rs`) ask it, and its
//! records are exactly `fortisc check DIR`'s for the package with those texts on disk.
//!
//! - **Incremental** (`package::Pkg`): a package the query database models, one package with no package dependency,
//!   no `architecture:` section and no `lint:` settings. An edit reruns the queries it can reach.
//! - **Batch**: every other package, checked whole on each request by the calls `fortisc check DIR` makes, over the
//!   package set loaded at `open` with each edited module parsed again in its place. A package with dependencies loads
//!   them with it (they are read-only to the package, and an edit to one of their modules is applied as to any
//!   other); a package with an `architecture:` section gets its `E-ARC` checks; a package with lint settings gets its
//!   lints; a manifest that does not load is its record. Correct by construction; incremental dependencies,
//!   architecture and lints are v1.0's, where the daemon's latency is judged (D-1698).
//! - **Refused**: a package one of whose modules uses the Dependency injection kit (full DI is v1.2; SP-12 design 13).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use fortis_diag::paths::shown;
use fortis_diag::Record;
use fortis_names::resolve::{manifest_record, rel, PackageSet};

use crate::package::{Pkg, Ran, F};

/// Why a package that uses the Dependency injection kit is refused.
pub const DI_REFUSAL: &str = "the Dependency injection kit is outside the daemon's scope (SP-12 design 13; full DI is v1.2)";

/// The directory the resolver finds a package's dependencies in: fortis-names' `search_dir`, the parent of the package
/// directory with `.` collapsed and each `..` as the operating system resolves it, so that `.` and an absolute
/// spelling of one package search one directory (D-2024), and a `..` after a link searches beside the package the
/// operating system resolves (D-2119).
pub fn search_dir(dir: &Path) -> PathBuf {
    fortis_names::project::search_dir(dir)
}

/// A path made absolute against the current directory, with `.` and `..` collapsed lexically (as `rel` collapses
/// them), so that one file has one key however it is named.
pub fn normal(p: &Path) -> PathBuf {
    let absolute = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// The kits' view of the package set, for elaborating one module as the set's load elaborates it.
pub(crate) fn model_packages(ps: &PackageSet) -> Vec<fortis_di::models::SourcePackage> {
    ps.packages
        .iter()
        .map(|(_, p)| fortis_di::models::SourcePackage {
            dir: p.dir.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
            root: p.root.clone(),
            exports: p.exports.iter().cloned().collect(),
            dependencies: p.dependencies.iter().cloned().collect(),
            modules: p.modules.iter().map(|(name, m)| (name.clone(), m.file.clone())).collect(),
        })
        .collect()
}

/// A parse, or the syntax error that stopped it.
pub type ParseResult = Result<Arc<fortis_syntax::Parsed>, fortis_syntax::ModuleError>;

/// A module's text read as the set's load reads it (`Package::parse_all`): elaborated by the kits within the set's
/// model packages, test syntax kept or dropped as the package keeps it. Returns the elaborated text and its parse.
pub fn parse_in_set(ps: &PackageSet, file: &Path, text: &str, include_tests: bool) -> (String, ParseResult) {
    let src = fortis_di::models::with_packages(model_packages(ps), || fortis_di::source_text(file, text.to_string()));
    let parsed = fortis_syntax::parse_module_located(&src).map(|mut parsed| {
        if !include_tests {
            fortis_names::project::program_tree(&mut parsed.root);
        }
        Arc::new(parsed)
    });
    (src, parsed)
}

/// Whether the kits may elaborate a module's text, or read it while elaborating another: a model declaration, a
/// `.where` call, an `application` head (a conservative test of the text; fortis-di decides). The models kit
/// generates a model's members from the `.where` calls of every module and rewrites a call from the models it can see
/// (fortis-di `model_sources`), so one such module's text changes what another's elaboration gives (D-1700).
pub fn kit_relevant(text: &str) -> bool {
    text.contains("model") || text.contains("where") || text.contains("application")
}

/// What `fortisc check DIR` does to the records after the check: a file named absolutely is named relative to the
/// repository (`command_records`), and a warning already given is not given again (`emit_records`).
pub fn finish(mut recs: Vec<Record>) -> Vec<Record> {
    for r in &mut recs {
        if Path::new(&r.file).is_absolute() {
            r.file = rel(Path::new(&r.file));
        }
    }
    let mut seen = HashSet::new();
    recs.retain(|r| r.severity != "warning" || seen.insert(r.to_json_line()));
    recs
}

/// Whether the incremental database models this package set (see the module's documentation).
fn incremental(ps: &PackageSet) -> bool {
    let root = ps.root();
    ps.packages.len() == 1
        && root.dependencies.iter().all(|(d, _)| fortis_names::compat::is_standard(d))
        && root.architecture.is_none()
        && !root.lint.configured
}

/// The batch check over held texts.
pub struct Batch {
    dir: PathBuf,
    /// the package set loaded at `open`, each edited module parsed again in its place; or the manifest's record
    ps: Result<RefCell<PackageSet>, Record>,
    /// every module of the set: its package's index, its module key and its file, in the set's order
    mods: Vec<(usize, String, PathBuf)>,
    /// each module's text as last given: read at `open`, then each edit's
    texts: Vec<String>,
}

impl Batch {
    /// Load the package set at `dir` and read its modules. A manifest that does not load is the batch check's record
    /// for it; a module that uses the Dependency injection kit refuses the package.
    pub fn open(dir: &Path) -> Result<Batch, String> {
        let search = search_dir(dir);
        let ps = match PackageSet::load(dir, &search) {
            Ok(ps) => ps,
            Err(e) => return Ok(Batch { dir: dir.to_path_buf(), ps: Err(manifest_record(&e, &rel(&dir.join("project.yaml")))), mods: vec![], texts: vec![] }),
        };
        let mut mods = vec![];
        let mut texts = vec![];
        for (i, (_, p)) in ps.packages.iter().enumerate() {
            for (key, m) in &p.modules {
                let text = std::fs::read_to_string(&m.file).map_err(|e| format!("{}: {e}", shown(&m.file)))?;
                if fortis_di::scan::uses_di(&text) {
                    return Err(format!("{}: {DI_REFUSAL}", shown(&m.file)));
                }
                mods.push((i, key.clone(), m.file.clone()));
                texts.push(text);
            }
        }
        Ok(Batch { dir: dir.to_path_buf(), ps: Ok(RefCell::new(ps)), mods, texts })
    }

    fn module_of(&self, file: &str) -> Option<F> {
        let want = normal(&self.dir.join(file));
        self.mods.iter().position(|(_, _, f)| normal(f) == want).map(|i| i as F)
    }

    /// A module's file as the package directory names it (`src/a.ft`, or `../dep/src/b.ft` for a dependency's).
    fn module_file(&self, f: F) -> String {
        let file = normal(&self.mods[f as usize].2);
        let dir = normal(&self.dir);
        match file.strip_prefix(&dir) {
            Ok(p) => shown(&p),
            Err(_) => {
                let up = dir.components().count() - dir.components().zip(file.components()).take_while(|(a, b)| a == b).count();
                let common: PathBuf = dir.components().zip(file.components()).take_while(|(a, b)| a == b).map(|(a, _)| a.as_os_str()).collect();
                let mut out = PathBuf::new();
                for _ in 0..up {
                    out.push("..");
                }
                shown(out.join(file.strip_prefix(&common).unwrap_or(&file)))
            }
        }
    }

    fn set_source(&mut self, f: F, text: &str) -> Result<(), String> {
        if fortis_di::scan::uses_di(text) {
            return Err(DI_REFUSAL.into());
        }
        let Ok(ps) = &self.ps else { return Err("the package's manifest does not load".into()) };
        let relevant = kit_relevant(text) || kit_relevant(&self.texts[f as usize]);
        self.texts[f as usize] = text.to_string();
        let mut ps = ps.borrow_mut();
        // the edited module, and when the kits read it, every module they elaborate (D-1700)
        for (g, (pi, key, file)) in self.mods.iter().enumerate() {
            if g != f as usize && !(relevant && kit_relevant(&self.texts[g])) {
                continue;
            }
            let include = ps.packages[*pi].1.include_tests;
            let (_, parsed) = parse_in_set(&ps, file, &self.texts[g], include);
            let m = ps.packages[*pi].1.modules.get_mut(key).expect("a module of the set");
            match parsed {
                Ok(p) => {
                    m.parsed = Some(p);
                    m.error = None;
                }
                Err(e) => {
                    m.parsed = None;
                    m.error = Some(e);
                }
            }
        }
        Ok(())
    }

    /// `fortisc check DIR`'s records for the held texts.
    fn check(&self) -> Vec<Record> {
        match &self.ps {
            Ok(ps) => batch_records(&mut ps.borrow_mut(), &self.mods.iter().map(|(_, _, f)| f.clone()).collect::<Vec<_>>(), &self.texts),
            Err(r) => vec![r.clone()],
        }
    }
}

/// `fortisc check DIR`'s records for a package set whose modules hold `texts` (in the set's order, each module's
/// parse already that of its text): `command_records` with no flags, then `with_di_records`, then `emit_records`.
pub fn batch_records(ps: &mut PackageSet, files: &[PathBuf], texts: &[String]) -> Vec<Record> {
    // the kits' registry as the set's load leaves it, for the held texts (each module elaborated within the set)
    fortis_di::models::with_packages(model_packages(ps), || {
        for (file, text) in files.iter().zip(texts) {
            let _ = fortis_di::source_text(file, text.clone());
        }
    });
    // `run` adds to the set's records: each request starts from the load's
    let saved = ps.records.clone();
    let recs = if ps.packages.iter().any(|(_, p)| p.lint.configured) {
        // fortis_types::check::check_package_dir_linted, as `lint_policy_applies` chooses it
        let mut records = ps.run();
        if !records.iter().any(|r| r.severity == "error") {
            records.extend(fortis_types::check::check_package_set_linted(ps, &Default::default()));
        }
        records
    } else {
        // fortis_types::check::check_package_dir, with the unused-import lint `check` adds
        fortis_names::resolver::with_import_lints(false, || {
            let r = ps.run();
            if r.iter().any(|r| r.severity == "error") {
                return r;
            }
            let mut records = r;
            records.extend(fortis_types::check::check_package_set(ps));
            records
        })
    };
    ps.records = saved;
    let mut recs = finish_paths(recs);
    // fortisc's `with_di_records`: each module read again (outside the set), then the kits' report
    for (f, text) in files.iter().zip(texts) {
        let _ = fortis_di::source_text(f, text.clone());
    }
    fortis_di::report_with(&mut recs, files, &|f: &Path| rel(f));
    finish(recs)
}

/// `command_records`' renaming alone (before the kits' report, as fortisc orders them).
fn finish_paths(mut recs: Vec<Record>) -> Vec<Record> {
    for r in &mut recs {
        if Path::new(&r.file).is_absolute() {
            r.file = rel(Path::new(&r.file));
        }
    }
    recs
}

/// The daemon's database for one package directory.
pub enum Db {
    Incremental(Pkg),
    Batch(Batch),
}

impl Db {
    /// Open the package at `dir`. `Err` only for a package that uses the Dependency injection kit, or a module that
    /// cannot be read.
    pub fn open(dir: &Path) -> Result<Db, String> {
        let search = search_dir(dir);
        if let Ok(ps) = PackageSet::load(dir, &search) {
            if incremental(&ps) {
                for (_, m) in &ps.root().modules {
                    let text = std::fs::read_to_string(&m.file).map_err(|e| format!("{}: {e}", shown(&m.file)))?;
                    if fortis_di::scan::uses_di(&text) {
                        return Err(format!("{}: {DI_REFUSAL}", shown(&m.file)));
                    }
                }
                drop(ps);
                return Pkg::open(dir).map(Db::Incremental);
            }
        }
        Batch::open(dir).map(Db::Batch)
    }

    /// `incremental` or `batch`: how the database answers (the daemon's `open` reply says).
    pub fn mode(&self) -> &'static str {
        match self {
            Db::Incremental(_) => "incremental",
            Db::Batch(_) => "batch",
        }
    }

    /// The package directory as the caller named it.
    pub fn dir(&self) -> &Path {
        match self {
            Db::Incremental(p) => &p.dir,
            Db::Batch(b) => &b.dir,
        }
    }

    /// The module of a file named relative to the package directory (`src/a.ft`, `../dep/src/b.ft`) or absolutely.
    pub fn module_of(&self, file: &str) -> Option<F> {
        match self {
            Db::Incremental(p) => {
                let want = normal(&p.dir.join(file));
                (0..p.module_count() as F).find(|f| normal(&p.dir.join(p.module_file(*f))) == want)
            }
            Db::Batch(b) => b.module_of(file),
        }
    }

    /// Every module's file as `module_file` names it.
    pub fn module_files(&self) -> Vec<String> {
        let n = match self {
            Db::Incremental(p) => p.module_count(),
            Db::Batch(b) => b.mods.len(),
        };
        (0..n as F).map(|f| self.module_file(f)).collect()
    }

    pub fn module_file(&self, f: F) -> String {
        match self {
            Db::Incremental(p) => p.module_file(f),
            Db::Batch(b) => b.module_file(f),
        }
    }

    /// A module's text as last given.
    pub fn module_text(&self, f: F) -> String {
        match self {
            Db::Incremental(p) => p.module_text(f).to_string(),
            Db::Batch(b) => b.texts[f as usize].clone(),
        }
    }

    /// Give a module its text. A text that uses the Dependency injection kit is refused and changes nothing.
    pub fn set_source(&mut self, f: F, text: &str) -> Result<(), String> {
        match self {
            Db::Incremental(p) => p.set_source(f, text),
            Db::Batch(b) => b.set_source(f, text),
        }
    }

    /// `fortisc check DIR`'s records for the package with the texts the database holds, and what ran.
    pub fn check(&self) -> (Rc<Vec<Record>>, Ran) {
        match self {
            Db::Incremental(p) => p.check(),
            Db::Batch(b) => (Rc::new(b.check()), Ran::default()),
        }
    }

    /// The deep comparison: the incremental database's memos against a fresh database's (SP-12 design 9), and for
    /// either kind, its records against the batch check's over the same texts in a database opened afresh. Returns
    /// the differences (at most 20).
    pub fn verify(&self) -> Vec<String> {
        let mine = self.check().0;
        // a database that answers by the batch check keeps no memos to compare
        let mut out = match self {
            Db::Incremental(p) if !p.falls_back() => {
                let diffs = p.verify();
                p.reelaborate();
                diffs
            }
            _ => vec![],
        };
        let mut fresh = match Batch::open(self.dir()) {
            Ok(b) => b,
            Err(e) => return vec![format!("the fresh batch check did not open: {e}")],
        };
        for (f, file) in self.module_files().iter().enumerate() {
            let text = self.module_text(f as F);
            match fresh.module_of(file) {
                Some(g) if fresh.texts[g as usize] != text => {
                    if let Err(e) = fresh.set_source(g, &text) {
                        out.push(format!("{file}: the fresh batch check refused the text: {e}"));
                    }
                }
                Some(_) => {}
                None => out.push(format!("{file}: not a module of a fresh package set")),
            }
        }
        let theirs = fresh.check();
        // the fresh load elaborated every module from disk: give the kits' registry the held texts again
        if let Db::Incremental(p) = self {
            p.reelaborate();
        }
        let a: Vec<String> = mine.iter().map(Record::to_json_line).collect();
        let b: Vec<String> = theirs.iter().map(Record::to_json_line).collect();
        if a != b {
            out.push(format!("records: {} here, {} from the batch check over the same texts", a.len(), b.len()));
            let missing: BTreeMap<usize, &String> = b.iter().enumerate().filter(|(_, x)| !a.contains(x)).collect();
            for (i, x) in a.iter().enumerate().filter(|(_, x)| !b.contains(x)).take(5) {
                out.push(format!("record {i} here only: {x}"));
            }
            for (i, x) in missing.into_iter().take(5) {
                out.push(format!("record {i} of the batch check only: {x}"));
            }
        }
        out.truncate(20);
        out
    }

    pub fn memo_count(&self) -> usize {
        match self {
            Db::Incremental(p) => p.memo_count(),
            Db::Batch(_) => 0,
        }
    }

    pub fn memo_counts(&self) -> BTreeMap<&'static str, usize> {
        match self {
            Db::Incremental(p) => p.memo_counts(),
            Db::Batch(_) => BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fortisc check DIR`'s records over the files on disk, for a package directory with no flags: `command_records`,
    /// `with_di_records` and `emit_records`, as fortisc's `main` makes them (the reference these tests hold the database
    /// to; conformance/tools/daemon_check.py holds it to the command itself).
    fn fortisc_check(dir: &Path) -> Vec<String> {
        let search = dir.parent().unwrap();
        let linted = PackageSet::load(dir, search).map_or(true, |ps| ps.packages.iter().any(|(_, p)| p.lint.configured));
        let recs = if linted {
            fortis_types::check::check_package_dir_linted(dir, search, &Default::default())
        } else {
            fortis_names::resolver::with_import_lints(false, || fortis_types::check::check_package_dir(dir, search))
        };
        let mut recs = finish_paths(recs);
        let files: Vec<PathBuf> = PackageSet::load(dir, search).map(|ps| ps.packages.iter().flat_map(|(_, p)| p.modules.values().map(|m| m.file.clone())).collect()).unwrap_or_default();
        for f in &files {
            let _ = fortis_di::source(f);
        }
        fortis_di::report_with(&mut recs, &files, &|f: &Path| rel(f));
        lines(&finish(recs))
    }

    fn lines(records: &[Record]) -> Vec<String> {
        records.iter().map(Record::to_json_line).collect()
    }

    /// Scratch packages under the system's temporary directory (the gate gives each step its own), removed when
    /// dropped: copies of corpus packages, or packages written here.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("fortis-v09-db-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn copy(tag: &str, packages: &[&str]) -> Scratch {
            let s = Scratch::new(tag);
            let corpus = fortis_names::library::repo_root().join("conformance/packages");
            for p in packages {
                copy_dir(&corpus.join(p), &s.0.join(p));
            }
            s
        }
        fn write(&self, path: &str, text: &str) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        fn pkg(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                copy_dir(&e.path(), &to.join(e.file_name()));
            } else {
                std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    }

    /// Open the package, then write each edit to the file on disk and give it to the database; after each, and at
    /// `open`, the database's records equal the reference's, and `verify` finds nothing at the end. Returns the
    /// database. (The file is written first because the models kit reads a module's siblings from disk: D-1700.)
    fn agrees(dir: &Path, mode: &str, edits: &[(&str, &str)]) -> Db {
        let mut db = Db::open(dir).unwrap();
        assert_eq!(db.mode(), mode, "{}", dir.display());
        assert_eq!(lines(&db.check().0), fortisc_check(dir), "{} at open", dir.display());
        for (file, text) in edits {
            let f = db.module_of(file).unwrap_or_else(|| panic!("{file} is a module of {}", dir.display()));
            std::fs::write(dir.join(file), text).unwrap();
            db.set_source(f, text).unwrap();
            assert_eq!(lines(&db.check().0), fortisc_check(dir), "{} after editing {file}", dir.display());
        }
        assert_eq!(db.verify(), Vec::<String>::new(), "{}", dir.display());
        db
    }

    fn text(dir: &Path, file: &str) -> String {
        std::fs::read_to_string(dir.join(file)).unwrap()
    }

    #[test]
    fn a_package_with_dependencies_is_checked_with_them() {
        let s = Scratch::copy("deps", &["acme.app", "acme.billing", "acme.util@1.0.0", "acme.util@2.0.0"]);
        let app = s.pkg("acme.app");
        let db = agrees(&app, "batch", &[]);
        // the dependencies' modules are the database's too, named from the package directory
        let files = db.module_files();
        assert!(files.iter().any(|f| f.starts_with("../acme.billing/")), "{files:?}");
        assert!(files.iter().any(|f| f.starts_with("src/")), "{files:?}");
    }

    #[test]
    fn an_edit_to_a_dependency_module_is_applied() {
        let s = Scratch::new("dep-edit");
        s.write("shop/project.yaml", "name: shop\nversion: 1.0.0\nentry: main\ndependencies:\n  prices: 1.0.0\n");
        s.write("shop/src/main.ft", "import prices { price }\n\nfunc main() {\n  let total = price(2)\n  discard total\n}\n");
        s.write("prices/project.yaml", "name: prices\nversion: 1.0.0\nroot: prices\nexports: [prices]\n");
        s.write("prices/src/prices.ft", "export pure func price(n: Int) Int => n\n");
        let shop = s.pkg("shop");
        let fine = fortisc_check(&shop);
        assert_eq!(fine, Vec::<String>::new());
        let db = agrees(&shop, "batch", &[("../prices/src/prices.ft", "export pure func price(n: Int) Int => missing\n"), ("../prices/src/prices.ft", "export pure func price(n: Int) Int => n\n")]);
        assert_eq!(lines(&db.check().0), fine);
    }

    #[test]
    fn architecture_lints_and_manifests_are_the_batch_checks() {
        let s = Scratch::copy("arch", &["architecture.domain-adapter", "t6.lint.strict", "t6.lint.default"]);
        let arch = s.pkg("architecture.domain-adapter");
        let db = agrees(&arch, "batch", &[]);
        assert!(db.check().0.iter().any(|r| r.code.starts_with("E-ARC")));
        let first = db.module_files()[0].clone();
        let original = text(&arch, &first);
        agrees(&arch, "batch", &[(&first, &format!("// a line above\n{original}")), (&first, &original)]);
        agrees(&s.pkg("t6.lint.strict"), "batch", &[]);
        // a manifest that names no lint settings is not linted
        agrees(&s.pkg("t6.lint.default"), "incremental", &[]);
        // a manifest that does not load is its record, and the package has no modules to edit
        let bad = Scratch::new("manifest");
        bad.write("shop/project.yaml", "name: shop\n");
        bad.write("shop/src/main.ft", "func main() {}\n");
        let db = agrees(&bad.pkg("shop"), "batch", &[]);
        assert_eq!(db.check().0.len(), 1);
        assert!(db.module_files().is_empty());
    }

    #[test]
    fn the_dependency_injection_kit_is_refused() {
        let s = Scratch::new("di");
        s.write("shop/project.yaml", "name: shop\nversion: 1.0.0\n");
        s.write("shop/src/main.ft", "export class Clock {\n  inject now: Int\n}\n");
        let err = Db::open(&s.pkg("shop")).err().expect("refused");
        assert!(err.contains(DI_REFUSAL) && err.contains("main.ft"), "{err}");
        // a text that uses it is refused by an open database, which keeps its text
        let ok = Scratch::new("di-edit");
        ok.write("shop/project.yaml", "name: shop\nversion: 1.0.0\n");
        ok.write("shop/src/main.ft", "export func f() Int => 1\n");
        let mut db = Db::open(&ok.pkg("shop")).unwrap();
        let f = db.module_of("src/main.ft").unwrap();
        assert!(db.set_source(f, "export class Clock {\n  inject now: Int\n}\n").is_err());
        assert_eq!(db.module_text(f), "export func f() Int => 1\n");
    }

    #[test]
    fn unused_imports_and_bare_variants_are_finished_after_the_typer() {
        let s = Scratch::copy("names", &["bad.bare.variant.scope", "cycle.newtype", "g4.identity"]);
        agrees(&s.pkg("bad.bare.variant.scope"), "incremental", &[]);
        let g4 = s.pkg("g4.identity");
        let db = agrees(&g4, "incremental", &[]);
        assert!(db.check().0.iter().any(|r| r.code == "E-NAM-007"));
        // the import used, then unused again
        let app = text(&g4, "src/app.ft");
        agrees(&g4, "incremental", &[("src/app.ft", &app.replacen("import fortis.prelude", "// import fortis.prelude", 1)), ("src/app.ft", &app)]);
        agrees(&s.pkg("cycle.newtype"), "incremental", &[]);
    }

    #[test]
    fn imported_constants_are_seeded() {
        let s = Scratch::copy("consts", &["bad.imported.const", "exec.imported.const"]);
        let dir = s.pkg("bad.imported.const");
        let db = agrees(&dir, "incremental", &[]);
        assert!(db.check().0.iter().any(|r| r.code == "E-TYP-040"));
        agrees(&dir, "incremental", &[("src/vals.ft", "export const limit = \"five\"\n"), ("src/vals.ft", "export const limit = 5\n")]);
        agrees(&s.pkg("exec.imported.const"), "incremental", &[]);
    }

    #[test]
    fn associated_constants_are_seeded() {
        // a class's or an enum's unannotated constant, read in another module, has its initialiser's type there too,
        // and a private one is not visible (9.3, 4.4; X-1317, X-1318), with no module constant in the package
        let s = Scratch::copy("assoc", &["bad.kc.const.private", "exec.kc.const.exports"]);
        let dir = s.pkg("bad.kc.const.private");
        let db = agrees(&dir, "incremental", &[]);
        let codes: Vec<String> = db.check().0.iter().map(|r| r.code.clone()).collect();
        assert!(codes.iter().any(|c| c == "E-TYP-040") && codes.iter().any(|c| c == "E-NAM-004"), "{codes:?}");
        let shapes = text(&dir, "src/shapes.ft");
        agrees(&dir, "incremental", &[("src/shapes.ft", &shapes.replacen("export const label = \"box\"", "export const label = 7", 1)), ("src/shapes.ft", &shapes)]);
        agrees(&s.pkg("exec.kc.const.exports"), "incremental", &[]);
    }

    #[test]
    fn whole_check_state_falls_back_to_the_batch_check() {
        // a closure field pinned in one module and stored again in another (8.4)
        let s = Scratch::copy("pins", &["fun.closure.field", "e2.mixin.effects.bad", "bad.b5.d485_cross_module_mixin"]);
        let dir = s.pkg("fun.closure.field");
        let steps = text(&dir, "src/steps.ft");
        let db = agrees(&dir, "incremental", &[("src/steps.ft", &format!("// a line above\n{steps}")), ("src/steps.ft", &steps)]);
        let Db::Incremental(p) = &db else { unreachable!() };
        assert!(p.falls_back());
        // a mixin applied in another module than its own
        let dir = s.pkg("e2.mixin.effects.bad");
        let db = agrees(&dir, "incremental", &[]);
        assert!(db.check().0.iter().any(|r| r.code == "E-EFF-001"));
        let dir = s.pkg("bad.b5.d485_cross_module_mixin");
        let shapes = text(&dir, "src/shapes.ft");
        agrees(&dir, "incremental", &[("src/shapes.ft", &format!("// a line above\n{shapes}")), ("src/shapes.ft", &shapes)]);
    }

    #[test]
    fn a_parse_the_typer_wrote_to_is_read_again() {
        // a lambda's inferred capture list, written into the parse while `defs.make()` had a type, is not read
        // after `defs` is emptied
        let s = Scratch::copy("captures", &["g2.newtype.deque.read"]);
        let dir = s.pkg("g2.newtype.deque.read");
        let defs = text(&dir, "src/defs.ft");
        agrees(&dir, "incremental", &[("src/defs.ft", ""), ("src/defs.ft", &defs)]);
    }

    #[test]
    fn the_kits_elaborate_again_what_another_module_changes() {
        // the data kit's `.where` calls are rewritten from the model another module declares
        let s = Scratch::copy("models", &["data.public.models"]);
        let dir = s.pkg("data.public.models");
        let rows = text(&dir, "src/rows.ft");
        agrees(&dir, "incremental", &[("src/rows.ft", ""), ("src/rows.ft", &rows)]);
    }

    #[test]
    fn an_application_head_s_schema_records_follow_each_edit() {
        // the head's schema records are the kit's, read by the package's report: an edit from one fault of the head to
        // another changes no module's own records, and the package's records still follow it (D-2404)
        let s = Scratch::copy("heads", &["exec.kitmetrics"]);
        let dir = s.pkg("exec.kitmetrics");
        let (app, events) = (text(&dir, "src/app.ft"), text(&dir, "src/events.ft"));
        let end = app.find("application ").map(|i| i + app[i..].find("\n}").unwrap()).unwrap();
        let head = |entry: &str| format!("{}\n  {entry}{}", &app[..end], &app[end..]);
        let (zero, unknown, own) = (head("shutdownDeadline: 0s"), head("nonsense: 1"), head("files: \"src\""));
        let moved = format!("// a line above the head\n{unknown}");
        let edited = format!("{events}\n// an edit of another module\n");
        agrees(&dir, "incremental", &[("src/app.ft", &zero), ("src/app.ft", &unknown), ("src/events.ft", &edited), ("src/app.ft", &own), ("src/app.ft", &moved), ("src/app.ft", &app), ("src/app.ft", &zero), ("src/events.ft", &events), ("src/app.ft", &app)]);
    }

    #[test]
    fn module_memos_go_when_a_resolver_error_stops_the_check() {
        let s = Scratch::copy("resolver", &["bad.t3.private"]);
        let dir = s.pkg("bad.t3.private");
        let db = Db::open(&dir).unwrap();
        let first = db.module_files()[0].clone();
        let original = text(&dir, &first);
        agrees(&dir, "incremental", &[(&first, ""), (&first, &original)]);
    }

    #[test]
    fn module_files_name_dependencies_from_the_package() {
        let s = Scratch::new("names-of");
        s.write("a/project.yaml", "name: a\nversion: 1.0.0\ndependencies:\n  b: 1.0.0\n");
        s.write("a/src/main.ft", "import b { one }\n\nexport func two() Int => one()\n");
        s.write("b/project.yaml", "name: b\nversion: 1.0.0\nroot: b\nexports: [b]\n");
        s.write("b/src/b.ft", "export func one() Int => 1\n");
        let db = Db::open(&s.pkg("a")).unwrap();
        let files = db.module_files();
        assert_eq!(files, vec!["src/main.ft".to_string(), "../b/src/b.ft".to_string()]);
        for f in &files {
            assert_eq!(db.module_file(db.module_of(f).unwrap()), *f);
        }
        let absolute = normal(&s.pkg("b").join("src/b.ft"));
        assert_eq!(db.module_of(&absolute.display().to_string()), db.module_of("../b/src/b.ft"));
        assert_eq!(db.module_of("src/./../src/main.ft"), db.module_of("src/main.ft"));
        assert!(db.module_of("src/absent.ft").is_none());
    }
}
