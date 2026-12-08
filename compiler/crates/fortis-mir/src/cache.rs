//! The core library's typed IR, kept between runs (D-2240). Building it checks and builds every module of the core
//! library, about 0.4 s of CPU that every `fortisc run`, `vm`, `native`, `build`, `test` and `validate` paid before it
//! read its own program. The IR depends only on the library's sources and the toolchain that builds it, so a run
//! keeps it in `build/library-mir/` under the toolchain root and the next run of the same toolchain over the same
//! library reads it back.
//!
//! - **Keyed by every input.** The key is the SHA-256 of the toolchain's identity (the GNU build ID the linker computes
//!   from the executable's contents, and the executable's length) and of every file under `library/` and
//!   `reference/library/`, the only files the library's check and build read (its modules, the kits' signatures,
//!   the compatibility set and the effect tables). A toolchain with no build ID (a host other than Linux, or a linker
//!   told to write none) keeps nothing and builds the IR as before.
//! - **Written atomically.** A run writes a temporary file in the same directory and renames it over the entry, so a
//!   reader sees a whole entry or none, whatever runs at once.
//! - **Checked.** The entry's first line names its key, and an entry that does not parse back is built fresh. The
//!   unit tests check that the IR read back equals a fresh build over the whole library, and
//!   `FORTIS_LIBRARY_CACHE=verify` builds the IR fresh on every run and fails if an entry differs from it.
//!   `FORTIS_LIBRARY_CACHE=off` reads and writes nothing.
//! - **Never for a fault.** A run with `FORTIS_FAULT` set (the typer's fault injection) builds the IR fresh, so an
//!   injected fault fires as it did. The test-only edition's switch (`FORTIS_TEST_EDITION`, which a debug toolchain
//!   reads) is part of the key.
//!
//! The clean clones of conformance/tools/build_check.py start with no `build/` directory, so they never read an
//! entry written outside them.

use std::path::{Path, PathBuf};

use crate::build::LibIndex;
use crate::model::Program;

/// The environment variable that turns the cache off (`off`) or makes every run check it (`verify`).
pub const ENV: &str = "FORTIS_LIBRARY_CACHE";

/// The entry format; a change to the JSON form of the IR changes the toolchain, and so the key, as well.
pub const FORMAT: &str = "fortis.library-mir/v1";

/// How many entries the directory keeps: one per toolchain (release, debug) and library state in use at once.
pub const KEEP: usize = 8;

/// What a run does with the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Use,
    Off,
    Verify,
}

impl Mode {
    pub fn from_env() -> Mode {
        // a fault injected into the typer fires in a fresh build
        if std::env::var_os("FORTIS_FAULT").is_some() {
            return Mode::Off;
        }
        match std::env::var(ENV).as_deref() {
            Ok("off") => Mode::Off,
            Ok("verify") => Mode::Verify,
            _ => Mode::Use,
        }
    }
}

/// The library's index and its typed IR, as `LibIndex::load` and `library_program` give them, read from the cache
/// when it holds them for this toolchain and this library.
pub fn library(root: &Path) -> (LibIndex, Program) {
    library_with(root, Mode::from_env())
}

pub fn library_with(root: &Path, mode: Mode) -> (LibIndex, Program) {
    library_in(root, &dir(root), mode)
}

/// `library_with`, keeping the entries in `cache` (the unit tests give their own directory).
pub fn library_in(root: &Path, cache: &Path, mode: Mode) -> (LibIndex, Program) {
    let lib = LibIndex::load(root);
    let key = match mode {
        Mode::Off => None,
        _ => key(root),
    };
    let Some(key) = key else {
        let core = crate::library_program(root, &lib);
        return (lib, core);
    };
    let entry = cache.join(format!("{key}.json"));
    let cached = read_entry(&entry, &key);
    match (mode, cached) {
        (Mode::Use, Some(core)) => (lib, core),
        (_, cached) => {
            let core = crate::library_program(root, &lib);
            if let Some(c) = &cached {
                assert!(*c == core, "{ENV}=verify: the cached typed IR of the core library ({}) differs from a fresh build", fortis_diag::paths::shown(&entry));
            } else {
                write_entry(&entry, &key, &core);
            }
            (lib, core)
        }
    }
}

