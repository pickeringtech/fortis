//! The lockfile `fortis.lock` (Programme 2.1, 10; PROG-ARC-04; DEL-42).
//!
//! A lockfile pins what a build depends on. It names the root package and records digests of the compiler, the
//! standard library (`library/fortis`, `reference/library` and the native runtime crates), the Rust toolchain
//! (`rustc -vV`), and every package the root resolves to, by identity. When a package has a lockfile, its
//! resolution uses only the lockfile. Every dependency that a manifest names must be pinned there at that version.
//! The package found for an identity must have the pinned digest, and the toolchain the pinned digests. A
//! divergence is refused with a record naming it. `E-NAM-020` is a lockfile that disagrees with the manifests;
//! `E-NAM-021` is a digest that differs from the lockfile. Nothing is fetched: packages come from the search
//! directory.
//!
//! The toolchain's own pins are held within a compatibility set (LR 4.1, 4.8; the owner, 27 November 2026; X-1326): when
//! the lockfile's standard-library pin names a set of the same major version as this toolchain's (all of 1.x), a
//! compiler or standard-library digest that differs is a warning on `check`, `run` and `test`, so a locked package keeps
//! checking under every later 1.x toolchain, and it stays an error for `lock --check` and a release build
//! (`verify_toolchain_strictly`), so reproducible builds stay enforced.

use std::collections::BTreeMap;
use std::path::Path;

use fortis_diag::paths::shown;
use fortis_diag::{Json, Record};
use fortis_syntax::characters;

use crate::project::package_files;
use crate::sha256::{sha256, Sha256};

pub const SCHEMA: &str = "fortis.lock/v1";
pub const FILE: &str = "fortis.lock";

/// A lockfile's content.
#[derive(Clone, Debug, PartialEq)]
pub struct Lock {
    pub root: String,
    pub compiler: String,
    pub stdlib: String,
    pub rust: String,
    /// identity (`name@version`) to digest
    pub packages: BTreeMap<String, String>,
}

/// Hash every included UTF-8 path and its length-framed contents (LR 4.1).
pub fn dir_digest(dir: &Path) -> Result<String, crate::project::ManifestError> {
    let mut files: Vec<_> = package_files(dir)?.into_iter().map(|path| {
        let rel = path.strip_prefix(dir).unwrap().components().map(|part| part.as_os_str().to_str().unwrap()).collect::<Vec<_>>().join("/");
        (rel, path)
    }).collect();
    files.sort();
    let mut h = Sha256::new();
    for (rel, path) in files {
        let mut bytes = Vec::new();
        let read = crate::project::open_regular(&path).and_then(|mut f| std::io::Read::read_to_end(&mut f, &mut bytes));
        read.map_err(|_| crate::project::ManifestError(format!("{}/project.yaml: cannot read package entry", shown(&dir))))?;
        h.update(rel.as_bytes());
        h.update(&[0]);
        h.update(&(bytes.len() as u64).to_be_bytes());
        h.update(&bytes);
    }
    Ok(h.finish())
}

/// The compiler's digest: the running executable, or, for the daemon, `fortisc` beside it.
pub fn compiler_digest() -> String {
    // the daemon (`fortisd`) answers as the compiler it is built with, `fortisc` beside it, so that its records and
    // the batch check's name one compiler (SP-12b apparatus review 1)
    let exe = std::env::current_exe().ok().map(|p| if p.file_name().is_some_and(|n| n == "fortisd") { p.with_file_name("fortisc") } else { p });
    // the executable's SHA-256, kept by its build ID and length (D-2260): hashing 35 MB took 0.16 s of every build
    let digest = exe.map_or_else(|| sha256(b""), |p| crate::toolchain::executable_digest(&p));
    format!("fortisc {} sha256:{}", env!("CARGO_PKG_VERSION"), digest)
}

/// The compatibility set this toolchain's standard library belongs to (`library/fortis/compatibility.yaml`'s `set`):
/// its standard-library pin names it, `fortis 1.0 sha256:…`.
pub const STDLIB_SET: &str = "1.0";

/// The compatibility set a standard-library pin names (`fortis 1.0 sha256:…` names `1.0`), when it is written so.
pub fn pinned_set(stdlib: &str) -> Option<&str> {
    let rest = stdlib.strip_prefix("fortis ")?;
    let (set, digest) = rest.split_once(' ')?;
    (digest.starts_with("sha256:") && !set.is_empty()).then_some(set)
}

