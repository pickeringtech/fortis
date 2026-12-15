//! The toolchain executable's identity and its digest (D-2240, D-2260).
//!
//! - `build_identity` reads an ELF executable's GNU build ID (the hash its linker computes over its contents) and its
//!   length, from the file's program headers. A file that is no ELF executable, or has no build ID, has none.
//! - `executable_digest` is the SHA-256 of an executable's bytes, which a lockfile and `fortisc build`'s manifest name
//!   (`lock::compiler_digest`): hashing the 35 MB release fortisc took 0.16 s of every build. The digest is kept in
//!   `build/executable-digest/` under the toolchain root, keyed by the build ID and the length, written atomically
//!   (a temporary file renamed over the entry), and read only under its own key. `FORTIS_DIGEST_CACHE=off` reads and
//!   writes nothing; `=verify` hashes the bytes and fails when a kept digest differs. An executable with no build ID
//!   is hashed every time, as before.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The environment variable that turns the digest cache off (`off`) or makes every run check it (`verify`).
pub const DIGEST_ENV: &str = "FORTIS_DIGEST_CACHE";

const DIGEST_FORMAT: &str = "fortis.executable-digest/v1";

/// The GNU build ID (hex) and the length of the ELF64 little-endian executable at `path`.
pub fn build_identity(path: &Path) -> Option<(String, u64)> {
    let mut f = std::fs::File::open(path).ok()?;
    identity_of(&mut f)
}

/// `build_identity` of an open file, read from its program headers' notes; the file is left at an unspecified
/// position.
pub fn identity_of(f: &mut std::fs::File) -> Option<(String, u64)> {
    let len = f.metadata().ok()?.len();
    let mut head = [0u8; 64];
    f.seek(SeekFrom::Start(0)).ok()?;
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"\x7fELF" || head[4] != 2 || head[5] != 1 {
        return None;
    }
    let u16_ = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as u64;
    let u32_ = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as u64;
    let u64_ = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let (phoff, phentsize, phnum) = (u64_(&head, 0x20), u16_(&head, 0x36), u16_(&head, 0x38));
    if phentsize < 56 || phnum == 0 || phnum > 4096 {
        return None;
    }
    let mut table = vec![0u8; (phentsize * phnum) as usize];
    f.seek(SeekFrom::Start(phoff)).ok()?;
    f.read_exact(&mut table).ok()?;
    for i in 0..phnum as usize {
        let ph = &table[i * phentsize as usize..];
        if u32_(ph, 0) != 4 {
            continue; // PT_NOTE
        }
        let (offset, size) = (u64_(ph, 0x08), u64_(ph, 0x20));
        if size > 1 << 20 {
            continue;
        }
        let mut notes = vec![0u8; size as usize];
        f.seek(SeekFrom::Start(offset)).ok()?;
        f.read_exact(&mut notes).ok()?;
        let mut at = 0usize;
        while at + 12 <= notes.len() {
            let (namesz, descsz, kind) = (u32_(&notes, at) as usize, u32_(&notes, at + 4) as usize, u32_(&notes, at + 8));
            let name_at = at + 12;
            let desc_at = name_at + namesz.div_ceil(4) * 4;
            let end = desc_at + descsz.div_ceil(4) * 4;
            if desc_at + descsz > notes.len() {
                break;
            }
            // NT_GNU_BUILD_ID, owner "GNU"
            if kind == 3 && &notes[name_at..name_at + namesz] == b"GNU\0" && descsz >= 8 {
                let id: String = notes[desc_at..desc_at + descsz].iter().map(|b| format!("{b:02x}")).collect();
                return Some((id, len));
            }
            at = end;
        }
    }
    None
}

/// One of Rust's tools (`rustc`, `cargo`), started in `folder`, which is the toolchain's root or a folder it made below that:
/// never the project's, nor the one the command runs in (D-2430). Rust's tools obey files that they find in their working
/// directory and above it. rustup runs the compiler that a `rust-toolchain.toml` there names, which can be a program of the
/// project's own, and Cargo takes a compiler, a wrapper and a linker from `.cargo/config.toml`. Every start of one goes through
/// here (tests/python/native_build/test_hostile_project.py).
pub fn rust_tool(program: impl AsRef<std::ffi::OsStr>, folder: &Path) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    c.current_dir(folder);
    c
}

/// Where Rust is asked which one it is, so that the answer is the Rust that a build then runs: the toolchain's root. A fortisc
/// with no toolchain around it asks in its own folder.
pub fn rust_folder() -> PathBuf {
    let root = crate::library::repo_root();
    if root != Path::new(".") {
        return root;
    }
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    exe.unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
}

/// What a run does with the digest cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestMode {
    Use,
    Off,
    Verify,
}

impl DigestMode {
    pub fn from_env() -> DigestMode {
        match std::env::var(DIGEST_ENV).as_deref() {
            Ok("off") => DigestMode::Off,
            Ok("verify") => DigestMode::Verify,
            _ => DigestMode::Use,
        }
    }
}

/// The directory of the kept digests under a toolchain root.
pub fn digest_dir(root: &Path) -> PathBuf {
    root.join("build").join("executable-digest")
}

