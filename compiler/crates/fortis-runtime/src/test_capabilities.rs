//! Test resources and file-system confinement shared by the VM and native runtime (X-817, D-856), and the opens that
//! follow no symbolic link, so a link another process swaps in during an operation cannot take it outside its root
//! (D-1305, X-1238).
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::hash::BuildHasher;

/// Negative durations do not move time backwards; overflow remains a defect at the adapter boundary.
pub fn advance_clock(now: i64, duration: i64) -> Option<i64> { now.checked_add(duration.max(0)) }

/// Select one parent: a non-empty TMPDIR, otherwise the platform default. Never search for a writable fallback.
pub fn temporary_parent() -> PathBuf {
    if let Some(parent) = std::env::var_os("TMPDIR").filter(|s| !s.is_empty()) { return parent.into(); }
    #[cfg(unix)] { PathBuf::from("/tmp") }
    #[cfg(not(unix))] { std::env::temp_dir() }
}

/// A new directory that only its owner can enter (mode 0700 on POSIX), created exclusively under the selected
/// parent. RandomState supplies an unpredictable suffix independent of the language's seeded Random capability.
/// Occupied names are retried, never adopted. Shared by test folders and development roots (D-1297, D-1300).
/// Its path is canonical, as every confinement root is (`confined`).
pub fn private_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let random = std::collections::hash_map::RandomState::new();
    let made = private_dir_names(&temporary_parent(), prefix, (0..238_328u64).map(|i| format!("{:016x}", random.hash_one(i))))?;
    made.canonicalize().inspect_err(|_| { let _ = std::fs::remove_dir(&made); })
}

fn private_dir_names(parent: &Path, prefix: &str, names: impl IntoIterator<Item = String>) -> std::io::Result<PathBuf> {
    for suffix in names {
        let path = parent.join(format!("{prefix}-{suffix}"));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)] {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "private folder allocation exhausted"))
}

/// The root and whether this run owns it, which the run removes when it ends (D-1298). Invalid explicit roots are
/// never created (D-1301). The root is canonical: the directory `FORTIS_DEV_ROOT` names when the run starts, after its
/// links (X-1238).
pub fn development_root() -> (Option<PathBuf>, bool) {
    match std::env::var_os("FORTIS_DEV_ROOT").filter(|s| !s.is_empty()) {
        Some(root) => {
            let root = PathBuf::from(root).canonicalize().ok();
            (root.filter(|r| r.is_dir()), false)
        }
        None => match private_dir("fortis-dev") {
            Ok(root) => (Some(root), true),
            Err(_) => (None, false),
        },
    }
}

pub struct Folder(PathBuf);
impl Folder {
    pub fn new() -> std::io::Result<Self> { private_dir("fortis-test").map(Self) }
    pub fn path(&self) -> &Path { &self.0 }
}
impl Drop for Folder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// Resolve existing ancestors before opening or creating a path. A symlink must stay in the root. The root is fixed
/// when its file system is made (`development_root`, `private_dir`, a subtree's resolved path), so it is canonical; a
/// root that no longer resolves to itself, because a link was put in its own path, confines nothing (X-1238). The
/// result names the path only: open it with `open_read`, `open_write` or `make_dir`, which follow no link (D-1305).
///
/// The path is names below the root, on this host's path forms (D-2104): it has no root, drive or share of its own
/// (`/a`; on Windows also `\a`, `Z:a`, `Z:\a`, `\\server\share`, `\\.\pipe`), it is split at every separator the host
/// has (`/`, and `\` on Windows), and each name is a plain name, never one that a join would read as a volume.
pub fn confined(root: &Path, path: &str) -> Option<PathBuf> {
    let whole = Path::new(path);
    if whole.is_absolute() || whole.has_root() || matches!(whole.components().next(), Some(Component::Prefix(_))) { return None; }
    let mut parts = Vec::new();
    for part in path.split(std::path::is_separator) {
        match part {
            "" | "." => {},
            ".." => { parts.pop()?; },
            _ if !matches!(Path::new(part).components().collect::<Vec<_>>()[..], [Component::Normal(_)]) => return None,
            _ => parts.push(part),
        }
    }
    let canonical = root.canonicalize().ok()?;
    if canonical != root || !canonical.is_dir() { return None; }
    let root = canonical;
    let mut candidate = root.clone();
    for part in parts { candidate.push(part); }
    let mut tail = Vec::new();
    while std::fs::symlink_metadata(&candidate).is_err() {
        tail.push(candidate.file_name()?.to_owned());
        if !candidate.pop() { return None; }
    }
    let mut resolved = candidate.canonicalize().ok()?;
    if !resolved.starts_with(&root) { return None; }
    for part in tail.into_iter().rev() { resolved.push(part); }
    Some(resolved)
}

/// Why a confined open refused a path (D-1305).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The path leaves the root: `confined` refused it, or the open met a symbolic link where the resolved path had
    /// none, because another process put one there after the check (`fs.outside_root`).
    Outside,
    /// A missing path or parent, or an operating-system error (`fs.not_found`).
    NotFound,
    /// Something other than a regular file, where the operation reads one (`fs.not_a_file`).
    NotAFile,
    /// This host gives the standard library no way to open a path without following links: the operation is refused
    /// loudly, never risked (X-1239, D-1783).
    Unsupported,
}

/// The message of a backend's loud refusal for `Refusal::Unsupported` (X-1239).
/// `fortis test --env NAME` (LR 14; the owner's decision of 9 December, P-Q4; X-1407): the test command names, in
/// this variable, comma-separated, the variables every test's `Environment` reads from the process environment; a
/// test's `Environment` reads no other, and with the variable unset it reads none (X-817). The VM's runner and a native
/// test program both read it, so a test sees the same variables on each.
pub const TEST_ENV: &str = "FORTIS_TEST_ENV";

/// A name `--env` takes: ASCII letters, digits and `_`, not starting with a digit.
pub fn env_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty() && !b[0].is_ascii_digit() && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

fn test_names() -> Vec<String> {
    let mut names: Vec<String> = std::env::var(TEST_ENV).unwrap_or_default().split(',').filter(|n| env_name(n)).map(String::from).collect();
    names.sort();
    names.dedup();
    names
}

/// The value a test's `Environment.get(name)` reads: the process's, for a name the test command passed.
pub fn test_variable(name: &str) -> Option<String> {
    if !test_names().iter().any(|n| n == name) { return None }
    std::env::var(name).ok()
}

/// The variables a test's `Config.load` reads: those the test command passed that are set, in name order.
pub fn test_variables() -> Vec<(String, String)> {
    test_names().into_iter().filter_map(|n| std::env::var(&n).ok().map(|v| (n, v))).collect()
}

pub const UNSUPPORTED: &str = "the file system cannot open a path on this host without following symbolic links (D-1783)";

/// Whether this host can open a confined path at all; where it cannot, every file-system operation is refused loudly.
pub fn supported() -> bool { nofollow::Dir::root().is_ok() }

/// A regular file below the root, opened for reading without following any link (D-1305).
pub fn open_read(root: &Path, path: &str) -> Result<std::fs::File, Refusal> {
    let top = nofollow::Dir::root()?;
    read_resolved(top, &confined(root, path).ok_or(Refusal::Outside)?)
}

/// A file below the root, opened for writing, created or truncated, without following any link (D-1305).
pub fn open_write(root: &Path, path: &str) -> Result<std::fs::File, Refusal> {
    let top = nofollow::Dir::root()?;
    write_resolved(top, &confined(root, path).ok_or(Refusal::Outside)?)
}

/// The directory below the root, made with its missing parents without following any link (D-1305): the canonical
/// path a subtree is confined to.
pub fn make_dir(root: &Path, path: &str) -> Result<PathBuf, Refusal> {
    let top = nofollow::Dir::root()?;
    let resolved = confined(root, path).ok_or(Refusal::Outside)?;
    make_resolved(top, root, &resolved)?;
    Ok(resolved)
}

/// A file below the root that the SQLite adapter opens by its path, held open meanwhile (D-2106).
pub struct Held {
    file: nofollow::Held,
    _above: nofollow::Dir,
}

/// The file at a resolved path, reached as `open_read` reaches one, through no link, and held. When `create` and
/// nothing is there, it is made new, exclusively and as itself, so a link swapped into its path can never make a file
/// outside the root: SQLite, which opens by path, then only ever opens a file that already exists. Only a regular
/// file is held. On Windows the file and every directory above it stay held, unshared for deletion, while this
/// lives, so no other process can rename them or put a link in their place (D-2106).
pub fn hold(resolved: &Path, create: bool) -> Result<Held, Refusal> {
    let (above, name) = parent(nofollow::Dir::root()?, resolved)?;
    let file = nofollow::hold(&above, name.ok_or(Refusal::NotAFile)?, create)?;
    Ok(Held { file, _above: above })
}

impl Held {
    /// Whether the resolved path still reaches the held file, through no link, after another open of that path
    /// (SQLite's): a link put in its way during that open, and left there, is seen here before anything is written.
    /// A link put in and taken out again within that open is not (D-2107). On Windows, whose std has no stable file
    /// identity, the holds keep the path naming the held file, and the walk is checked again.
    pub fn still_at(&self, resolved: &Path) -> bool {
        let Ok(top) = nofollow::Dir::root() else { return false };
        let Ok((above, Some(name))) = parent(top, resolved) else { return false };
        nofollow::hold(&above, name, false).is_ok_and(|again| nofollow::same(&self.file, &again))
    }
}

/// A directory below the root, reached through no link and held, so that what is listed and read in it is in that
/// directory, whatever another process puts at its path meanwhile (D-1785): `Database.migrate`'s directory.
pub struct HeldDir(nofollow::Dir);

/// The directory at a resolved path, reached from its volume's root one name at a time, each a directory and none a
/// link, and held.
pub fn open_dir(resolved: &Path) -> Result<HeldDir, Refusal> {
    match parent(nofollow::Dir::root()?, resolved)? {
        (dir, Some(name)) => nofollow::enter(&dir, name).map(HeldDir),
        (dir, None) => Ok(HeldDir(dir)),
    }
}

impl HeldDir {
    /// The names in the held directory, listed through it.
    pub fn names(&self) -> Result<Vec<std::ffi::OsString>, Refusal> { nofollow::list(&self.0) }