/// Whether a lockfile's standard-library pin names a compatibility set of this toolchain's major version (all of 1.x
/// is one: X-1326). A pin that names none is not of this set.
pub fn same_compatibility_set(stdlib: &str) -> bool {
    let major = |set: &str| set.split('.').next().filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit())).map(str::to_string);
    pinned_set(stdlib).and_then(major).is_some_and(|m| Some(m) == major(STDLIB_SET))
}

static STRICT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process is a release build (`fortisc build`): the compiler and standard-library pins stay errors within a
/// compatibility set, as `lock --check` holds them (X-1326).
pub fn verify_toolchain_strictly() {
    STRICT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The standard library's digest: the library sources and the native runtime crates.
pub fn stdlib_digest() -> String {
    let root = crate::library::repo_root();
    let mut h = Sha256::new();
    for d in ["library/fortis", "reference/library", "compiler/crates/fortis-native/src", "compiler/crates/fortis-runtime/src"] {
        h.update(d.as_bytes());
        h.update(dir_digest(&root.join(d)).unwrap_or_default().as_bytes());
    }
    format!("fortis {STDLIB_SET} sha256:{}", h.finish())
}

/// The Rust toolchain's digest: `rustc -vV`, or `none` when no toolchain is installed. It is the Rust that a build runs, not
/// the one that a `rust-toolchain.toml` in the project names: `fortis build` never reads that file (D-2430).
pub fn rust_digest() -> String {
    match crate::toolchain::rust_tool("rustc", &crate::toolchain::rust_folder()).arg("-vV").output() {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            let release = text.lines().find_map(|l| l.strip_prefix("release: ")).unwrap_or("?").to_string();
            format!("rustc {release} sha256:{}", sha256(text.as_bytes()))
        }
        _ => "none".into(),
    }
}

pub const MAX_LOCK_BYTES: usize = 8 << 20;
pub const MAX_LOCK_LINES: usize = 100_000;

/// What a verification compares (DEL-42, DEL-43): the packages only; also the compiler and the standard library,
/// whose digests are computed in this process (what `check`, `run` and `test` verify, PROG-FND-02, where a differing
/// toolchain digest within the compatibility set warns: X-1326); or also the Rust toolchain, which runs `rustc -vV`
/// (what `build` and `lock --check` verify, every toolchain digest an error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pins {
    Packages,
    InProcess,
    All,
}

impl Lock {
    /// The lockfile of a package resolved from its manifests: every package it reaches, by identity.
    pub fn compute(root_dir: &Path, search: &Path) -> Result<(Lock, Vec<Record>), String> {
        let (graph, records) = crate::resolve::load_graph(root_dir, search).map_err(|e| e.0)?;
        let root = &graph[0].1;
        let mut packages = BTreeMap::new();
        let dependencies: std::collections::BTreeSet<_> = graph.iter().flat_map(|(_, p)| p.dependencies.iter().filter(|(dep, _)| !crate::compat::is_standard(dep)).map(|(dep, ver)| format!("{dep}@{ver}"))).collect();
        for (_, p) in &graph {
            if dependencies.contains(&p.identity()) { packages.insert(p.identity(), dir_digest(&p.dir).map_err(|e| e.0)?); }
        }
        Ok((Lock { root: root.identity(), compiler: compiler_digest(), stdlib: stdlib_digest(), rust: rust_digest(), packages }, records))
    }

    pub fn render(&self) -> String {
        let mut s = format!("schema: {SCHEMA}\nroot: {}\ncompiler: {}\nstdlib: {}\nrust: {}\npackages:\n", self.root, self.compiler, self.stdlib, self.rust);
        for (id, d) in &self.packages {
            s.push_str(&format!("  {id}: sha256:{d}\n"));
        }
        s
    }