/// The directory of the entries under a toolchain root.
pub fn dir(root: &Path) -> PathBuf {
    root.join("build").join("library-mir")
}

/// The key of this toolchain and this library, or None when the toolchain has no identity to key by.
pub fn key(root: &Path) -> Option<String> {
    let toolchain = toolchain_identity()?;
    let mut h = fortis_names::sha256::Sha256::new();
    h.update(FORMAT.as_bytes());
    h.update(b"\0");
    h.update(toolchain.as_bytes());
    h.update(b"\0");
    // the test-only edition's switch, which a debug toolchain reads from the environment (X-1328)
    if let Some(edition) = std::env::var_os(fortis_names::edition::ENV) {
        h.update(b"test-edition\0");
        h.update(edition.as_encoded_bytes());
        h.update(b"\0");
    }
    for d in ["library", "reference/library"] {
        for (rel, bytes) in files(&root.join(d), d) {
            h.update(rel.as_bytes());
            h.update(b"\0");
            h.update((bytes.len() as u64).to_le_bytes().as_slice());
            h.update(&bytes);
        }
    }
    Some(h.finish())
}

/// Every file under `dir`, recursively, with its path relative to the root (`/`-separated) and its bytes, sorted by
/// that path.
fn files(dir: &Path, shown: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![(dir.to_path_buf(), shown.to_string())];
    while let Some((d, at)) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let rel = format!("{at}/{name}");
            match std::fs::metadata(&path) {
                Ok(m) if m.is_dir() => todo.push((path, rel)),
                Ok(m) if m.is_file() => out.push((rel, std::fs::read(&path).unwrap_or_default())),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// The toolchain's identity: its GNU build ID and its length, read from the running executable (Linux), as
/// fortis_names::toolchain reads them.
pub fn toolchain_identity() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let (id, len) = fortis_names::toolchain::build_identity(Path::new("/proc/self/exe"))?;
        return Some(format!("gnu-build-id:{id} bytes:{len}"));
    }
    #[allow(unreachable_code)]
    None
}

/// The entry at `path` when it is whole and names `key`.
pub fn read_entry(path: &Path, key: &str) -> Option<Program> {
    let text = std::fs::read_to_string(path).ok()?;
    let (head, body) = text.split_once('\n')?;
    if head != format!("{FORMAT} {key}") {
        return None;
    }
    on_library_stack(|| crate::json::parse_program(body).ok()).flatten()
}

/// Run `f` on a thread with the library builder's stack: the IR nests as deeply as the library's deepest expression,
/// and so do its JSON form's writer and reader.
fn on_library_stack<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|s| std::thread::Builder::new().name("fortis-mir-library-cache".into()).stack_size(crate::LIBRARY_STACK).spawn_scoped(s, f).ok()?.join().ok())
}

/// Write the entry atomically, and keep the newest `KEEP` entries. A failure to write leaves no entry: the next run
/// builds the IR fresh.
pub fn write_entry(path: &Path, key: &str, core: &Program) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // the IR must read back as it is, or no entry is written (the unit tests check this over the whole library)
    let Some(Some(text)) = on_library_stack(|| {
        let body = crate::json::program(core).to_line();
        (crate::json::parse_program(&body).ok().as_ref() == Some(core)).then(|| format!("{FORMAT} {key}\n{body}\n"))
    }) else {
        return;
    };
    let part = dir.join(format!(".{key}.{}.part", std::process::id()));
    if std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
        return;
    }
    prune(dir);
}

/// Keep the newest `KEEP` entries of the directory (by modification time).
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json") && !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    entries.sort();
    entries.reverse();
    for (_, p) in entries.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(p);
    }
}