    /// The directory `name` in the held one, held in its turn: a link there leaves the root (`files`, X-1366).
    pub fn enter(&self, name: &OsStr) -> Result<HeldDir, Refusal> { nofollow::enter(&self.0, name).map(HeldDir) }

    /// The regular file `name` in the held directory, opened for reading as `open_read` opens one: a link there leaves
    /// the root, anything else that is not a regular file is `NotAFile`.
    pub fn read(&self, name: &OsStr) -> Result<std::fs::File, Refusal> { nofollow::read(&self.0, name) }
}

/// The names below the root of a resolved path's volume (`/`, or a Windows prefix and its `\\`): the path is absolute
/// and canonical, so it holds no `.` or `..`; `nofollow::volume` opens the root itself.
fn names(resolved: &Path) -> Result<Vec<&OsStr>, Refusal> {
    resolved.components().filter(|c| !matches!(c, Component::RootDir | Component::Prefix(_))).map(|c| match c {
        Component::Normal(name) => Ok(name),
        _ => Err(Refusal::Outside),
    }).collect()
}

/// The directory holding a resolved path's last name, reached from `/` one name at a time, each a directory and
/// none a link, and that name. The open is therefore at the resolved path itself: a link swapped into it after
/// `confined` checked it is refused, never followed (D-1305).
fn parent(top: nofollow::Dir, resolved: &Path) -> Result<(nofollow::Dir, Option<&OsStr>), Refusal> {
    let names = names(resolved)?;
    let mut dir = nofollow::volume(top, resolved)?;
    let Some((last, above)) = names.split_last() else { return Ok((dir, None)) };
    for name in above { dir = nofollow::enter(&dir, name)?; }
    Ok((dir, Some(last)))
}

fn read_resolved(top: nofollow::Dir, resolved: &Path) -> Result<std::fs::File, Refusal> {
    match parent(top, resolved)? {
        (dir, Some(name)) => nofollow::read(&dir, name),
        (_, None) => Err(Refusal::NotAFile),
    }
}

fn write_resolved(top: nofollow::Dir, resolved: &Path) -> Result<std::fs::File, Refusal> {
    match parent(top, resolved)? {
        (dir, Some(name)) => nofollow::write(&dir, name),
        (_, None) => Err(Refusal::NotFound),
    }
}

/// A file opened for writing is used only when it is a regular file, and only then truncated: a pipe, a device, a
/// socket or a directory is refused as a write's `NotFound` (`fs.not_found`, an operating-system write error), and
/// keeps what it holds. The opens never block on what they find (D-2103). Windows's walk makes the same check itself.
#[cfg_attr(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")), allow(dead_code))]
fn written(file: std::fs::File) -> Result<std::fs::File, Refusal> {
    if !file.metadata().map_err(|_| Refusal::NotFound)?.file_type().is_file() { return Err(Refusal::NotFound); }
    file.set_len(0).map_err(|_| Refusal::NotFound)?;
    Ok(file)
}

/// The root is entered as any directory is; only the names below it are made.
fn make_resolved(top: nofollow::Dir, root: &Path, resolved: &Path) -> Result<(), Refusal> {
    let below = resolved.strip_prefix(root).map_err(|_| Refusal::Outside)?;
    let mut dir = nofollow::volume(top, root)?;
    for name in names(root)? { dir = nofollow::enter(&dir, name)?; }
    for part in below.components() {
        let Component::Normal(name) = part else { return Err(Refusal::Outside) };
        dir = nofollow::make(&dir, name)?;
    }
    Ok(())
}

/// Linux: a directory is held open (`O_PATH`), and each name below it is looked up in that handle through
/// `/proc/self/fd`, the standard library's only way to name a path relative to a handle (there is no `openat` in
/// std). `O_NOFOLLOW` refuses a link as the last name, and each step's handle is inspected before it is used.
#[cfg(all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64", target_arch = "powerpc64", target_arch = "s390x", target_arch = "loongarch64")))]
mod nofollow {
    use super::Refusal;
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::PathBuf;

    #[cfg(any(target_arch = "aarch64", target_arch = "arm", target_arch = "powerpc64"))]
    const O_NOFOLLOW: i32 = 0o100000;
    #[cfg(not(any(target_arch = "aarch64", target_arch = "arm", target_arch = "powerpc64")))]
    const O_NOFOLLOW: i32 = 0o400000;
    const O_PATH: i32 = 0o10000000;
    /// The same on every architecture above (asm-generic and powerpc agree on these two).
    const O_NONBLOCK: i32 = 0o4000;
    const O_NOCTTY: i32 = 0o400;
    const ELOOP: i32 = 40;

    /// A directory held open; nothing below it is looked up by its path.
    pub struct Dir(File);

    /// The one volume's root is `/`, which `Dir::root` holds already.
    pub fn volume(top: Dir, _: &std::path::Path) -> Result<Dir, Refusal> { Ok(top) }

    /// A handle that names the entry itself, a link included, and grants no read or write.
    fn handle(path: impl AsRef<std::path::Path>) -> std::io::Result<File> {
        OpenOptions::new().read(true).custom_flags(O_PATH | O_NOFOLLOW).open(path)
    }

    fn by_handle(file: &File) -> PathBuf { PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())) }

    fn below(dir: &Dir, name: &OsStr) -> PathBuf { by_handle(&dir.0).join(name) }

    impl Dir {
        /// `/`, held open; refused when `/proc/self/fd` does not name this process's own handles (no /proc).
        pub fn root() -> Result<Dir, Refusal> {
            let root = handle("/").map_err(|_| Refusal::Unsupported)?;
            let held = root.metadata().map_err(|_| Refusal::Unsupported)?;
            let named = std::fs::metadata(by_handle(&root)).map_err(|_| Refusal::Unsupported)?;
            if (held.dev(), held.ino()) != (named.dev(), named.ino()) { return Err(Refusal::Unsupported); }
            Ok(Dir(root))
        }
    }

    pub fn enter(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> {
        let held = handle(below(dir, name)).map_err(|_| Refusal::NotFound)?;
        let kind = held.metadata().map_err(|_| Refusal::NotFound)?.file_type();
        if kind.is_symlink() { Err(Refusal::Outside) } else if kind.is_dir() { Ok(Dir(held)) } else { Err(Refusal::NotFound) }
    }

    /// The entry is inspected through its own handle, then that same file is opened for reading through the handle,
    /// so no name is looked up twice and a pipe is never opened.
    pub fn read(dir: &Dir, name: &OsStr) -> Result<File, Refusal> {
        let held = handle(below(dir, name)).map_err(|_| Refusal::NotFound)?;
        let kind = held.metadata().map_err(|_| Refusal::NotFound)?.file_type();
        if kind.is_symlink() { return Err(Refusal::Outside); }
        if !kind.is_file() { return Err(Refusal::NotAFile); }
        File::open(by_handle(&held)).map_err(|_| Refusal::NotFound)
    }

    /// Made when missing; `O_NONBLOCK` keeps a pipe from blocking the open (D-2103) and `O_NOCTTY` a terminal from
    /// becoming the program's; `super::written` then refuses anything but a regular file and only then truncates it.
    pub fn write(dir: &Dir, name: &OsStr) -> Result<File, Refusal> {
        let file = OpenOptions::new().write(true).create(true).custom_flags(O_NOFOLLOW | O_NONBLOCK | O_NOCTTY).open(below(dir, name))
            .map_err(|e| if e.raw_os_error() == Some(ELOOP) { Refusal::Outside } else { Refusal::NotFound })?;
        super::written(file)
    }

    /// Listed through the held handle (`/proc/self/fd`), so it is that directory, wherever it is now.
    pub fn list(dir: &Dir) -> Result<Vec<std::ffi::OsString>, Refusal> {
        std::fs::read_dir(by_handle(&dir.0)).and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect()).map_err(|_| Refusal::NotFound)
    }

    /// An `O_PATH` handle: closing it drops none of the POSIX locks this process's SQLite connections hold on the
    /// file, as closing any other descriptor of it would.
    pub type Held = File;

    /// Made new when `create` and missing (`O_EXCL`, which never follows a link), then held by a handle that names
    /// the entry and grants nothing: a regular file only (D-2106).
    pub fn hold(dir: &Dir, name: &OsStr, create: bool) -> Result<File, Refusal> {
        if create {
            match OpenOptions::new().write(true).create_new(true).custom_flags(O_NOFOLLOW).open(below(dir, name)) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(Refusal::NotFound),
            }
        }
        let held = handle(below(dir, name)).map_err(|_| Refusal::NotFound)?;
        let kind = held.metadata().map_err(|_| Refusal::NotFound)?.file_type();
        if kind.is_symlink() { Err(Refusal::Outside) } else if kind.is_file() { Ok(held) } else { Err(Refusal::NotAFile) }
    }

    pub fn same(a: &File, b: &File) -> bool {
        matches!((a.metadata(), b.metadata()), (Ok(x), Ok(y)) if (x.dev(), x.ino()) == (y.dev(), y.ino()))
    }

    /// An entry already there is entered, which refuses a link; a missing one is made (`mkdir` never follows a link
    /// as its last name) and then entered.
    pub fn make(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> {
        if let Some(entered) = match enter(dir, name) { Err(Refusal::NotFound) => None, other => Some(other) } { return entered; }
        match std::fs::create_dir(below(dir, name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(Refusal::NotFound),
        }
        enter(dir, name)
    }
}

/// macOS: every open names the whole canonical path with `O_NOFOLLOW_ANY`, which refuses a link anywhere in it.
/// The standard library has no `mkdirat`, so `make` creates by path and then checks the same way: a link raced into
/// the path during that one call can leave an empty directory outside the root, which the subtree then refuses
/// (X-1239, D-1784).
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod nofollow {
    use super::Refusal;
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;

    const O_NONBLOCK: i32 = 0x4;
    const O_NOCTTY: i32 = 0x20000;
    const O_DIRECTORY: i32 = 0x0010_0000;
    /// Never with `O_NOFOLLOW`, whose refusal it includes: macOS 26 answers EINVAL to the two together (D-2273).
    const O_NOFOLLOW_ANY: i32 = 0x2000_0000;
    const ELOOP: i32 = 62;

    /// A directory named by its canonical path.
    pub struct Dir(PathBuf);

    /// The one volume's root is `/`, which `Dir::root` names already.
    pub fn volume(top: Dir, _: &std::path::Path) -> Result<Dir, Refusal> { Ok(top) }

    impl Dir {
        pub fn root() -> Result<Dir, Refusal> { Ok(Dir(PathBuf::from("/"))) }
    }

    fn refusal(e: std::io::Error) -> Refusal {
        if e.raw_os_error() == Some(ELOOP) { Refusal::Outside } else { Refusal::NotFound }
    }

    /// Nothing is opened yet: the last open checks every name on the way.
    pub fn enter(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> { Ok(Dir(dir.0.join(name))) }

    /// `O_NONBLOCK` keeps a pipe from blocking the open; it is then refused as not a regular file.
    pub fn read(dir: &Dir, name: &OsStr) -> Result<File, Refusal> {
        let file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK | O_NOCTTY | O_NOFOLLOW_ANY).open(dir.0.join(name)).map_err(refusal)?;
        if file.metadata().map_err(|_| Refusal::NotFound)?.is_file() { Ok(file) } else { Err(Refusal::NotAFile) }
    }

    /// As Linux's: made when missing, never blocked by a pipe, and truncated only once it is a regular file (D-2103).
    pub fn write(dir: &Dir, name: &OsStr) -> Result<File, Refusal> {
        let file = OpenOptions::new().write(true).create(true).custom_flags(O_NONBLOCK | O_NOCTTY | O_NOFOLLOW_ANY)
            .open(dir.0.join(name)).map_err(refusal)?;
        super::written(file)
    }

    /// The directory is checked with `O_NOFOLLOW_ANY` and then listed by its path; a link swapped in between makes
    /// the listing another directory's, whose files `read` then refuses (`O_NOFOLLOW_ANY`), so nothing outside is read.
    pub fn list(dir: &Dir) -> Result<Vec<std::ffi::OsString>, Refusal> {
        OpenOptions::new().read(true).custom_flags(O_DIRECTORY | O_NOFOLLOW_ANY).open(&dir.0).map_err(refusal)?;
        std::fs::read_dir(&dir.0).and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect()).map_err(|_| Refusal::NotFound)
    }

    /// The file's identity, (device, inode), read without opening it: closing a descriptor of the file would drop
    /// every POSIX lock this process's SQLite connections hold on it, and macOS has no `O_PATH`.
    pub struct Held(u64, u64);

    /// Made new when `create` and missing, then known by identity: the directory above is opened with
    /// `O_NOFOLLOW_ANY`, which refuses a link anywhere in its path, and the last name is read with lstat, which
    /// follows none. A regular file only (D-2106); a link swapped into the directories between the two is D-2107's.
    pub fn hold(dir: &Dir, name: &OsStr, create: bool) -> Result<Held, Refusal> {
        use std::os::unix::fs::MetadataExt;
        if create {
            match OpenOptions::new().write(true).create_new(true).custom_flags(O_NOFOLLOW_ANY).open(dir.0.join(name)) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(refusal(e)),
            }
        }
        OpenOptions::new().read(true).custom_flags(O_DIRECTORY | O_NOFOLLOW_ANY).open(&dir.0).map_err(refusal)?;
        let m = std::fs::symlink_metadata(dir.0.join(name)).map_err(|_| Refusal::NotFound)?;
        if m.file_type().is_symlink() { Err(Refusal::Outside) } else if m.is_file() { Ok(Held(m.dev(), m.ino())) } else { Err(Refusal::NotAFile) }
    }

    pub fn same(a: &Held, b: &Held) -> bool { (a.0, a.1) == (b.0, b.1) }

    pub fn make(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> {
        let path = dir.0.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(Refusal::NotFound),
        }
        OpenOptions::new().read(true).custom_flags(O_DIRECTORY | O_NOFOLLOW_ANY).open(&path).map_err(refusal)?;
        Ok(Dir(path))
    }
}

