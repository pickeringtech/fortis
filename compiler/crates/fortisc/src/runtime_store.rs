//! A store of prebuilt runtimes that isolated roots share, off unless a caller turns it on (D-2263).
//!
//! conformance/tools/migration_check.py builds each case before and after its migration in a root of its own, whose
//! `compiler` links the toolchain's; the first `fortisc build` in each root compiled the runtime crates again (twelve
//! roots in a full-tier run, about 40 CPU-s each, of the step's 660). With `FORTIS_RUNTIME_STORE` naming a directory,
//! a runtime built in such a root is kept there under the digest of every input of its build, and a root whose build
//! has the same inputs copies it into its own `build/native-runtime` instead of compiling it: the same files at the
//! same paths, so the program's rustc reads what it would have built.
//!
//! The store is used only where it cannot change what is built:
//! - the variable is set by the caller that wants it; build_check.py and determinism_check.py never set it;
//! - an isolated root: one whose `compiler`, and every package the runtime compiles, resolve outside it, so no source
//!   path lies under the remapped root (a clean clone holds its own compiler and never uses the store);
//! - the runtime without `http` or `data`: its graph holds no build script (PROG-CMP-06), so nothing in the build
//!   reads the environment beyond cargo and rustc, whose variables are inputs.
//!
//! `FORTIS_RUNTIME_STORE_VERIFY=1` builds the runtime as without the store and refuses the build when the kept runtime
//! differs from it in any file. A store that cannot be read or written is passed over: the runtime is built as
//! without it.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fortis_diag::paths::{canonical, shown};
use fortis_diag::Json;
use fortis_names::sha256::Sha256;

use crate::build::{Artifacts, Graph, RuntimeError};

pub const STORE_ENV: &str = "FORTIS_RUNTIME_STORE";
pub const VERIFY_ENV: &str = "FORTIS_RUNTIME_STORE_VERIFY";
const FORMAT: &str = "fortis.runtime-store/v1";
/// How long a build waits for another process building the same runtime before building it itself.
const LOCK_WAIT: Duration = Duration::from_secs(1800);

pub struct Store {
    dir: PathBuf,
    verify: bool,
}

impl Store {
    /// The store the environment names, for a runtime build that may use it (the module's three conditions).
    pub fn for_build(root: &Path, http: bool, data: bool) -> Option<Store> {
        let dir = PathBuf::from(std::env::var_os(STORE_ENV).filter(|v| !v.is_empty())?);
        let verify = std::env::var_os(VERIFY_ENV).is_some_and(|v| v == "1");
        (dir.is_absolute() && !http && !data && isolated(root)).then_some(Store { dir, verify })
    }

    /// The runtime `build` makes in `target`, or the kept one with the same inputs copied there.
    pub fn runtime(&self, root: &Path, graph: &Graph, target: &Path, build: impl FnOnce() -> Result<Artifacts, RuntimeError>) -> Result<Artifacts, RuntimeError> {
        let Some(text) = inputs(root, graph, target) else { return build() };
        let key = fortis_names::sha256::sha256(text.as_bytes());
        if std::fs::create_dir_all(&self.dir).is_err() {
            return build();
        }
        let _lock = lock(&self.dir.join(format!("{key}.lock")));
        let entry = self.dir.join(&key);
        if !self.verify {
            if let Some(kept) = restore(&entry, target) {
                return Ok(kept);
            }
        }
        let built = build()?;
        match read_entry(&entry) {
            Some(kept) if self.verify => same(&kept, &entry, &built, target).map_err(|why| RuntimeError::Tool(format!("{VERIFY_ENV}: the runtime kept in {} differs from a fresh build: {why}", shown(&entry))))?,
            Some(_) => {}
            None => {
                let _ = keep(&self.dir, &key, &text, &built, target);
            }
        }
        Ok(built)
    }
}

/// A root whose `compiler` resolves outside it.
fn isolated(root: &Path) -> bool {
    match (canonical(root), canonical(root.join("compiler"))) {
        (Ok(root), Ok(compiler)) => !compiler.starts_with(&root),
        _ => false,
    }
}