    /// The lockfile's text read (DEL-42): an error names its line, `line N: …` (`load_records` puts the record there).
    /// What a line, a blank and a character are is fortis-syntax's one table (X-1298): a control character is refused
    /// at its line, and so is a key or a package written twice, never read first-wins or last-wins, as
    /// conformance/tools/package_lock.py's `Lock.parse` reads it.
    pub fn parse(text: &str) -> Result<Lock, String> {
        // the lockfile quotas (PROG-SEC-01)
        let lines = characters::lines(text);
        if text.len() > MAX_LOCK_BYTES || lines.len() > MAX_LOCK_LINES {
            return Err(format!("E-LIM-004: a lockfile of {} bytes and {} lines exceeds the budget of {MAX_LOCK_BYTES} bytes and {MAX_LOCK_LINES} lines", text.len(), lines.len()));
        }
        if let Some((line, column, c)) = characters::first_refused(text) {
            return Err(format!("line {line}: {}; a lockfile holds none", characters::refused_message(column, c)));
        }
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        let mut packages = BTreeMap::new();
        let mut in_packages = false;
        let mut sections = false;
        for (n, line) in lines.iter().enumerate() {
            if characters::trim(line).is_empty() || characters::trim_start(line).starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("  ") {
                if !in_packages {
                    return Err(format!("line {}: an indented line outside `packages:`", n + 1));
                }
                let (id, d) = rest.split_once(':').ok_or(format!("line {}: expected `name@version: sha256:digest`", n + 1))?;
                let d = characters::trim(d).strip_prefix("sha256:").ok_or(format!("line {}: a package digest is `sha256:…`", n + 1))?;
                let id = characters::trim(id).to_string();
                if packages.contains_key(&id) {
                    return Err(format!("line {}: package `{id}` is pinned twice; a lockfile pins each package once", n + 1));
                }
                packages.insert(id, d.to_string());
                continue;
            }
            let (k, v) = line.split_once(':').ok_or(format!("line {}: expected `key: value`", n + 1))?;
            let k = characters::trim(k);
            in_packages = k == "packages";
            if fields.contains_key(k) || (in_packages && sections) {
                return Err(format!("line {}: duplicate key `{k}`; a lockfile names each key once", n + 1));
            }
            if in_packages {
                sections = true;
            } else {
                fields.insert(k.to_string(), characters::trim(v).to_string());
            }
        }
        if fields.get("schema").map(String::as_str) != Some(SCHEMA) {
            return Err(format!("not a {SCHEMA} lockfile"));
        }
        let get = |k: &str| fields.get(k).cloned().ok_or(format!("the lockfile has no `{k}`"));
        Ok(Lock { root: get("root")?, compiler: get("compiler")?, stdlib: get("stdlib")?, rust: get("rust")?, packages })
    }

    /// The divergences of this lockfile from the manifests, the packages found and the toolchain, as records.
    /// `toolchain` compares the compiler, standard library and Rust digests too (a check run by a different
    /// compiler build is a divergence; a lockfile written for a fixture may leave them out).
    pub fn verify(&self, root_dir: &Path, search: &Path, pins: Pins) -> Vec<Record> {
        let file = crate::resolve::rel(&root_dir.join(FILE));
        let mut out = Vec::new();
        let diverge = |what: &str, lock: &str, found: &str, out: &mut Vec<Record>| {
            out.push(Record::new("E-NAM-020", characters::visible(&format!("the lockfile disagrees with the manifests: {what} is {found}, the lockfile pins {lock}")), "PROG-ARC-04", &file, 1, 1, nf(what, vec![lock.to_string(), found.to_string()])));
        };
        let differ = |what: &str, lock: &str, found: &str, out: &mut Vec<Record>| {
            out.push(Record::new("E-NAM-021", characters::visible(&format!("the digest of {what} differs from the lockfile: found {found}, pinned {lock}")), "PROG-ARC-04", &file, 1, 1, nf(what, vec![lock.to_string(), found.to_string()])));
        };
        // within one compatibility set, a check, run or test warns at a toolchain the lockfile did not pin (X-1326)
        let warns = pins == Pins::InProcess && !STRICT.load(std::sync::atomic::Ordering::Relaxed) && same_compatibility_set(&self.stdlib);
        let (graph, records) = match crate::resolve::load_graph(root_dir, search) {
            Ok(g) => g,
            Err(e) => return vec![crate::resolve::manifest_record(&e, &crate::resolve::rel(&root_dir.join("project.yaml")))],
        };
        if !records.is_empty() { return records; }
        let root = &graph[0].1;
        if root.identity() != self.root {
            diverge("the root package", &self.root, &root.identity(), &mut out);
        }
        if pins != Pins::Packages {
            let mut toolchain = vec![("the compiler", &self.compiler, compiler_digest()), ("the standard library", &self.stdlib, stdlib_digest())];
            if pins == Pins::All {
                toolchain.push(("the Rust toolchain", &self.rust, rust_digest()));
            }
            for (what, lock, found) in toolchain {
                if *lock != found {
                    differ(what, lock, &found, &mut out);
                    if warns {
                        let r = out.last_mut().expect("the record just made");
                        r.severity = "warning";
                        r.message.push_str(&toolchain_warning());
                    }
                }
            }
        }
        // every dependency a reached manifest names is pinned at that version; the package found has the digest
        let mut reached: Vec<String> = Vec::new();
        for (_, p) in &graph {
            for (dep, ver) in &p.dependencies {
                if crate::compat::is_standard(dep) {
                    continue;
                }
                let id = format!("{dep}@{ver}");
                let Some(pinned) = self.packages.get(&id) else {
                    let other = self.packages.keys().find(|k| k.split('@').next() == Some(dep.as_str())).cloned().unwrap_or_else(|| "nothing".into());
                    diverge(&format!("dependency {dep} of {}", p.identity()), &other, &id, &mut out);
                    continue;
                };
                if reached.contains(&id) {
                    continue;
                }
                reached.push(id.clone());
                let d = &graph.iter().find(|(_, p)| p.identity() == id).unwrap().1.dir;
                let found = match dir_digest(d) {
                    Ok(digest) => digest,
                    Err(e) => return vec![crate::resolve::manifest_record(&e, &crate::resolve::rel(&d.join("project.yaml")))],
                };
                if found != *pinned {
                    differ(&format!("package {id}"), &format!("sha256:{pinned}"), &format!("sha256:{found}"), &mut out);
                }
            }
        }
        for id in self.packages.keys() {
            if !reached.contains(id) {
                diverge(&format!("package {id}"), id, "not a dependency of any manifest", &mut out);
            }
        }
        out
    }
}