/// Every other host: the standard library cannot open a path there without following a link in it, so every confined
/// open is refused loudly (X-1239, D-1783).
#[cfg(not(any(
    all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64", target_arch = "powerpc64", target_arch = "s390x", target_arch = "loongarch64")),
    target_os = "macos",
    target_os = "ios",
    windows
)))]
mod nofollow {
    use super::Refusal;
    use std::ffi::OsStr;
    use std::fs::File;

    pub struct Dir;

    impl Dir {
        pub fn root() -> Result<Dir, Refusal> { Err(Refusal::Unsupported) }
    }

    pub fn volume(_: Dir, _: &std::path::Path) -> Result<Dir, Refusal> { Err(Refusal::Unsupported) }

    pub fn enter(_: &Dir, _: &OsStr) -> Result<Dir, Refusal> { Err(Refusal::Unsupported) }
    pub fn read(_: &Dir, _: &OsStr) -> Result<File, Refusal> { Err(Refusal::Unsupported) }
    pub fn write(_: &Dir, _: &OsStr) -> Result<File, Refusal> { Err(Refusal::Unsupported) }
    pub fn make(_: &Dir, _: &OsStr) -> Result<Dir, Refusal> { Err(Refusal::Unsupported) }
    pub type Held = File;
    pub fn list(_: &Dir) -> Result<Vec<std::ffi::OsString>, Refusal> { Err(Refusal::Unsupported) }
    pub fn hold(_: &Dir, _: &OsStr, _: bool) -> Result<File, Refusal> { Err(Refusal::Unsupported) }
    pub fn same(_: &File, _: &File) -> bool { false }
}

/// Windows (D-1783, X-1233). The standard library has no `openat` there either, so a path is walked by name from its
/// volume's root, and every directory on the way stays open until the operation ends. Each is opened as itself
/// (`FILE_FLAG_OPEN_REPARSE_POINT`, with `FILE_FLAG_BACKUP_SEMANTICS` so that a directory opens), for listing, and
/// shared without `FILE_SHARE_DELETE`, so while it is held no other process can rename it, remove it or put a link
/// in its place. A reparse point that names another entry (a name surrogate: a symbolic link, a junction, a mount
/// point) is refused as leaving the root; any other (a cloud placeholder, a deduplicated or compressed file) is the file
/// or directory it is (`judged`, D-2108). The last name is opened as itself too, never followed. NTFS gives a reparse point
/// only to an empty directory, so a held directory that holds the next held one cannot become a junction; the last
/// one can. After the last open every held directory is therefore checked again, through its handle and at its
/// path, and a file being written is truncated only after that: a junction made during the open is refused. What
/// the check cannot see is a junction made and removed again between the open and the check (D-1793): std has no
/// handle-relative open and no stable file identity (`MetadataExt::file_index` is unstable, rust-lang/rust#63010).
/// The walk is written over the calls it makes (`Host`), so it compiles, and is unit-tested against a model of a
/// volume, on every host; `nofollow` gives it Windows's calls.
pub mod windows_walk {
    use super::Refusal;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    pub const FILE_ATTRIBUTE_DEVICE: u32 = 0x40;
    pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    pub const FILE_SHARE_READ: u32 = 0x1;
    pub const FILE_SHARE_WRITE: u32 = 0x2;
    pub const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    pub const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    pub const GENERIC_WRITE: u32 = 0x4000_0000;
    pub const FILE_READ_ATTRIBUTES: u32 = 0x80;
    /// A held directory is shared for reading and writing, never for deletion: it cannot be renamed or removed.
    pub const HOLD_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    /// A held directory is opened as itself, even when it is a reparse point, and as a directory.
    pub const HOLD_FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
    /// The last name is shared for reading and writing, never for deletion: while it is open no other process can
    /// rename it, remove it or put a link in its place (D-2106, D-2108).
    pub const LAST_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    /// The bit of a reparse tag that says the reparse point names another entry (`IsReparseTagNameSurrogate`).
    pub const NAME_SURROGATE: u32 = 0x2000_0000;

    /// The attributes the walk judges an entry by (D-2108). A reparse point that names another entry, a name
    /// surrogate (a symbolic link, a junction, a mount point), keeps `FILE_ATTRIBUTE_REPARSE_POINT` and leaves the
    /// root. Any other reparse point (a cloud file's placeholder, a deduplicated or compressed file) is the entry
    /// itself, served by its file-system filter, and is judged as the plain file or directory it is.
    pub fn judged(attributes: u32, name_surrogate: bool) -> u32 {
        if name_surrogate { attributes } else { attributes & !FILE_ATTRIBUTE_REPARSE_POINT }
    }

    /// The calls the walk makes, each by path: Windows's in `nofollow`, a model of a volume in the tests.
    pub trait Host {
        type Handle;
        /// The directory at `path`, held: opened as itself, for listing, shared as `HOLD_SHARE` (`HOLD_FLAGS`).
        fn hold(&self, path: &Path) -> std::io::Result<Self::Handle>;
        /// The entry at `path`, opened as itself for reading.
        fn open_read(&self, path: &Path) -> std::io::Result<Self::Handle>;
        /// The entry at `path`, opened as itself for writing, made when missing; the open never truncates it.
        fn open_write(&self, path: &Path) -> std::io::Result<Self::Handle>;
        /// A handle's attributes, as they are now, as `judged` reads them.
        fn attributes(&self, handle: &Self::Handle) -> std::io::Result<u32>;
        /// The attributes of the entry at `path` itself, not followed, as `judged` reads them; None when nothing is
        /// there.
        fn entry(&self, path: &Path) -> Option<u32>;
        fn make_dir(&self, path: &Path) -> std::io::Result<()>;
        fn truncate(&self, handle: &Self::Handle) -> std::io::Result<()>;
    }