/// Everything a runtime build reads, as text whose digest names the kept runtime: the store's format, the host, the
/// target directory within the root, the remapping flags, the variables of cargo and rustc (the root written
/// `<root>` in all of them), both tools' versions and sysroot, the cargo configuration files cargo reads from the
/// root, and every file of the workspace manifest, its lockfile and each package the runtime compiles (path, length
/// and SHA-256). None when a file cannot be read or a package lies under the root.
pub fn inputs(root: &Path, graph: &Graph, target: &Path) -> Option<String> {
    let real_root = canonical(root).ok()?;
    let at_root = |s: &str| s.replace(&shown(root), "<root>").replace(&shown(&real_root), "<root>");
    let mut lines = vec![FORMAT.to_string(), format!("host {}", fortis_names::features::host_target())];
    lines.push(format!("target {}", shown(target.strip_prefix(root).ok()?)));
    lines.push(format!("flags {}", at_root(&crate::build::remap_flags(root).join(" "))));
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| (text(&k), text(&v)))
        .filter(|(k, _)| (k.starts_with("CARGO") || k.starts_with("RUST")) && k != "CARGO_TARGET_DIR")
        .collect();
    vars.sort();
    lines.extend(vars.iter().map(|(k, v)| format!("env {k}={}", at_root(v))));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    for (tool, args) in [(rustc.clone(), &["-vV"][..]), (rustc, &["--print", "sysroot"][..]), ("cargo".into(), &["-vV"][..])] {
        let o = fortis_names::toolchain::rust_tool(&tool, root).args(args).output().ok().filter(|o| o.status.success())?;
        lines.push(format!("tool {} {}: {}", text(&tool), args.join(" "), String::from_utf8_lossy(&o.stdout).trim_end().replace('\n', " | ")));
    }
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
    let configs = real_root.ancestors().map(|a| a.join(".cargo")).chain(home);
    for dir in configs {
        for name in ["config.toml", "config"] {
            let file = dir.join(name);
            if file.exists() {
                lines.push(file_line("config", &file, &at_root)?);
            }
        }
    }
    let workspace = canonical(&graph.workspace).ok()?;
    if workspace.starts_with(&real_root) {
        return None;
    }
    for name in ["Cargo.toml", "Cargo.lock"] {
        lines.push(file_line("file", &workspace.join(name), &at_root)?);
    }
    for package in &graph.packages {
        let package = canonical(package).ok()?;
        if package.starts_with(&real_root) {
            return None;
        }
        let mut files = Vec::new();
        walk(&package, &mut files).ok()?;
        files.sort();
        for file in files {
            lines.push(file_line("file", &file, &at_root)?);
        }
    }
    Some(lines.join("\n") + "\n")
}

fn file_line(kind: &str, file: &Path, at_root: &dyn Fn(&str) -> String) -> Option<String> {
    let (len, digest) = file_digest(file).ok()?;
    Some(format!("{kind} {} {len} {digest}", at_root(&shown(file))))
}

/// A variable's name or value, or a tool's name, as text: as it is when it is Unicode, else escaped (never lossily,
/// so that two values are never one input).
fn text(s: &std::ffi::OsStr) -> String {
    s.to_str().map(String::from).unwrap_or_else(|| format!("{s:?}"))
}

fn file_digest(file: &Path) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(file)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
    Ok((len, h.finish()))
}