/// What a toolchain pin's warning adds to its record's message (X-1326).
pub fn toolchain_warning() -> String {
    let major = STDLIB_SET.split('.').next().unwrap_or(STDLIB_SET);
    format!("; the lockfile pins compatibility set {major}.x, as this toolchain is, so this warns: `fortis lock --check` and a release build refuse it until `fortis lock` pins this toolchain")
}

/// Whether a lockfile's record is a pin: a digest that differs from the pinned one (`E-NAM-021`), or a resolution
/// the manifests do not give (`E-NAM-020`, the lockfile disagreeing with them). A pin verifies the build, not the text,
/// and stops no reading; a lockfile whose text cannot be read is no pin, and stops every reading (LR 4.2; X-1297,
/// D-2039). conformance/tools/package_lock.py's `is_pin` is this.
pub fn is_pin(r: &Record) -> bool {
    r.code == "E-NAM-021" || (r.code == "E-NAM-020" && r.message.starts_with("the lockfile disagrees"))
}

static TEXT_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process reads text, as `effects`, the analysis commands and `fmt` do: its package sets leave a lockfile's
/// pins out (`is_pin`), and keep every record of a lockfile that cannot be read (X-1297; D-2039).
pub fn read_text_only() {
    TEXT_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    static TEXT_ONLY_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this process reads text only (`read_text_only`), or this thread is inside `reading_text`.
pub fn text_only() -> bool {
    TEXT_ONLY.load(std::sync::atomic::Ordering::Relaxed) || TEXT_ONLY_HERE.with(|t| t.get())
}

/// Run `f` reading text, as `read_text_only` makes a whole process read it: for one answer of a server that also
/// checks, such as MCP's `explain`, whose effect rows a lockfile's pins must not stop (X-1297; D-2039, D-1980).
pub fn reading_text<T>(f: impl FnOnce() -> T) -> T {
    let before = TEXT_ONLY_HERE.with(|t| t.replace(true));
    let out = f();
    TEXT_ONLY_HERE.with(|t| t.set(before));
    out
}

/// A missing optional lock is allowed; an existing unreadable lock is a refusal.
pub fn load_records(root_dir: &Path, search: &Path, pins: Pins, required: bool) -> Vec<Record> {
    let path = root_dir.join(FILE);
    if required {
        match crate::resolve::load_graph(root_dir, search) {
            Ok((_, records)) if !records.is_empty() => return records,
            Err(error) => return vec![crate::resolve::manifest_record(&error, &crate::resolve::rel(&root_dir.join("project.yaml")))],
            _ => {},
        }
    }
    let source = std::fs::metadata(&path).and_then(|metadata| {
        if metadata.is_file() { std::fs::read_to_string(&path) }
        else { Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "lock is not a regular file")) }
    });
    let error = match source {
        Ok(text) => match Lock::parse(&text) {
            Ok(lock) => return lock.verify(root_dir, search, pins),
            Err(e) => e,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !required && std::fs::symlink_metadata(&path).is_err() => return vec![],
        Err(_) => "cannot read fortis.lock".into(),
    };
    let file = crate::resolve::rel(&path);
    if error.starts_with("E-LIM-004") {
        return vec![crate::resolve::limit_record("E-LIM-004", &error, &file)];
    }
    // a refusal of one line is at that line (X-1298)
    let line = error.strip_prefix("line ").and_then(|rest| rest.split_once(':')).and_then(|(n, _)| n.parse::<usize>().ok()).filter(|n| *n >= 1).unwrap_or(1);
    vec![Record::new("E-NAM-020", characters::visible(&format!("the lockfile cannot be read: {error}")), "PROG-ARC-04", &file, line, 1, nf(FILE, vec![]))]
}