    /// A step of the walk: a directory, and no reparse point.
    pub fn step(attributes: u32) -> Result<(), Refusal> {
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Err(Refusal::Outside)
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            Err(Refusal::NotFound)
        } else {
            Ok(())
        }
    }

    /// The last name, opened: no reparse point, and a file, not a directory or a device.
    pub fn last(attributes: u32) -> Result<(), Refusal> {
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Err(Refusal::Outside)
        } else if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE) != 0 {
            Err(Refusal::NotAFile)
        } else {
            Ok(())
        }
    }

    /// Why an open failed, from what is at its path: a reparse point leaves the root; a directory is not a file to
    /// read; anything else, or nothing, is not found (Linux's `ELOOP`, `EISDIR` and `ENOENT`).
    pub fn unopened(entry: Option<u32>, reading: bool) -> Refusal {
        match entry {
            Some(a) if a & FILE_ATTRIBUTE_REPARSE_POINT != 0 => Refusal::Outside,
            Some(a) if reading && a & FILE_ATTRIBUTE_DIRECTORY != 0 => Refusal::NotAFile,
            _ => Refusal::NotFound,
        }
    }

    /// A component of a resolved path, as the walk reads it (`std::path::Component` on Windows).
    pub enum Part<'a> { Prefix(&'a OsStr), Root, Name(&'a OsStr), Other }

    /// The root of a resolved path's volume (its prefix, such as `\\?\C:`, and `\`) and the names below it. A
    /// resolved path is absolute and canonical; anything else (no prefix, no root, `.`, `..`) leaves the root.
    pub fn plan<'a>(parts: impl IntoIterator<Item = Part<'a>>) -> Result<(PathBuf, Vec<&'a OsStr>), Refusal> {
        let mut parts = parts.into_iter();
        let (Some(Part::Prefix(prefix)), Some(Part::Root)) = (parts.next(), parts.next()) else { return Err(Refusal::Outside) };
        let volume = volume_root(prefix)?;
        let names = parts.map(|p| match p { Part::Name(name) => Ok(name), _ => Err(Refusal::Outside) }).collect::<Result<_, _>>()?;
        Ok((volume, names))
    }

    /// The root of the volume a path's prefix names, in its verbatim form: a drive (`C:`, `\\?\C:`, `\\.\C:`) as
    /// `\\?\C:\`, a share (`\\server\share`, `\\?\UNC\server\share`, `\\.\UNC\server\share`) as
    /// `\\?\UNC\server\share\`. A device-namespace prefix is never read as a share named `.`, and any other prefix
    /// names a device (a pipe, a physical drive, `GLOBALROOT`), which has no file system to confine a path to: it
    /// leaves the root (D-2105). interpreter/winfs.py's `verbatim` reads prefixes the same way.
    pub fn volume_root(prefix: &OsStr) -> Result<PathBuf, Refusal> {
        let text = prefix.to_str().ok_or(Refusal::Outside)?.replace('/', "\\");
        let drive = |d: &str| d.len() == 2 && d.as_bytes()[0].is_ascii_alphabetic() && d.as_bytes()[1] == b':';
        let share = |server: &str, share: &str| !server.is_empty() && !share.is_empty();
        let root = if let Some(rest) = text.strip_prefix("\\\\?\\").or_else(|| text.strip_prefix("\\\\.\\")) {
            match rest.split('\\').collect::<Vec<_>>()[..] {
                [d] if drive(d) => format!("\\\\?\\{d}\\"),
                [unc, s, sh] if unc.eq_ignore_ascii_case("UNC") && share(s, sh) => format!("\\\\?\\UNC\\{s}\\{sh}\\"),
                _ => return Err(Refusal::Outside),
            }
        } else if drive(&text) {
            format!("\\\\?\\{text}\\")
        } else if let Some(rest) = text.strip_prefix("\\\\") {
            match rest.split('\\').collect::<Vec<_>>()[..] {
                [s, sh] if share(s, sh) => format!("\\\\?\\UNC\\{s}\\{sh}\\"),
                _ => return Err(Refusal::Outside),
            }
        } else {
            return Err(Refusal::Outside);
        };
        Ok(PathBuf::from(root))
    }

    struct Node<H: Host> {
        path: PathBuf,
        handle: H::Handle,
        up: Option<Rc<Node<H>>>,
    }

    /// A directory reached from its volume's root, held with every directory above it until the last copy goes.
    pub struct Dir<H: Host>(Option<Rc<Node<H>>>);

    impl<H: Host> Dir<H> {
        /// Above every volume: nothing is held yet.
        pub fn top() -> Self { Dir(None) }

        /// A volume's root, held.
        pub fn volume(host: &H, root: PathBuf) -> Result<Self, Refusal> { Self::top().hold(host, root) }

        pub fn path(&self) -> Result<&Path, Refusal> { self.0.as_deref().map(|n| n.path.as_path()).ok_or(Refusal::Outside) }

        fn hold(&self, host: &H, path: PathBuf) -> Result<Self, Refusal> {
            let handle = host.hold(&path).map_err(|_| unopened(host.entry(&path), false))?;
            step(host.attributes(&handle).map_err(|_| Refusal::NotFound)?)?;
            Ok(Dir(Some(Rc::new(Node { path, handle, up: self.0.clone() }))))
        }

        /// The directory `name` below this one, held; a reparse point there leaves the root.
        pub fn enter(&self, host: &H, name: &OsStr) -> Result<Self, Refusal> {
            let path = self.path()?.join(name);
            self.hold(host, path)
        }

        /// An entry already there is entered, which refuses a reparse point; a missing one is made by path and then
        /// entered. A junction made meanwhile in a directory above it is followed by that one call, so every held
        /// directory is checked again before the made one is used.
        pub fn make(&self, host: &H, name: &OsStr) -> Result<Self, Refusal> {
            let path = self.path()?.join(name);
            if host.entry(&path).is_none() {
                match host.make_dir(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(Refusal::NotFound),
                }
            }
            let made = self.hold(host, path)?;
            made.recheck(host)?;
            Ok(made)
        }

        /// Every held directory is still a directory and no reparse point, through its handle and at its path.
        pub fn recheck(&self, host: &H) -> Result<(), Refusal> {
            let mut node = self.0.as_deref();
            while let Some(n) = node {
                let held = host.attributes(&n.handle).map_err(|_| Refusal::Outside)?;
                let named = host.entry(&n.path).ok_or(Refusal::Outside)?;
                step(held).and(step(named)).map_err(|_| Refusal::Outside)?;
                node = n.up.as_deref();
            }
            Ok(())
        }

        /// The file `name` below this directory, opened as itself for reading, after every held directory is checked
        /// again.
        pub fn read(&self, host: &H, name: &OsStr) -> Result<H::Handle, Refusal> {
            let path = self.path()?.join(name);
            let file = host.open_read(&path).map_err(|_| unopened(host.entry(&path), true))?;
            last(host.attributes(&file).map_err(|_| Refusal::NotFound)?)?;
            self.recheck(host)?;
            Ok(file)
        }

        /// The file `name` below this directory, opened as itself for writing and made when missing, then truncated
        /// only once every check has passed, so a file the checks refuse keeps its contents.
        pub fn write(&self, host: &H, name: &OsStr) -> Result<H::Handle, Refusal> {
            let path = self.path()?.join(name);
            let file = host.open_write(&path).map_err(|_| unopened(host.entry(&path), false))?;
            match last(host.attributes(&file).map_err(|_| Refusal::NotFound)?) {
                Err(Refusal::NotAFile) => return Err(Refusal::NotFound),
                other => other?,
            }
            self.recheck(host)?;
            host.truncate(&file).map_err(|_| Refusal::NotFound)?;
            Ok(file)
        }

        /// The file `name` below this directory, opened as itself and made when missing if `create`, never
        /// truncated: the file the SQLite adapter then opens by its path (D-2106). While it and this directory are
        /// held, none of them can be renamed or removed, so that open reaches this file.
        pub fn hold_file(&self, host: &H, name: &OsStr, create: bool) -> Result<H::Handle, Refusal> {
            let path = self.path()?.join(name);
            let file = if create { host.open_write(&path) } else { host.open_read(&path) }.map_err(|_| unopened(host.entry(&path), true))?;
            last(host.attributes(&file).map_err(|_| Refusal::NotFound)?)?;
            self.recheck(host)?;
            Ok(file)
        }
    }
}