/// Every file under `dir`, following links.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        if std::fs::metadata(&path)?.is_dir() {
            walk(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// An exclusive lock on `file`, held until the result is dropped; none if another process holds it past LOCK_WAIT.
fn lock(file: &Path) -> Option<std::fs::File> {
    let f = std::fs::File::options().create(true).truncate(false).write(true).open(file).ok()?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => return Some(f),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
}

/// A kept runtime: its files relative to the target directory, the rlib first, and its crates and build scripts.
#[derive(Debug, PartialEq)]
struct Entry {
    rlib: String,
    libraries: Vec<String>,
    crates: Vec<String>,
    scripts: Vec<String>,
}

fn read_entry(entry: &Path) -> Option<Entry> {
    let j = Json::parse(std::fs::read_to_string(entry.join("runtime.json")).ok()?.trim()).ok()?;
    let strs = |k: &str| -> Option<Vec<String>> { Some(j.get(k)?.as_arr()?.iter().filter_map(Json::as_str).map(String::from).collect()) };
    if j.get("format").and_then(Json::as_str) != Some(FORMAT) {
        return None;
    }
    Some(Entry { rlib: j.get("rlib")?.as_str()?.to_string(), libraries: strs("libraries")?, crates: strs("crates")?, scripts: strs("build_scripts")? })
}

/// A build's artifacts as an entry: every file relative to `target`; none when one lies outside it.
fn entry_of(built: &Artifacts, target: &Path) -> Option<Entry> {
    let rel = |p: &Path| p.strip_prefix(target).ok().and_then(|r| r.to_str()).map(|r| r.replace('\\', "/"));
    Some(Entry {
        rlib: rel(&built.rlib)?,
        libraries: built.libraries.iter().map(|l| rel(l)).collect::<Option<Vec<_>>>()?,
        crates: built.crates.iter().cloned().collect(),
        scripts: built.scripts.iter().cloned().collect(),
    })
}

/// The kept runtime copied into `target` (each file through a sibling temporary renamed over it) and installed for
/// rustc; none when there is no complete entry or a copy fails.
fn restore(entry: &Path, target: &Path) -> Option<Artifacts> {
    let kept = read_entry(entry)?;
    for rel in std::iter::once(&kept.rlib).chain(&kept.libraries) {
        copy_atomic(&entry.join("files").join(rel), &target.join(rel)).ok()?;
    }
    let artifacts = Artifacts {
        rlib: target.join(&kept.rlib),
        libraries: kept.libraries.iter().map(|l| target.join(l)).collect(),
        crates: kept.crates.into_iter().collect(),
        scripts: kept.scripts.into_iter().collect(),
    };
    crate::build::install_artifacts(target, &artifacts).ok()?;
    Some(artifacts)
}

fn copy_atomic(from: &Path, to: &Path) -> std::io::Result<()> {
    let parent = to.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(parent)?;
    let name = to.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.to_string_lossy();
    let part = parent.join(format!(".{name}.{}.store", std::process::id()));
    let done = std::fs::copy(from, &part).and_then(|_| std::fs::rename(&part, to));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Whether the kept runtime is the fresh build's: the same files, crates and build scripts, each file byte for byte.
fn same(kept: &Entry, entry: &Path, built: &Artifacts, target: &Path) -> Result<(), String> {
    let fresh = entry_of(built, target).ok_or("a library of the fresh build lies outside its target directory")?;
    let sorted = |e: &Entry| {
        let mut l = e.libraries.clone();
        l.sort();
        (e.rlib.clone(), l, e.crates.clone(), e.scripts.clone())
    };
    if sorted(kept) != sorted(&fresh) {
        return Err(format!("it holds {:?}, the build made {:?}", sorted(kept), sorted(&fresh)));
    }
    for rel in std::iter::once(&fresh.rlib).chain(&fresh.libraries) {
        let (a, b) = (std::fs::read(entry.join("files").join(rel)), std::fs::read(target.join(rel)));
        if !matches!((&a, &b), (Ok(a), Ok(b)) if a == b) {
            return Err(format!("{rel} differs"));
        }
    }
    Ok(())
}

/// The fresh build kept under `key`: written whole beside the store's entries, then renamed into place, so a reader
/// sees a complete entry or none; a writer that loses the race to another leaves the other's.
fn keep(store: &Path, key: &str, text: &str, built: &Artifacts, target: &Path) -> Result<(), String> {
    let kept = entry_of(built, target).ok_or("a library lies outside the target directory")?;
    let part = store.join(format!(".{key}.{}.part", std::process::id()));
    let _ = std::fs::remove_dir_all(&part);
    let written = (|| -> std::io::Result<()> {
        for rel in std::iter::once(&kept.rlib).chain(&kept.libraries) {
            let to = part.join("files").join(rel);
            std::fs::create_dir_all(to.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
            std::fs::copy(target.join(rel), &to)?;
        }
        std::fs::write(part.join("inputs.txt"), text)?;
        let record = Json::obj([
            ("format", Json::str(FORMAT)),
            ("rlib", Json::str(&kept.rlib)),
            ("libraries", Json::strs(kept.libraries.iter().cloned())),
            ("crates", Json::strs(kept.crates.iter().cloned())),
            ("build_scripts", Json::strs(kept.scripts.iter().cloned())),
        ]);
        std::fs::write(part.join("runtime.json"), record.to_line() + "\n")?;
        std::fs::rename(&part, store.join(key))
    })();
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    written.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fortis-runtime-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A root linking `compiler` to `toolchain`, as migration_check.py's install_tree makes one.
    fn isolated_root(base: &Path, name: &str, toolchain: &Path) -> PathBuf {
        let root = base.join(name);
        std::fs::create_dir_all(&root).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(toolchain, root.join("compiler")).unwrap();
        root
    }

    /// The artifacts a build in `target` makes: two libraries, contents set by `version`.
    fn build_in(target: &Path, version: &str, builds: &std::cell::Cell<u32>) -> Result<Artifacts, RuntimeError> {
        builds.set(builds.get() + 1);
        let deps = target.join("release").join("deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join("libfortis_native-1.rlib"), format!("native {version}")).unwrap();
        std::fs::write(deps.join("libfortis_runtime-2.rlib"), format!("runtime {version}")).unwrap();
        let built = Artifacts {
            rlib: deps.join("libfortis_native-1.rlib"),
            libraries: vec![deps.join("libfortis_runtime-2.rlib")],
            crates: BTreeSet::from(["fortis_native".to_string(), "fortis_runtime".to_string()]),
            scripts: BTreeSet::new(),
        };
        crate::build::install_artifacts(target, &built).map_err(RuntimeError::Tool)?;
        Ok(built)
    }

    #[cfg(unix)]
    #[test]
    fn isolated_roots_share_a_runtime_and_a_fresh_build_checks_it() {
        let base = scratch("share");
        let toolchain = base.join("toolchain");
        let package = toolchain.join("crates").join("fortis-native");
        std::fs::create_dir_all(package.join("src")).unwrap();
        std::fs::write(toolchain.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(toolchain.join("Cargo.lock"), "").unwrap();
        std::fs::write(package.join("src").join("lib.rs"), "pub fn f() {}\n").unwrap();
        let graph = Graph { workspace: toolchain.clone(), packages: vec![package.clone()] };
        let (one, two) = (isolated_root(&base, "one", &toolchain), isolated_root(&base, "two-longer", &toolchain));
        assert!(isolated(&one) && isolated(&two));
        // a root holding its own compiler (a clean clone) never uses the store
        std::fs::create_dir_all(base.join("clone").join("compiler")).unwrap();
        assert!(!isolated(&base.join("clone")));
        // the roots' inputs are one text, whatever their paths; a changed source changes it
        let target = |r: &Path| r.join("build").join("native-runtime");
        let text = inputs(&one, &graph, &target(&one)).unwrap();
        assert_eq!(inputs(&two, &graph, &target(&two)).unwrap(), text);
        assert!(text.contains("lib.rs") && !text.contains(&one.display().to_string()));
        let store = Store { dir: base.join("store"), verify: false };
        let builds = std::cell::Cell::new(0);
        let a = store.runtime(&one, &graph, &target(&one), || build_in(&target(&one), "v1", &builds)).unwrap();
        let b = store.runtime(&two, &graph, &target(&two), || build_in(&target(&two), "v1", &builds)).unwrap();
        assert_eq!(builds.get(), 1, "the second root copies the kept runtime");
        assert_eq!(b.paths(&target(&two)).0, target(&two).join("release/fortis-native/libfortis_native.rlib"));
        assert_eq!(std::fs::read(&b.rlib).unwrap(), std::fs::read(&a.rlib).unwrap());
        assert_eq!(std::fs::read(target(&two).join("release/fortis-deps/libfortis_runtime-2.rlib")).unwrap(), b"runtime v1");
        assert_eq!(std::fs::read_to_string(target(&two).join("release/fortis-runtime.json")).unwrap().replace(&two.display().to_string(), "R"),
                   std::fs::read_to_string(target(&one).join("release/fortis-runtime.json")).unwrap().replace(&one.display().to_string(), "R"));
        // verification builds again and agrees; a build that differs from the kept runtime is refused
        let verify = Store { dir: base.join("store"), verify: true };
        assert!(verify.runtime(&two, &graph, &target(&two), || build_in(&target(&two), "v1", &builds)).is_ok());
        assert_eq!(builds.get(), 2);
        let refused = verify.runtime(&two, &graph, &target(&two), || build_in(&target(&two), "v2", &builds));
        assert!(matches!(refused, Err(RuntimeError::Tool(ref why)) if why.contains("libfortis_native-1.rlib differs")));
        // a changed source is another runtime: built, and kept beside the first
        std::fs::write(package.join("src").join("lib.rs"), "pub fn g() {}\n").unwrap();
        assert_ne!(inputs(&two, &graph, &target(&two)).unwrap(), text);
        store.runtime(&two, &graph, &target(&two), || build_in(&target(&two), "v3", &builds)).unwrap();
        assert_eq!(builds.get(), 4);
        let entries = std::fs::read_dir(base.join("store")).unwrap().flatten().filter(|e| e.path().is_dir()).count();
        assert_eq!(entries, 2);
        // a broken entry is passed over: the runtime is built
        let key = fortis_names::sha256::sha256(inputs(&one, &graph, &target(&one)).unwrap().as_bytes());
        std::fs::remove_file(base.join("store").join(&key).join("files/release/deps/libfortis_runtime-2.rlib")).unwrap();
        store.runtime(&one, &graph, &target(&one), || build_in(&target(&one), "v3", &builds)).unwrap();
        assert_eq!(builds.get(), 5);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn roots_that_build_at_once_build_once() {
        let base = scratch("race");
        let toolchain = base.join("toolchain");
        std::fs::create_dir_all(toolchain.join("p")).unwrap();
        std::fs::write(toolchain.join("Cargo.toml"), "").unwrap();
        std::fs::write(toolchain.join("Cargo.lock"), "").unwrap();
        let graph = Graph { workspace: toolchain.clone(), packages: vec![toolchain.join("p")] };
        let builds = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|s| {
            for i in 0..6 {
                let (base, toolchain, graph, builds) = (&base, &toolchain, &graph, &builds);
                s.spawn(move || {
                    let root = isolated_root(base, &format!("r{i}"), toolchain);
                    let target = root.join("build").join("native-runtime");
                    let store = Store { dir: base.join("store"), verify: false };
                    let cell = std::cell::Cell::new(0);
                    let a = store.runtime(&root, graph, &target, || {
                        builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(200));
                        build_in(&target, "v1", &cell)
                    }).unwrap();
                    assert_eq!(std::fs::read(a.rlib).unwrap(), b"native v1");
                });
            }
        });
        // the lock is the file handle's, so threads exclude each other as processes do: one builds, five copy, and the
        // store holds one complete entry and nothing partial
        assert_eq!(builds.load(std::sync::atomic::Ordering::SeqCst), 1);
        let names: Vec<String> = std::fs::read_dir(base.join("store")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.ends_with(".part")).count(), 0, "{names:?}");
        assert_eq!(names.iter().filter(|n| !n.ends_with(".lock")).count(), 1, "{names:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