fn nf(name: &str, cands: Vec<String>) -> Json {
    Json::obj([("name", Json::str(name)), ("candidates", Json::strs(cands))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_digest_frames_paths_lengths_and_ignores_outputs() {
        let dir = std::env::temp_dir().join(format!("fortis-digest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), b"hello").unwrap();
        for name in [FILE] { std::fs::write(dir.join(name), b"ignored").unwrap(); }
        for name in ["build", "target"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join("a"), b"ignored").unwrap();
        }
        let mut bytes = b"a\0".to_vec();
        bytes.extend_from_slice(&5u64.to_be_bytes());
        bytes.extend_from_slice(b"hello");
        assert_eq!(dir_digest(&dir).unwrap(), sha256(&bytes));
        std::fs::write(dir.join("a.d"), b"d").unwrap();
        std::fs::create_dir_all(dir.join("a-dir")).unwrap();
        std::fs::write(dir.join("a-dir/z"), b"z").unwrap();
        std::fs::write(dir.join("b.ft"), b"f").unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("b/x"), b"x").unwrap();
        for (name, data) in [("a-dir/z", b"z"), ("a.d", b"d"), ("b.ft", b"f"), ("b/x", b"x")] {
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(&1u64.to_be_bytes());
            bytes.extend_from_slice(data);
        }
        assert_eq!(dir_digest(&dir).unwrap(), sha256(&bytes));
        for name in ["src/build/value.ft", "src/target/value.ft", "src/.hidden/value.ft", "tests/.hidden.ft"] {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let before = dir_digest(&dir).unwrap();
            std::fs::write(&path, "one").unwrap();
            assert_ne!(before, dir_digest(&dir).unwrap());
            let before = dir_digest(&dir).unwrap();
            std::fs::write(path, "two").unwrap();
            assert_ne!(before, dir_digest(&dir).unwrap());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_standard_library_pin_names_its_compatibility_set() {
        // the v0.6.0 showcase's pin (X-1326): set 1.0, of this toolchain's major version
        let v06 = "fortis 1.0 sha256:d0d5c93477fc9047318199bf6ee41230bf7c400a87dac94868c0918e7e67a72d";
        assert_eq!(pinned_set(v06), Some("1.0"));
        for (pin, same) in [(v06, true), ("fortis 1.4 sha256:aa", true), ("fortis 1 sha256:aa", true), ("fortis 2.0 sha256:aa", false),
                            ("fortis 0.9 sha256:aa", false), ("fortis 10.0 sha256:aa", false), ("fortis 1.0", false), ("none", false),
                            ("fortis  sha256:aa", false), ("fortis x.0 sha256:aa", false), ("fortis 1.0 md5:aa", false), ("", false)] {
            assert_eq!(same_compatibility_set(pin), same, "{pin}");
        }
        assert!(same_compatibility_set(&stdlib_digest()));
        assert!(toolchain_warning().contains("compatibility set 1.x"));
    }

    #[test]
    fn renders_and_parses() {
        let mut packages = BTreeMap::new();
        packages.insert("a.b@1.0.0".to_string(), "00".repeat(32));
        let l = Lock { root: "app@0.1.0".into(), compiler: "fortisc 0.1.0 sha256:aa".into(), stdlib: "fortis 1.0 sha256:bb".into(), rust: "none".into(), packages };
        assert_eq!(Lock::parse(&l.render()).unwrap(), l);
        assert!(Lock::parse("schema: other\n").is_err());
    }
}