/// The hex SHA-256 of the file at `path` (of no bytes when it cannot be read), kept in the toolchain root's cache.
pub fn executable_digest(path: &Path) -> String {
    executable_digest_in(path, &digest_dir(&crate::library::repo_root()), DigestMode::from_env())
}

/// `executable_digest` with the cache in `dir` (the unit tests give their own).
pub fn executable_digest_in(path: &Path, dir: &Path, mode: DigestMode) -> String {
    let Ok(mut f) = std::fs::File::open(path) else { return crate::sha256::sha256(b"") };
    let identity = if mode == DigestMode::Off { None } else { identity_of(&mut f) };
    let entry = identity.as_ref().map(|(id, len)| (dir.join(format!("{id}-{len}")), format!("{DIGEST_FORMAT} {id} {len}")));
    if mode == DigestMode::Use {
        if let Some(kept) = entry.as_ref().and_then(|(p, head)| read_digest(p, head)) {
            return kept;
        }
    }
    // the bytes of the file whose identity was read, from the same open file
    let mut bytes = Vec::new();
    let fresh = match f.seek(SeekFrom::Start(0)).and_then(|_| f.read_to_end(&mut bytes)) {
        Ok(_) => crate::sha256::sha256(&bytes),
        Err(_) => return crate::sha256::sha256(b""),
    };
    if let Some((p, head)) = &entry {
        match read_digest(p, head) {
            Some(kept) if mode == DigestMode::Verify => {
                assert!(kept == fresh, "{DIGEST_ENV}=verify: the kept digest of {} ({kept}) differs from its bytes' ({fresh})", fortis_diag::paths::shown(path));
            }
            Some(_) => {}
            None => write_digest(p, head, &fresh),
        }
    }
    fresh
}

fn read_digest(path: &Path, head: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let (first, rest) = text.split_once('\n')?;
    let digest = rest.strip_suffix('\n')?;
    (first == head && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())).then(|| digest.to_string())
}

fn write_digest(path: &Path, head: &str, digest: &str) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = dir.join(format!(".{name}.{}.part", std::process::id()));
    if std::fs::write(&part, format!("{head}\n{digest}\n")).and_then(|_| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fortis-digest-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// D-2260: the kept digest of the running executable is its bytes' SHA-256, written once and read back; `verify`
    /// agrees, and `off` writes nothing.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_kept_digest_is_the_bytes_digest() {
        let exe = std::env::current_exe().unwrap();
        let want = crate::sha256::sha256(&std::fs::read(&exe).unwrap());
        let dir = scratch("kept");
        let Some((id, len)) = build_identity(&exe) else { return };
        assert_eq!(executable_digest_in(&exe, &dir, DigestMode::Use), want, "the run that keeps it");
        let entry = dir.join(format!("{id}-{len}"));
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), format!("{DIGEST_FORMAT} {id} {len}\n{want}\n"));
        assert_eq!(executable_digest_in(&exe, &dir, DigestMode::Use), want, "the run that reads it");
        assert_eq!(executable_digest_in(&exe, &dir, DigestMode::Verify), want);
        let off = scratch("off");
        assert_eq!(executable_digest_in(&exe, &off, DigestMode::Off), want);
        assert_eq!(std::fs::read_dir(&off).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&off);
    }

    /// D-2260: an entry is read only under its own header and as a whole digest; `verify` fails on a kept digest that
    /// differs, which `Use` would trust.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_wrong_or_broken_entry() {
        let exe = std::env::current_exe().unwrap();
        let Some((id, len)) = build_identity(&exe) else { return };
        let want = crate::sha256::sha256(&std::fs::read(&exe).unwrap());
        let dir = scratch("wrong");
        let entry = dir.join(format!("{id}-{len}"));
        let wrong = "0".repeat(64);
        std::fs::write(&entry, format!("{DIGEST_FORMAT} {id} {len}\n{wrong}\n")).unwrap();
        assert_eq!(executable_digest_in(&exe, &dir, DigestMode::Use), wrong);
        assert!(std::panic::catch_unwind(|| executable_digest_in(&exe, &dir, DigestMode::Verify)).is_err());
        for broken in [format!("{DIGEST_FORMAT} {id} {}\n{wrong}\n", len + 1), format!("{DIGEST_FORMAT} {id} {len}\n{}\n", &wrong[..10]), String::new()] {
            std::fs::write(&entry, broken).unwrap();
            assert_eq!(executable_digest_in(&exe, &dir, DigestMode::Use), want);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that is no ELF executable has no identity and is hashed each time, as is a missing file (no bytes).
    #[test]
    fn a_file_without_a_build_id_is_hashed() {
        let dir = scratch("plain");
        let plain = dir.join("plain.txt");
        std::fs::write(&plain, "not an executable").unwrap();
        assert_eq!(build_identity(&plain), None);
        let cache = dir.join("cache");
        assert_eq!(executable_digest_in(&plain, &cache, DigestMode::Use), crate::sha256::sha256(b"not an executable"));
        assert!(!cache.exists());
        assert_eq!(executable_digest_in(&dir.join("missing"), &cache, DigestMode::Use), crate::sha256::sha256(b""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