/// Windows: `windows_walk` over Windows's own calls, through `std::os::windows::fs` (D-1783, X-1233).
#[cfg(windows)]
mod nofollow {
    use super::{windows_walk as walk, Refusal};
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, Path};

    pub struct Win32;

    impl walk::Host for Win32 {
        type Handle = File;
        fn hold(&self, path: &Path) -> std::io::Result<File> {
            OpenOptions::new().read(true).share_mode(walk::HOLD_SHARE).custom_flags(walk::HOLD_FLAGS).open(path)
        }
        fn open_read(&self, path: &Path) -> std::io::Result<File> {
            let file = OpenOptions::new().read(true).share_mode(walk::LAST_SHARE).custom_flags(walk::FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
            served(file, path, OpenOptions::new().read(true).share_mode(walk::LAST_SHARE))
        }
        /// `OPEN_ALWAYS` (create, no truncate), with the attributes readable for the checks that follow.
        fn open_write(&self, path: &Path) -> std::io::Result<File> {
            let access = walk::GENERIC_WRITE | walk::FILE_READ_ATTRIBUTES;
            let file = OpenOptions::new().write(true).create(true).access_mode(access).share_mode(walk::LAST_SHARE)
                .custom_flags(walk::FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
            served(file, path, OpenOptions::new().write(true).access_mode(access).share_mode(walk::LAST_SHARE))
        }
        /// std reads a reparse point's tag through the handle: `is_symlink` is a name surrogate (D-2108).
        fn attributes(&self, handle: &File) -> std::io::Result<u32> {
            let m = handle.metadata()?;
            Ok(walk::judged(m.file_attributes(), m.file_type().is_symlink()))
        }
        /// std opens the entry itself (`FILE_FLAG_OPEN_REPARSE_POINT`) to read it.
        fn entry(&self, path: &Path) -> Option<u32> {
            std::fs::symlink_metadata(path).ok().map(|m| walk::judged(m.file_attributes(), m.file_type().is_symlink()))
        }
        fn make_dir(&self, path: &Path) -> std::io::Result<()> { std::fs::create_dir(path) }
        fn truncate(&self, handle: &File) -> std::io::Result<()> { handle.set_len(0) }
    }

    /// The last name, opened as itself, is used as it is unless it is a reparse point that names no other entry (a
    /// cloud file's placeholder, a deduplicated or compressed file): opened as itself, that would read the reparse
    /// point's own data, not the file's. It is opened again by path, through its filter, while the first handle,
    /// unshared for deletion, keeps the path naming it (D-2108).
    fn served(file: File, path: &Path, again: &OpenOptions) -> std::io::Result<File> {
        let m = file.metadata()?;
        if m.file_attributes() & walk::FILE_ATTRIBUTE_REPARSE_POINT == 0 || m.file_type().is_symlink() { return Ok(file); }
        again.open(path)
    }

    pub struct Dir(walk::Dir<Win32>);

    impl Dir {
        /// Above every volume; `volume` holds the one a path is on.
        pub fn root() -> Result<Dir, Refusal> { Ok(Dir(walk::Dir::top())) }
    }

    /// The root of the volume a resolved (verbatim, canonical) path is on, held.
    pub fn volume(_: Dir, resolved: &Path) -> Result<Dir, Refusal> {
        let (root, _) = walk::plan(resolved.components().map(|c| match c {
            Component::Prefix(prefix) => walk::Part::Prefix(prefix.as_os_str()),
            Component::RootDir => walk::Part::Root,
            Component::Normal(name) => walk::Part::Name(name),
            _ => walk::Part::Other,
        }))?;
        walk::Dir::volume(&Win32, root).map(Dir)
    }

    pub fn enter(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> { dir.0.enter(&Win32, name).map(Dir) }
    pub fn read(dir: &Dir, name: &OsStr) -> Result<File, Refusal> { dir.0.read(&Win32, name) }
    pub fn write(dir: &Dir, name: &OsStr) -> Result<File, Refusal> { dir.0.write(&Win32, name) }
    pub fn make(dir: &Dir, name: &OsStr) -> Result<Dir, Refusal> { dir.0.make(&Win32, name).map(Dir) }
    /// Listed by its path, which names the held directory: no directory on it can be renamed while held.
    pub fn list(dir: &Dir) -> Result<Vec<std::ffi::OsString>, Refusal> {
        std::fs::read_dir(dir.0.path()?).and_then(|entries| entries.map(|e| e.map(|e| e.file_name())).collect()).map_err(|_| Refusal::NotFound)
    }

    /// Windows's locks belong to their handle: closing this one drops none of SQLite's.
    pub type Held = File;
    pub fn hold(dir: &Dir, name: &OsStr, create: bool) -> Result<File, Refusal> { dir.0.hold_file(&Win32, name, create) }
    /// std has no stable file identity on Windows (`MetadataExt::file_index` is unstable): the held file and the
    /// directories above it cannot be renamed or removed, so a walk that reaches a regular file there reaches it.
    pub fn same(_: &File, _: &File) -> bool { true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_testkit::Json;

    /// A symbolic link at `at` naming `target`. On Windows it is a directory link when the target is a directory, and
    /// making one needs the symbolic-link privilege (an elevated account, as CI's runners are, or Developer Mode), so
    /// these tests run there too and fail loudly without it (D-1783).
    pub(super) fn link(target: &Path, at: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, at);
        #[cfg(windows)]
        return if target.is_dir() { std::os::windows::fs::symlink_dir(target, at) } else { std::os::windows::fs::symlink_file(target, at) };
        #[cfg(not(any(unix, windows)))]
        return { let _ = (target, at); Err(std::io::ErrorKind::Unsupported.into()) };
    }

    /// A link removed: Windows removes a directory link as a directory.
    pub(super) fn unlink(at: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if std::fs::symlink_metadata(at)?.file_type().is_symlink_dir() { return std::fs::remove_dir(at); }
        }
        std::fs::remove_file(at)
    }

    /// `relative`'s `/`-separated names below `base`, one at a time: a verbatim Windows path takes no `/` and no `.`.
    pub(super) fn under(base: &Path, relative: &str) -> PathBuf {
        relative.split('/').filter(|n| !n.is_empty() && *n != ".").fold(base.to_path_buf(), |p, n| p.join(n))
    }

    fn check(input: &Json, expect: &Json) {
        let root = Folder::new().unwrap();
        let outside = Folder::new().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        link(outside.path(), &root.path().join("outside")).unwrap();
        link(&root.path().join("sub"), &root.path().join("inside")).unwrap();
        link(&outside.path().join("missing"), &root.path().join("dangling")).unwrap();
        link(&root.path().join("missing"), &root.path().join("dangling_in")).unwrap(); // a target inside the root (D-1303)
        let actual = confined(root.path(), input.get("path").unwrap().as_str().unwrap()).is_some();
        assert_eq!(actual, expect.get("allowed").unwrap().as_bool().unwrap());
    }
    fortis_testkit::case_tests!("testing/confinement.json", check;
        plain, nested, parent, absolute, normalised, escape_link, escape_new, inside_link, dangling, dangling_inside,
        dangling_inside_new
    );
    #[test]
    fn advances_compose() {
        fortis_testkit::forall(|rng| (0..20).map(|_| rng.between(-1000, 1000)).collect::<Vec<_>>(), 200, Some(0), |ns| {
            let end = ns.iter().fold(0, |now, d| advance_clock(now, *d).unwrap());
            assert_eq!(end, ns.iter().map(|d| (*d).max(0)).sum());
        });
        assert_eq!(advance_clock(i64::MAX, 1), None);
        assert_eq!(advance_clock(i64::MIN, -1), Some(i64::MIN));
    }
    #[test]
    fn resolved_paths_are_confined_and_idempotent() {
        let folder = Folder::new().unwrap();
        fortis_testkit::forall(|rng| (0..rng.between(1, 20)).map(|_| ["child", "leaf", "..", "."][rng.between(0, 3) as usize]).collect::<Vec<_>>().join("/"), 200, Some(0), |path| {
            if let Some(resolved) = confined(folder.path(), path) {
                let root = folder.path().canonicalize().unwrap();
                let relative = resolved.strip_prefix(root).unwrap().to_str().unwrap();
                assert_eq!(confined(folder.path(), relative), Some(resolved.clone()));
            }
        });
    }
    #[test]
    fn planted_predictable_names_do_not_exhaust_allocation() {
        const CHILD: &str = "FORTIS_PRIVATE_DIR_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let parent = std::env::temp_dir();
            let planted: Vec<_> = (0..100).map(|i| parent.join(format!("fortis-dev-{}-{i}", std::process::id()))).collect();
            for path in &planted { std::fs::create_dir(path).unwrap(); }
            let root = private_dir("fortis-dev").expect("planted predictable names cannot exhaust random allocation");
            assert!(!planted.contains(&root));
            std::fs::remove_dir(root).unwrap();
            for path in planted { assert!(path.is_dir()); }
            return;
        }
        let parent = Folder::new().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "test_capabilities::tests::planted_predictable_names_do_not_exhaust_allocation", "--nocapture"])
            .env(CHILD, "1").env("TMPDIR", parent.path()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    #[test]
    fn occupied_entries_are_never_adopted_and_exhaustion_is_an_error() {
        let parent = Folder::new().unwrap();
        let planted = parent.path().join("probe-planted");
        std::fs::write(&planted, "keep").unwrap();
        assert_eq!(private_dir_names(parent.path(), "probe", ["planted".into()]).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        let root = private_dir_names(parent.path(), "probe", ["planted".into(), "new".into()]).unwrap();
        assert_eq!(root, parent.path().join("probe-new"));
        assert_eq!(std::fs::read_to_string(planted).unwrap(), "keep");
        assert!(private_dir_names(&parent.path().join("missing"), "probe", ["new".into()]).is_err());
        assert!(!parent.path().join("missing").exists());
    }

    #[test]
    fn a_file_is_not_a_confinement_root() {
        let folder = Folder::new().unwrap();
        let path = folder.path().join("file");
        std::fs::write(&path, "keep").unwrap();
        assert!(confined(&path, "child").is_none());
    }

    #[test]
    fn private_dirs_are_fresh_and_owner_only() {
        let a = private_dir("fortis-private").unwrap();
        let b = private_dir("fortis-private").unwrap();
        assert_ne!(a, b);
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            for d in [&a, &b] { assert_eq!(std::fs::metadata(d).unwrap().permissions().mode() & 0o777, 0o700); }
            // D-1297: a `.env` written there with the usual umask is not readable by every user, as on the interpreter
            let env = a.join(".env");
            std::fs::write(&env, "APP__KEY=v\n").unwrap();
            std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!crate::config::world_readable(&env, &a));
        }
        for d in [a, b] { std::fs::remove_dir_all(d).unwrap(); }
    }
    /// D-1305, X-1238: a link swapped in after `confined` checked a path is refused by the open, never followed; the
    /// shared table `testing/confinement_races.json` is the interpreter's too. Each row's swap, done between the check
    /// and the open, made the opens before this fix (`std::fs::write`, `std::fs::read`, `create_dir_all` on the
    /// resolved path) write, read or make outside the root.
    mod races {
        use super::super::*;
        use super::{link, under, unlink};
        use fortis_testkit::Json;
        use std::io::{Read, Write};

        fn swap(root: &Path, outside: &Path, swap: &Json) {
            let entry = under(root, swap.get("entry").unwrap().as_str().unwrap());
            let target = under(outside, swap.get("target").unwrap().as_str().unwrap());
            if entry.is_dir() { std::fs::rename(&entry, entry.with_extension("moved")).unwrap(); }
            else if entry.exists() { std::fs::remove_file(&entry).unwrap(); }
            link(&target, &entry).unwrap();
        }

        fn outcome<T>(result: Result<T, Refusal>) -> (&'static str, Option<T>) {
            match result {
                Ok(v) => ("ok", Some(v)),
                Err(Refusal::Outside) => ("outside", None),
                Err(Refusal::NotFound) => ("not_found", None),
                Err(Refusal::NotAFile) => ("not_a_file", None),
                Err(Refusal::Unsupported) => ("unsupported", None),
            }
        }

        /// A named pipe at `at` (D-2103): `fifo` with nobody at its other end, `fifo_open` held open by a peer, which
        /// is returned. Windows has no named pipe in a file system, so those rows do not apply there.
        #[cfg(unix)]
        fn plant(at: &Path, kind: &str) -> Option<std::fs::File> {
            let made = std::process::Command::new("mkfifo").arg(at).status().expect("mkfifo runs");
            assert!(made.success(), "mkfifo {}", at.display());
            // O_RDWR on a pipe opens at once (Linux, macOS), as its reader and its writer
            (kind == "fifo_open").then(|| std::fs::OpenOptions::new().read(true).write(true).open(at).unwrap())
        }

        /// The operation, run on its own thread: an open that blocks fails the row instead of hanging the tests.
        fn bounded<T: Send + 'static>(op: impl FnOnce() -> T + Send + 'static) -> T {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || { let _ = tx.send(op()); });
            rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the open blocked (D-2103)")
        }

        fn check(input: &Json, expect: &Json) {
            let root_folder = Folder::new().unwrap();
            let outside = Folder::new().unwrap();
            let r = root_folder.path();
            std::fs::create_dir(r.join("sub")).unwrap();
            std::fs::write(under(r, "sub/data"), "inside").unwrap();
            link(&r.join("sub"), &r.join("inside")).unwrap();
            std::fs::write(outside.path().join("keep"), "keep").unwrap();
            std::fs::write(outside.path().join("data"), "secret").unwrap();
            let _peer: Option<std::fs::File> = match input.get("plant").and_then(Json::as_str) {
                #[cfg(unix)]
                Some(kind) => plant(&under(r, "sub/pipe"), kind),
                #[cfg(not(unix))]
                Some(_) => return,
                None => None,
            };
            let root = match input.get("root") { Some(sub) => under(r, sub.as_str().unwrap()), None => r.to_path_buf() };
            let path = input.get("path").unwrap().as_str().unwrap();
            let before = input.get("when").and_then(Json::as_str) == Some("before");
            if let (Some(s), true) = (input.get("swap"), before) { swap(r, outside.path(), s); }
            let resolved = confined(&root, path);
            if let (Some(s), false) = (input.get("swap"), before) {
                assert!(resolved.is_some(), "the check passes before the swap");
                swap(r, outside.path(), s);
            }
            let top = || nofollow::Dir::root().unwrap();
            let want = expect.get("result").unwrap().as_str().unwrap();
            let got = match (input.get("op").unwrap().as_str().unwrap(), resolved) {
                (_, None) => "outside",
                ("write", Some(at)) => match outcome({ let at = at.clone(); bounded(move || write_resolved(top(), &at)) }) {
                    ("ok", Some(mut file)) => {
                        file.write_all(b"PWNED").unwrap();
                        assert!(at.starts_with(r) && std::fs::read_to_string(&at).unwrap() == "PWNED", "written where resolved");
                        "ok"
                    }
                    (other, _) => other,
                },
                ("read", Some(at)) => match outcome({ let at = at.clone(); bounded(move || read_resolved(top(), &at)) }) {
                    ("ok", Some(mut file)) => {
                        let mut text = String::new();
                        file.read_to_string(&mut text).unwrap();
                        assert_eq!(text, "inside", "read inside the root");
                        "ok"
                    }
                    (other, _) => other,
                },
                ("subtree", Some(at)) => match outcome({ let (root, at) = (root.clone(), at.clone()); bounded(move || make_resolved(top(), &root, &at)) }) {
                    ("ok", _) => { assert!(at.starts_with(r) && at.is_dir() && !at.is_symlink(), "made where resolved"); "ok" }
                    (other, _) => other,
                },
                (op, _) => panic!("unknown op {op}"),
            };
            assert_eq!(got, want);
            let mut names: Vec<_> = std::fs::read_dir(outside.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            assert_eq!(names, ["data", "keep"], "nothing was made outside the root");
            assert_eq!(std::fs::read_to_string(outside.path().join("data")).unwrap(), "secret");
            assert_eq!(std::fs::read_to_string(outside.path().join("keep")).unwrap(), "keep");
        }

        fortis_testkit::case_tests!("testing/confinement_races.json", check;
            write_final_link, write_parent_link, read_final_link, read_parent_link, subtree_parent_link,
            subtree_root_link, write_plain, write_inside_link, read_plain, read_directory, read_missing,
            write_missing_parent, write_file_parent, subtree_plain, subtree_existing_link, write_existing_truncated,
            write_directory, write_pipe, write_pipe_held_open, read_pipe, read_pipe_held_open, write_below_pipe,
            subtree_through_pipe
        );

        /// The reproduction of D-1305 under a real race: another thread swaps a link in and out of the written path, and
        /// a directory of the path for a link to the outside, while the opens run; nothing ever lands outside. On
        /// Windows a held directory refuses the racer's renames, so fewer swaps land; the links it makes are refused.
        #[test]
        fn racing_links_never_reach_outside() {
            let root_folder = Folder::new().unwrap();
            let outside = Folder::new().unwrap();
            let r = root_folder.path().to_path_buf();
            std::fs::create_dir(r.join("sub")).unwrap();
            std::fs::create_dir(r.join("dir")).unwrap();
            let probe = Folder::new().unwrap();
            link(outside.path(), &probe.path().join("link")).expect("this host makes the links the race needs");
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let racer = {
                let (r, o, stop) = (r.clone(), outside.path().to_path_buf(), stop.clone());
                std::thread::spawn(move || {
                    let mut swaps = 0u64;
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) && swaps < 2_000_000 {
                        let _ = link(&o.join("pwn"), &under(&r, "sub/new.tmp"));
                        let _ = std::fs::rename(under(&r, "sub/new.tmp"), under(&r, "sub/new"));
                        let _ = unlink(&under(&r, "sub/new"));
                        let _ = std::fs::rename(r.join("dir"), r.join("dir.real"));
                        let _ = link(&o, &r.join("dir"));
                        let _ = unlink(&r.join("dir"));
                        let _ = std::fs::rename(r.join("dir.real"), r.join("dir"));
                        swaps += 1;
                    }
                })
            };
            let (mut written, mut refused) = (0, 0);
            for _ in 0..3000 {
                for path in ["sub/new", "dir/new"] {
                    match open_write(&r, path) {
                        Ok(mut file) => { file.write_all(b"PWNED").unwrap(); written += 1; }
                        Err(_) => refused += 1,
                    }
                }
                let _ = make_dir(&r, "dir/made");
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            racer.join().unwrap();
            assert!(written + refused == 6000);
            let names: Vec<_> = std::fs::read_dir(outside.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(names.is_empty(), "written outside the root: {names:?}");
        }

        #[test]
        fn this_host_confines_opens() {
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            assert!(supported(), "Linux with /proc, macOS and Windows open without following links");
            let folder = Folder::new().unwrap();
            if supported() {
                assert_eq!(open_read(folder.path(), "missing").err(), Some(Refusal::NotFound));
                assert_eq!(open_read(folder.path(), "../x").err(), Some(Refusal::Outside));
                assert!(open_write(folder.path(), "new").is_ok());
                assert_eq!(make_dir(folder.path(), "a/b").unwrap(), under(folder.path(), "a/b"));
            } else {
                assert_eq!(open_write(folder.path(), "new").err(), Some(Refusal::Unsupported));
            }
        }

        /// A root that no longer resolves to itself confines nothing, and every root this module makes is canonical.
        #[test]
        fn roots_are_canonical_and_fixed() {
            let folder = Folder::new().unwrap();
            assert_eq!(folder.path().canonicalize().unwrap(), folder.path());
            link(folder.path(), &folder.path().join("again")).unwrap();
            assert!(confined(&folder.path().join("again"), "x").is_none(), "a root reached through a link");
            assert!(confined(folder.path(), "x").is_some());
        }
    }

    /// D-1783, X-1233: the Windows walk against a model of an NTFS volume, on every host. A junction in a directory
    /// above the last name is followed and the last name is opened as itself, as Windows does with
    /// `FILE_FLAG_OPEN_REPARSE_POINT`; a held directory cannot be renamed or removed (no `FILE_SHARE_DELETE`); a
    /// junction can be put only on an empty directory. A hook runs before each call, as another process would.
    mod windows_walk_model {
        use super::super::windows_walk::{self as walk, Dir, Part};
        use super::super::Refusal;
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        use std::ffi::OsStr;
        use std::path::{Path, PathBuf};
        use std::rc::Rc;

        #[derive(Clone, Debug, PartialEq)]
        /// `Placeholder` is a directory that is a reparse point naming no other entry, as a cloud file's placeholder is.
        enum Kind { Dir, File(String), Junction(String), Placeholder }

        type Hook = Box<dyn FnMut(&mut Disk, &str)>;

        #[derive(Default)]
        struct Disk { entries: BTreeMap<String, Kind>, held: Vec<String>, log: Vec<String> }

        impl Disk {
            fn below(&self, dir: &str) -> bool { self.entries.keys().any(|k| k.starts_with(&format!("{dir}\\"))) }
            /// Another process renames an entry: refused while a handle without FILE_SHARE_DELETE holds it.
            fn rename(&mut self, from: &str, to: &str) -> bool {
                if self.held.iter().any(|h| h == from) || self.below(from) { return false; }
                let Some(kind) = self.entries.remove(from) else { return false };
                self.entries.insert(to.into(), kind);
                true
            }
            /// Another process makes an empty directory a junction; NTFS refuses one that is not empty.
            fn junction(&mut self, dir: &str, target: &str) -> bool {
                if self.entries.get(dir) != Some(&Kind::Dir) || self.below(dir) { return false; }
                self.entries.insert(dir.into(), Kind::Junction(target.into()));
                true
            }
            fn unjunction(&mut self, dir: &str) { self.entries.insert(dir.into(), Kind::Dir); }
            /// The entry a path names: every name but the last followed through junctions, the last taken as itself.
            fn resolve(&self, path: &Path) -> Option<String> {
                let text = path.to_str()?;
                let mut names = text.split(['\\', '/']).filter(|n| !n.is_empty());
                let mut at = names.next()?.to_string();
                let names: Vec<_> = names.collect();
                let Some((last, above)) = names.split_last() else { return Some(at) };
                for name in above {
                    at = format!("{at}\\{name}");
                    loop {
                        match self.entries.get(&at)? {
                            Kind::Dir | Kind::Placeholder => break,
                            Kind::Junction(target) => at = target.clone(),
                            Kind::File(_) => return None,
                        }
                    }
                }
                Some(format!("{at}\\{last}"))
            }
            fn attributes(&self, key: &str) -> Option<u32> {
                Some(match self.entries.get(key)? {
                    Kind::Dir => walk::FILE_ATTRIBUTE_DIRECTORY,
                    Kind::File(_) => 0x20,
                    // as Win32 reports them, through `judged`: only a name surrogate keeps the reparse attribute
                    Kind::Junction(_) => walk::judged(walk::FILE_ATTRIBUTE_DIRECTORY | walk::FILE_ATTRIBUTE_REPARSE_POINT, true),
                    Kind::Placeholder => walk::judged(walk::FILE_ATTRIBUTE_DIRECTORY | walk::FILE_ATTRIBUTE_REPARSE_POINT, false),
                })
            }
        }

        struct Volume { disk: Rc<RefCell<Disk>>, hook: RefCell<Option<Hook>> }

        /// An open handle: the entry it named when it was opened, whichever path names it later.
        struct Handle { key: String, held: Option<Rc<RefCell<Disk>>> }
        impl Drop for Handle {
            fn drop(&mut self) {
                if let Some(disk) = &self.held {
                    let mut disk = disk.borrow_mut();
                    let at = disk.held.iter().position(|h| *h == self.key).unwrap();
                    disk.held.remove(at);
                }
            }
        }

        fn missing() -> std::io::Error { std::io::Error::from(std::io::ErrorKind::NotFound) }

        impl Volume {
            fn new(entries: &[(&str, Kind)]) -> Self {
                let disk = Disk { entries: entries.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Disk::default() };
                Volume { disk: Rc::new(RefCell::new(disk)), hook: RefCell::new(None) }
            }
            fn on(&self, hook: impl FnMut(&mut Disk, &str) + 'static) { *self.hook.borrow_mut() = Some(Box::new(hook)); }
            fn call(&self, name: &str, path: Option<&Path>) {
                if let Some(hook) = self.hook.borrow_mut().as_mut() { hook(&mut self.disk.borrow_mut(), name); }
                let entry = format!("{name} {}", path.map(|p| p.display().to_string()).unwrap_or_default());
                self.disk.borrow_mut().log.push(entry);
            }
            fn get(&self, key: &str) -> Option<Kind> { self.disk.borrow().entries.get(key).cloned() }
            fn log(&self) -> Vec<String> { self.disk.borrow().log.iter().map(|l| l.split(' ').next().unwrap().to_string()).collect() }
        }

        impl walk::Host for Volume {
            type Handle = Handle;
            fn hold(&self, path: &Path) -> std::io::Result<Handle> {
                self.call("hold", Some(path));
                let key = self.disk.borrow().resolve(path).ok_or_else(missing)?;
                if self.get(&key).is_none() { return Err(missing()); }
                self.disk.borrow_mut().held.push(key.clone());
                Ok(Handle { key, held: Some(self.disk.clone()) })
            }
            fn open_read(&self, path: &Path) -> std::io::Result<Handle> {
                self.call("open_read", Some(path));
                let key = self.disk.borrow().resolve(path).ok_or_else(missing)?;
                match self.get(&key) {
                    // a directory, a junction among them, opens only with FILE_FLAG_BACKUP_SEMANTICS
                    Some(Kind::Dir | Kind::Junction(_) | Kind::Placeholder) | None => Err(missing()),
                    Some(Kind::File(_)) => Ok(Handle { key, held: None }),
                }
            }
            fn open_write(&self, path: &Path) -> std::io::Result<Handle> {
                self.call("open_write", Some(path));
                let key = self.disk.borrow().resolve(path).ok_or_else(missing)?;
                match self.get(&key) {
                    Some(Kind::Dir | Kind::Junction(_) | Kind::Placeholder) => Err(missing()),
                    Some(Kind::File(_)) => Ok(Handle { key, held: None }),
                    None => {
                        self.disk.borrow_mut().entries.insert(key.clone(), Kind::File(String::new()));
                        Ok(Handle { key, held: None })
                    }
                }
            }
            fn attributes(&self, handle: &Handle) -> std::io::Result<u32> {
                self.call("attributes", None);
                self.disk.borrow().attributes(&handle.key).ok_or_else(missing)
            }
            fn entry(&self, path: &Path) -> Option<u32> {
                self.call("entry", Some(path));
                let disk = self.disk.borrow();
                disk.attributes(&disk.resolve(path)?)
            }
            fn make_dir(&self, path: &Path) -> std::io::Result<()> {
                self.call("make_dir", Some(path));
                let key = self.disk.borrow().resolve(path).ok_or_else(missing)?;
                if self.get(&key).is_some() { return Err(std::io::ErrorKind::AlreadyExists.into()); }
                self.disk.borrow_mut().entries.insert(key, Kind::Dir);
                Ok(())
            }
            fn truncate(&self, handle: &Handle) -> std::io::Result<()> {
                self.call("truncate", None);
                self.disk.borrow_mut().entries.insert(handle.key.clone(), Kind::File(String::new()));
                Ok(())
            }
        }

        fn file(text: &str) -> Kind { Kind::File(text.into()) }

        /// `V:\root` holding `sub\data` and an empty `sub\empty`, and `V:\outside` holding `data`.
        fn volume() -> Volume {
            Volume::new(&[("V:", Kind::Dir), ("V:\\root", Kind::Dir), ("V:\\root\\sub", Kind::Dir), ("V:\\root\\sub\\data", file("inside")),
                          ("V:\\root\\empty", Kind::Dir), ("V:\\outside", Kind::Dir), ("V:\\outside\\data", file("secret"))])
        }

        fn at(v: &Volume, names: &[&str]) -> Result<Dir<Volume>, Refusal> {
            let mut dir = Dir::volume(v, PathBuf::from("V:\\"))?;
            for name in names { dir = dir.enter(v, OsStr::new(name))?; }
            Ok(dir)
        }

        fn untouched(v: &Volume) {
            assert_eq!(v.get("V:\\outside\\data"), Some(file("secret")));
            let outside: Vec<_> = v.disk.borrow().entries.keys().filter(|k| k.starts_with("V:\\outside\\")).cloned().collect();
            assert_eq!(outside, ["V:\\outside\\data"], "nothing was made outside the root");
        }

        #[test]
        fn plain_operations_stay_inside_and_release_every_handle() {
            let v = volume();
            {
                let dir = at(&v, &["root", "sub"]).unwrap();
                assert_eq!(dir.read(&v, OsStr::new("data")).unwrap().key, "V:\\root\\sub\\data");
                assert_eq!(dir.write(&v, OsStr::new("new")).unwrap().key, "V:\\root\\sub\\new");
                assert_eq!(dir.read(&v, OsStr::new("missing")).err(), Some(Refusal::NotFound));
                assert_eq!(v.disk.borrow().held, ["V:", "V:\\root", "V:\\root\\sub"], "the walk holds its directories");
                let made = at(&v, &["root"]).unwrap().make(&v, OsStr::new("made")).unwrap().make(&v, OsStr::new("deeper")).unwrap();
                assert_eq!(made.write(&v, OsStr::new("x")).unwrap().key, "V:\\root\\made\\deeper\\x");
            }
            assert!(v.disk.borrow().held.is_empty(), "every handle is released with the walk");
            assert_eq!(at(&v, &["root", "sub", "data"]).err(), Some(Refusal::NotFound), "a file is not a step");
            assert_eq!(at(&v, &["root"]).unwrap().read(&v, OsStr::new("sub")).err(), Some(Refusal::NotAFile));
            assert_eq!(at(&v, &["root"]).unwrap().write(&v, OsStr::new("sub")).err(), Some(Refusal::NotFound));
            untouched(&v);
        }

        #[test]
        fn a_junction_on_the_way_or_at_the_last_name_is_refused() {
            let v = volume();
            assert!(v.disk.borrow_mut().junction("V:\\root\\empty", "V:\\outside"));
            assert_eq!(at(&v, &["root", "empty"]).err(), Some(Refusal::Outside));
            let root = at(&v, &["root"]).unwrap();
            assert_eq!(root.write(&v, OsStr::new("empty")).err(), Some(Refusal::Outside));
            assert_eq!(root.read(&v, OsStr::new("empty")).err(), Some(Refusal::Outside));
            assert_eq!(root.make(&v, OsStr::new("empty")).err(), Some(Refusal::Outside));
            v.disk.borrow_mut().entries.insert("V:\\root\\link".into(), Kind::Junction("V:\\outside\\data".into()));
            assert_eq!(root.read(&v, OsStr::new("link")).err(), Some(Refusal::Outside));
            assert_eq!(root.write(&v, OsStr::new("link")).err(), Some(Refusal::Outside));
            untouched(&v);
        }

        #[test]
        fn a_held_directory_cannot_be_swapped_for_a_link() {
            // between the walk and the open, another process tries to move `sub` aside and put a junction there
            let v = volume();
            let swapped = Rc::new(RefCell::new(None));
            let seen = swapped.clone();
            v.on(move |disk, call| if call == "open_write" && seen.borrow().is_none() {
                *seen.borrow_mut() = Some(disk.rename("V:\\root\\sub", "V:\\root\\sub.moved"));
            });
            let file = at(&v, &["root", "sub"]).unwrap().write(&v, OsStr::new("data")).unwrap();
            assert_eq!(*swapped.borrow(), Some(false), "the rename of a held directory is refused");
            assert_eq!(file.key, "V:\\root\\sub\\data");
            assert_eq!(v.get("V:\\root\\sub\\data"), Some(file_text("")), "the file inside is the one written");
            untouched(&v);
        }

        fn file_text(text: &str) -> Kind { file(text) }

        #[test]
        fn a_junction_made_during_the_open_is_refused_before_anything_is_written() {
            // `empty` is emptied (it is) and made a junction just before the last open, and stays one
            for op in ["read", "write"] {
                let v = volume();
                v.on(move |disk, call| if call == "open_read" || call == "open_write" { disk.junction("V:\\root\\empty", "V:\\outside"); });
                let dir = at(&v, &["root", "empty"]).unwrap();
                let got = if op == "read" { dir.read(&v, OsStr::new("data")).map(|_| ()) } else { dir.write(&v, OsStr::new("data")).map(|_| ()) };
                assert_eq!(got, Err(Refusal::Outside), "{op}");
                assert!(!v.log().contains(&"truncate".to_string()), "nothing is truncated before the checks pass");
                untouched(&v);
            }
        }

        #[test]
        fn a_junction_made_while_a_subtree_is_made_is_refused() {
            let v = volume();
            v.on(|disk, call| if call == "make_dir" { disk.junction("V:\\root\\empty", "V:\\outside"); });
            let made = at(&v, &["root", "empty"]).unwrap().make(&v, OsStr::new("new"));
            assert_eq!(made.err(), Some(Refusal::Outside));
            // the residual D-1784 names for macOS, here too: the one call made an empty directory outside
            assert_eq!(v.get("V:\\outside\\new"), Some(Kind::Dir));
        }

        /// The residual D-1793 records, pinned so that it is not mistaken for more or less than it is: a junction made
        /// on an empty held directory just before the last open and removed again before the check that follows is
        /// not seen, and that open reaches the file outside. std has no handle-relative open and no stable file
        /// identity with which to see it.
        #[test]
        fn a_junction_made_and_removed_around_the_open_is_the_recorded_residual() {
            let v = volume();
            v.on(|disk, call| match call {
                "open_read" => { disk.junction("V:\\root\\empty", "V:\\outside"); }
                "attributes" if disk.entries.get("V:\\root\\empty") != Some(&Kind::Dir) => disk.unjunction("V:\\root\\empty"),
                _ => {}
            });
            let file = at(&v, &["root", "empty"]).unwrap().read(&v, OsStr::new("data")).unwrap();
            assert_eq!(file.key, "V:\\outside\\data");
        }

        #[test]
        fn a_resolved_path_is_a_volume_root_and_names() {
            let (root, names) = walk::plan([Part::Prefix(OsStr::new("\\\\?\\C:")), Part::Root, Part::Name(OsStr::new("a")), Part::Name(OsStr::new("b"))]).unwrap();
            assert_eq!((root.to_str().unwrap(), names), ("\\\\?\\C:\\", vec![OsStr::new("a"), OsStr::new("b")]));
            let (root, names) = walk::plan([Part::Prefix(OsStr::new("\\\\?\\UNC\\server\\share")), Part::Root]).unwrap();
            assert_eq!((root.to_str().unwrap(), names.len()), ("\\\\?\\UNC\\server\\share\\", 0));
            for parts in [vec![Part::Root, Part::Name(OsStr::new("a"))], vec![Part::Prefix(OsStr::new("C:")), Part::Name(OsStr::new("a"))],
                          vec![Part::Prefix(OsStr::new("C:")), Part::Root, Part::Other], vec![]] {
                assert_eq!(walk::plan(parts).err(), Some(Refusal::Outside));
            }
            // D-2105: a device-namespace path is its volume's, never a share named `.`
            let (root, names) = walk::plan([Part::Prefix(OsStr::new("\\\\.\\C:")), Part::Root, Part::Name(OsStr::new("foo"))]).unwrap();
            assert_eq!((root.to_str().unwrap(), names), ("\\\\?\\C:\\", vec![OsStr::new("foo")]));
        }

        /// D-2105: every spelling of a drive or a share is the same verbatim volume root; a device is no volume.
        #[test]
        fn a_prefix_names_a_drive_or_a_share_or_nothing() {
            for (prefix, root) in [("C:", "\\\\?\\C:\\"), ("\\\\?\\C:", "\\\\?\\C:\\"), ("\\\\.\\C:", "\\\\?\\C:\\"), ("//./c:", "\\\\?\\c:\\"),
                                   ("\\\\server\\share", "\\\\?\\UNC\\server\\share\\"), ("\\\\?\\UNC\\server\\share", "\\\\?\\UNC\\server\\share\\"),
                                   ("\\\\.\\UNC\\server\\share", "\\\\?\\UNC\\server\\share\\"), ("\\\\?\\unc\\s\\sh", "\\\\?\\UNC\\s\\sh\\")] {
                assert_eq!(walk::volume_root(OsStr::new(prefix)).unwrap().to_str().unwrap(), root, "{prefix}");
            }
            for prefix in ["\\\\.\\pipe", "\\\\?\\pipe", "\\\\.\\PhysicalDrive0", "\\\\?\\GLOBALROOT", "\\\\.\\UNC\\server", "\\\\?\\UNC",
                           "\\\\server", "\\\\.\\", "\\\\?\\Volume{0}", "CC:", "1:", ""] {
                assert_eq!(walk::volume_root(OsStr::new(prefix)).err(), Some(Refusal::Outside), "{prefix}");
            }
        }

        #[test]
        fn attributes_decide_each_step() {
            use walk::{FILE_ATTRIBUTE_DEVICE as DEV, FILE_ATTRIBUTE_DIRECTORY as DIR, FILE_ATTRIBUTE_REPARSE_POINT as LINK};
            assert_eq!(walk::step(DIR), Ok(()));
            assert_eq!(walk::step(DIR | LINK), Err(Refusal::Outside));
            assert_eq!(walk::step(LINK), Err(Refusal::Outside));
            assert_eq!(walk::step(0x20), Err(Refusal::NotFound));
            assert_eq!(walk::last(0x20), Ok(()));
            assert_eq!(walk::last(0x20 | LINK), Err(Refusal::Outside));
            assert_eq!(walk::last(DIR), Err(Refusal::NotAFile));
            assert_eq!(walk::last(DEV), Err(Refusal::NotAFile));
            assert_eq!(walk::unopened(None, true), Refusal::NotFound);
            assert_eq!(walk::unopened(Some(LINK), false), Refusal::Outside);
            assert_eq!(walk::unopened(Some(DIR), true), Refusal::NotAFile);
            assert_eq!(walk::unopened(Some(DIR), false), Refusal::NotFound);
            assert_eq!(walk::HOLD_SHARE & 0x4, 0, "a held directory is never shared for deletion");
            assert_eq!(walk::HOLD_FLAGS, 0x0220_0000);
            assert_eq!(walk::LAST_SHARE & 0x4, 0, "an opened last name is never shared for deletion");
        }

        /// D-2108: only a reparse point that names another entry leaves the root. The tags are winnt.h's: a symbolic
        /// link (0xA000000C) and a mount point or junction (0xA0000003) are name surrogates; a cloud file's
        /// placeholder (0x9000001A), a deduplicated file (0x80000013) and a WOF-compressed file (0x80000017) are not.
        #[test]
        fn only_a_name_surrogate_leaves_the_root() {
            use walk::{FILE_ATTRIBUTE_DIRECTORY as DIR, FILE_ATTRIBUTE_REPARSE_POINT as LINK};
            let surrogate = |tag: u32| tag & walk::NAME_SURROGATE != 0;
            for tag in [0xA000_000C, 0xA000_0003] {
                assert_eq!(walk::step(walk::judged(DIR | LINK, surrogate(tag))), Err(Refusal::Outside), "{tag:#x}");
                assert_eq!(walk::last(walk::judged(0x20 | LINK, surrogate(tag))), Err(Refusal::Outside), "{tag:#x}");
            }
            for tag in [0x9000_001A, 0x8000_0013, 0x8000_0017] {
                assert_eq!(walk::step(walk::judged(DIR | LINK, surrogate(tag))), Ok(()), "{tag:#x}");
                assert_eq!(walk::last(walk::judged(0x20 | LINK, surrogate(tag))), Ok(()), "{tag:#x}");
                assert_eq!(walk::judged(0x20 | LINK, surrogate(tag)), 0x20);
            }
            assert_eq!(walk::judged(DIR, false), DIR);
            assert_eq!(walk::judged(DIR, true), DIR);
        }

        /// D-2108: a placeholder directory, on the way or above the root (a user's folder under OneDrive), is walked
        /// like the directory it is; a junction still leaves the root.
        #[test]
        fn a_placeholder_on_the_way_is_walked() {
            let v = Volume::new(&[("V:", Kind::Dir), ("V:\\cloud", Kind::Placeholder), ("V:\\cloud\\root", Kind::Dir),
                                  ("V:\\cloud\\root\\synced", Kind::Placeholder), ("V:\\cloud\\root\\synced\\data", file("inside")),
                                  ("V:\\outside", Kind::Dir)]);
            {
                let dir = at(&v, &["cloud", "root", "synced"]).unwrap();
                assert_eq!(dir.read(&v, OsStr::new("data")).unwrap().key, "V:\\cloud\\root\\synced\\data");
                assert_eq!(dir.write(&v, OsStr::new("new")).unwrap().key, "V:\\cloud\\root\\synced\\new");
                assert_eq!(dir.make(&v, OsStr::new("made")).unwrap().write(&v, OsStr::new("x")).unwrap().key, "V:\\cloud\\root\\synced\\made\\x");
                assert_eq!(dir.hold_file(&v, OsStr::new("db"), true).unwrap().key, "V:\\cloud\\root\\synced\\db");
            }
            v.disk.borrow_mut().entries.insert("V:\\cloud\\root\\link".into(), Kind::Junction("V:\\outside".into()));
            assert_eq!(at(&v, &["cloud", "root", "link"]).err(), Some(Refusal::Outside));
            assert!(v.disk.borrow().held.is_empty());
        }

        /// D-2106: the SQLite adapter's file, held: made when missing and asked to, never truncated, a regular file
        /// only, and refused through a junction made during the open.
        #[test]
        fn a_held_file_is_made_once_and_never_truncated() {
            let v = volume();
            let root = at(&v, &["root", "sub"]).unwrap();
            assert_eq!(root.hold_file(&v, OsStr::new("data"), true).unwrap().key, "V:\\root\\sub\\data");
            assert_eq!(v.get("V:\\root\\sub\\data"), Some(file("inside")), "an existing file keeps its contents");
            assert_eq!(root.hold_file(&v, OsStr::new("db"), false).err(), Some(Refusal::NotFound));
            assert_eq!(root.hold_file(&v, OsStr::new("db"), true).unwrap().key, "V:\\root\\sub\\db");
            assert!(!v.log().contains(&"truncate".to_string()));
            assert_eq!(at(&v, &["root"]).unwrap().hold_file(&v, OsStr::new("sub"), true).err(), Some(Refusal::NotAFile));
            let v = volume();
            v.on(|disk, call| if call == "open_write" { disk.junction("V:\\root\\empty", "V:\\outside"); });
            assert_eq!(at(&v, &["root", "empty"]).unwrap().hold_file(&v, OsStr::new("db"), true).err(), Some(Refusal::Outside));
        }
    }

    #[test]
    fn fresh_and_removed_on_unwind() {
        let path = { let f = Folder::new().unwrap(); assert_eq!(std::fs::read_dir(f.path()).unwrap().count(), 0); f.path().to_owned() };
        assert!(!path.exists());
        let mut path = PathBuf::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let f = Folder::new().unwrap(); path = f.path().to_owned(); panic!("case failed"); }));
        assert!(!path.exists());
    }
}
