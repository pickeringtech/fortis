//! The host capabilities with their development adapters (Language Reference 11.6, 15; DEL-47).
//!
//! A capability is a `Copy` handle (Appendix C.1: "zero-sized or handle-carrying struct with private constructor"),
//! passed by value like any trivial value, so a future that holds one owns what it holds and may be detached.
//! State a handle refers to (a file-system root, a random stream) lives for the program. Each adapter follows
//! interpreter/intrinsics.py so that native runs agree with the definitional interpreter, and each declares its
//! boundary in `compiler/crates/fortis-native/adapters/<Capability>.json` (ownership, effects, failures,
//! allocation, cancellation).

use std::cell::Cell;

use fortis_runtime::egress::{BadHost, Hosts};

use crate::failure::{Dyn, Failure, Outcome};
use crate::numeric::{Duration, Timestamp};
use crate::show::Show;

fn fail(code: &'static str) -> Failure {
    Failure::new(code, "")
}

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

// ---- Console ----------------------------------------------------------------------------------------------------

/// Writes ordered lines outside the executor (effects `io`, `alloc`; no failure).
#[derive(Clone, Copy, Debug, Default)]
pub struct Console(bool);

impl Console {
    pub(crate) fn recording() -> Self { Self(true) }
    pub fn printed(&self) -> Vec<String> {
        if !self.0 { crate::dynamic("Console.printed needs a test console"); }
        crate::test_capabilities::printed()
    }
    #[inline]
    pub fn print<T: AsRef<str> + ?Sized>(&self, text: &T) {
        if self.0 { crate::test_capabilities::print(text.as_ref()); return; }
        fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, text.as_ref());
    }
}

// ---- Clock --------------------------------------------------------------------------------------------------------

/// The wall clock, or a frozen one (`frozen(at)`): `now` is `nondet`; `sleep` suspends on the executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    frozen: Option<Timestamp>,
    test: Option<usize>,
}

impl Clock {
    pub(crate) fn testing(i: usize) -> Self { Self { frozen: None, test: Some(i) } }
    pub fn sleep(self, duration: Duration) -> impl std::future::Future<Output = crate::task::Async<()>> {
        async move {
            if let Some(i) = self.test { crate::task::sleep(0).await?; crate::test_capabilities::advance(i, duration.0); Ok(()) }
            else { crate::task::sleep(duration.0).await }
        }
    }
    #[inline]
    pub fn now(&self) -> Timestamp {
        if let Some(i) = self.test { return Timestamp(crate::test_capabilities::now(i)); }
        self.frozen.unwrap_or_else(|| Timestamp(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0)))
    }
    #[inline]
    pub fn frozen(&self, at: Timestamp) -> Clock {
        Clock { frozen: Some(at), test: None }
    }
    #[inline]
    pub fn elapsed_since(&self, t: Timestamp) -> Outcome<Duration> {
        let n = self.now();
        if t.0 > n.0 {
            return Err(fail("clock.future"));
        }
        Duration::sub(Duration(n.0), Duration(t.0))
    }
}

// ---- Random -------------------------------------------------------------------------------------------------------

/// A splitmix64 stream seeded by `FORTIS_DEV_SEED` (or `seeded(n)`); `below` is uniform without modulo bias.
#[derive(Clone, Copy, Debug)]
pub struct Random {
    seed: Option<&'static Cell<u64>>,
    test: Option<usize>,
}

impl Random {
    pub(crate) fn testing(i: usize) -> Self { Self { seed: None, test: Some(i) } }
    fn step(&self) -> u64 {
        let seed = self.test.map(crate::test_capabilities::seed).unwrap_or_else(|| self.seed.unwrap().get());
        let state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        if let Some(i) = self.test { crate::test_capabilities::set_seed(i, state); }
        else { self.seed.unwrap().set(state); }
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A uniform integer in [0, bound) by rejection sampling.
    #[inline]
    pub fn below(&self, bound: i64) -> i64 {
        if bound < 1 {
            crate::defect("contract_violation");
        }
        let b = bound as u128;
        let limit = ((1u128 << 64) / b) * b;
        loop {
            let z = self.step() as u128;
            if z < limit {
                return (z % b) as i64;
            }
        }
    }
    #[inline]
    pub fn seeded(&self, seed: i64) -> Random {
        if self.test.is_some() { return Random::testing(crate::test_capabilities::random(seed as u64)); }
        Random { seed: Some(Box::leak(Box::new(Cell::new(seed as u64)))), test: None }
    }
}

// ---- Network, Process, RawSql (development adapters: a closed world) ----------------------------------------------

/// The authority to reach other hosts: every one, or those of the lists it was narrowed to (`allowHosts`, X-1359).
#[derive(Clone, Copy, Debug, Default)]
pub struct Network {
    loopback: bool,
    hosts: Option<&'static Hosts>,
}

/// The list, kept for the program, as a narrowed `FileSystem`'s root is, so that a `Network` stays a value that
/// copies; equal lists are kept once, so narrowing to one list for every request takes its room once.
fn kept(hosts: Hosts) -> &'static Hosts {
    static KEPT: std::sync::Mutex<std::collections::BTreeSet<&'static Hosts>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(same) = all.get(&hosts) {
        return same;
    }
    let one: &'static Hosts = Box::leak(Box::new(hosts));
    all.insert(one);
    one
}

impl Network {
    /// A test's `Network` (LR 14; R13, X-932): it serves and connects on loopback only.
    pub fn loopback() -> Network {
        Network { loopback: true, hosts: None }
    }
    /// Whether this network is limited to loopback, so a host started with it binds 127.0.0.1 only.
    pub fn is_loopback(&self) -> bool {
        self.loopback
    }
    /// The hosts this network was narrowed to, which a client made from it keeps; None for one that was not.
    pub fn hosts(&self) -> Option<Hosts> {
        self.hosts.cloned()
    }
    /// This network, reaching only those of its hosts that are in the list (D-1061, X-1359); an entry that is no host
    /// fails `network.bad_host`.
    pub fn allow_hosts(&self, hosts: &[String]) -> Outcome<Network> {
        match Hosts::narrow(self.hosts, hosts) {
            Ok(narrowed) => Ok(Network { loopback: self.loopback, hosts: Some(kept(narrowed)) }),
            Err(BadHost(i)) => Err(fail("network.bad_host").with("index", Dyn::Int(i as i128))),
        }
    }
    /// The first address the system's resolver gives for `host` that this network's rules permit, looked up on a
    /// helper thread within 10 seconds or the request's deadline (D-1062, X-1420); `localhost` is 127.0.0.1 without a
    /// lookup. A host outside the list this network was narrowed to, or one whose every address its rules refuse,
    /// fails `network.not_allowed`; no address, or a lookup past its deadline, `network.unreachable`.
    #[inline]
    pub fn resolve(&self, host: &str) -> Outcome<String> {
        use fortis_runtime::connect::{self, RESOLVE_TIMEOUT};
        let timeout = fortis_runtime::request_limits::remaining().map_or(RESOLVE_TIMEOUT, |left| left.min(RESOLVE_TIMEOUT));
        connect::resolve(self.hosts, self.loopback, host, timeout).map_err(|(code, host)| fail(code).with("host", Dyn::Str(host)))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Process(());

impl Process {
    /// Runs only `true` (0) and `false` (1); anything else fails `process.denied` (effect `block`).
    #[inline]
    pub fn run(&self, program: &str, _arguments: &[String]) -> Outcome<i64> {
        match program {
            "true" => Ok(0),
            "false" => Ok(1),
            _ => Err(fail("process.denied").with("program", Dyn::Str(program.to_string()))),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RawSql(());

impl RawSql {
    /// No database is attached in development: every statement fails `sql.unavailable`.
    #[inline]
    pub fn execute(&self, _statement: &str) -> Outcome<i64> {
        Err(fail("sql.unavailable"))
    }
}

// ---- Environment, SecretAccess, Secret ----------------------------------------------------------------------------

/// A secret value: displays as a per-process fingerprint, never the value (15).
#[derive(Clone, Debug, PartialEq)]
pub struct Secret<T>(T);

impl<T: Show> Show for Secret<T> {
    fn show(&self) -> String {
        use std::hash::{BuildHasher, Hasher};
        // one key for the process, so every task and thread shows one secret alike (LR 15)
        static KEY: std::sync::OnceLock<std::collections::hash_map::RandomState> = std::sync::OnceLock::new();
        let mut h = KEY.get_or_init(std::collections::hash_map::RandomState::new).build_hasher();
        h.write(self.0.show().as_bytes());
        format!("Secret({:08x})", h.finish() as u32)
    }
}

impl<T> Secret<T> {
    /// A secret `Config.load` read from `.env` or the environment (Platform 10.1, X-905); only the lowering of that
    /// call names it.
    #[doc(hidden)]
    pub fn configured(value: T) -> Self {
        Secret(value)
    }
    /// The value, for the token verifiers alone (`crate::tokens`; v0.3 R19), which never show or return it.
    #[allow(dead_code)]
    pub(crate) fn expose(&self) -> &T {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Environment(bool);

impl Environment {
    pub(crate) fn empty() -> Self { Self(true) }
    /// The variables `Config.load` reads: the process environment, or for a test's Environment only those the test
    /// command passed with `--env` (14, X-817; P-Q4, X-1407).
    pub(crate) fn config_variables(&self) -> Vec<(String, String)> {
        if self.0 { fortis_runtime::test_capabilities::test_variables() } else { fortis_runtime::config::process_environment() }
    }
    /// A variable's value as a secret, or null for an absent or malformed name; a test's reads only a variable the
    /// test command passed with `--env`.
    #[inline]
    pub fn get(&self, name: &str) -> Option<Secret<String>> {
        if self.0 { return fortis_runtime::test_capabilities::test_variable(name).map(Secret); }
        if name.is_empty() || name.contains('=') {
            return None;
        }
        std::env::var(name).ok().map(Secret)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SecretAccess(());

/// `reveal(secret, cap)`: the value, with the authority to read it.
#[inline]
pub fn reveal<T: Clone + Show>(secret: &Secret<T>, _cap: SecretAccess, function: &str, line: u32) -> T {
    crate::records::secret_reveal(&secret.show(), function, line);
    secret.0.clone()
}

/// A first-class reveal adapter inherits its invocation's position.
pub fn reveal_indirect<T: Clone + Show>(secret: &Secret<T>, cap: SecretAccess) -> T {
    let (function, line) = crate::records::call_site().unwrap_or(("", 0));
    reveal(secret, cap, function, line)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Supervisor(());

// ---- FileSystem, File, Path -----------------------------------------------------------------------------------------

/// A path as written; `parse` refuses empty text and NUL.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Path(String);

impl Path {
    #[inline]
    pub fn parse(text: &str) -> Outcome<Path> {
        if text.is_empty() || text.contains('\0') {
            return Err(fail("path.invalid").with("text", Dyn::Str(text.to_string())));
        }
        Ok(Path(text.to_string()))
    }
}

impl Show for Path {
    fn show(&self) -> String {
        self.0.clone()
    }
}

/// A confinement to one directory: a path that leaves it fails `fs.outside_root`; a subtree that would leave it is
/// a confinement that refuses everything.
#[derive(Clone, Copy, Debug)]
pub struct FileSystem {
    root: Root,
}

/// Where a file system is rooted. The development root is made on first use, so a program that never touches the
/// file system creates no directory (as the interpreter's adapter does).
#[derive(Clone, Copy, Debug)]
enum Root {
    Dev,
    Dir(&'static str),
    Test(usize),
    Nothing,
}

/// The development root: `FORTIS_DEV_ROOT`, or a fresh directory under the system's temporary directory that only
/// its owner can enter, as the interpreter's is, which the run removes when it ends (`release_dev_root`). If that
/// directory cannot be made, the file system has no root and every path is outside it (D-1297).
static DEV_ROOT: std::sync::OnceLock<(Option<&'static str>, bool)> = std::sync::OnceLock::new();

fn dev_root() -> Option<&'static str> {
    DEV_ROOT
        .get_or_init(|| {
            let (root, ours) = fortis_runtime::test_capabilities::development_root();
            (root.map(|p| leak_str(p.to_string_lossy().into_owned())), ours)
        })
        .0
}

/// At the end of a run: remove the development root if this run created it (never a `FORTIS_DEV_ROOT`).
pub fn release_dev_root() {
    if let Some((Some(root), true)) = DEV_ROOT.get() {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// An open file (a resource, not a capability): an operating-system handle in read or write mode, so the file
/// stays readable when its name is removed; a closed file refuses both; dropping it closes the handle.
#[derive(Debug)]
pub struct File {
    handle: Option<std::fs::File>,
    write: bool,
}

/// An operating-system error on an open handle: outside every declared failure of the contract (the disk, not
/// the program), so it is a defect, never an undeclared failure.
fn os_defect<T>(_e: std::io::Error) -> T {
    crate::defect("runtime_invariant")
}


impl FileSystem {
    pub(crate) fn testing(i: usize) -> Self { Self { root: Root::Test(i) } }
    /// A configuration file below this root for `Config.load` (Platform 10.1, X-905): missing when it is not a
    /// readable file inside the root, not text when its bytes are not UTF-8.
    pub(crate) fn config_file(&self, rel: &str) -> fortis_runtime::config::FileText {
        use fortis_runtime::config::FileText;
        use std::io::Read;
        let Some(root) = self.root_dir() else { return FileText::Missing };
        let mut bytes = Vec::new();
        match fortis_runtime::test_capabilities::open_read(std::path::Path::new(&root), rel).map(|mut file| file.read_to_end(&mut bytes)) {
            Ok(Ok(_)) => String::from_utf8(bytes).map_or(FileText::NotText, FileText::Text),
            Err(fortis_runtime::test_capabilities::Refusal::Unsupported) => crate::dynamic(fortis_runtime::test_capabilities::UNSUPPORTED),
            _ => FileText::Missing,
        }
    }
    /// Whether the file below this root can be read by every user: it, and every directory from the root down to it
    /// (X-943).
    pub(crate) fn config_world_readable(&self, rel: &str) -> bool {
        match (self.root_dir(), self.resolve(&Path(rel.to_string()))) {
            (Some(root), Ok(full)) => fortis_runtime::config::world_readable(std::path::Path::new(&full), std::path::Path::new(&root)),
            _ => false,
        }
    }
    /// The directory this file system is confined to, if any.
    fn root_dir(&self) -> Option<String> {
        match self.root {
            Root::Dev => dev_root().map(str::to_string),
            Root::Dir(r) => Some(r.to_string()),
            Root::Nothing => None,
            Root::Test(i) => crate::test_capabilities::root(i),
        }
    }
    pub(crate) fn resolve(&self, path: &Path) -> Outcome<String> {
        let outside = || Err(fail("fs.outside_root").with("path", Dyn::Str(path.0.clone())));
        let Some(root) = self.root_dir() else { return outside() };
        match fortis_runtime::test_capabilities::confined(std::path::Path::new(&root), &path.0) {
            Some(p) => Ok(p.to_string_lossy().into_owned()),
            None => outside(),
        }
    }
    fn not_found(path: &Path) -> Failure {
        fail("fs.not_found").with("path", Dyn::Str(path.0.clone()))
    }

    /// The refusal of a confined open as this operation's failure (D-1305); a host that cannot open a path without
    /// following links stops the program loudly (X-1239).
    fn refused(path: &Path, refusal: fortis_runtime::test_capabilities::Refusal, not_a_file: &'static str) -> Failure {
        use fortis_runtime::test_capabilities::{Refusal, UNSUPPORTED};
        let code = match refusal {
            Refusal::Outside => "fs.outside_root",
            Refusal::NotFound => "fs.not_found",
            Refusal::NotAFile => not_a_file,
            Refusal::Unsupported => crate::dynamic(UNSUPPORTED),
        };
        fail(code).with("path", Dyn::Str(path.0.clone()))
    }

    /// A regular file below the root, opened for reading without following any link (D-1305).
    fn open_read(&self, path: &Path, not_a_file: &'static str) -> Outcome<std::fs::File> {
        let Some(root) = self.root_dir() else { return Err(fail("fs.outside_root").with("path", Dyn::Str(path.0.clone()))) };
        fortis_runtime::test_capabilities::open_read(std::path::Path::new(&root), &path.0).map_err(|r| Self::refused(path, r, not_a_file))
    }

    /// A file below the root, opened for writing, created or truncated, without following any link (D-1305).
    fn open_write(&self, path: &Path) -> Outcome<std::fs::File> {
        let Some(root) = self.root_dir() else { return Err(fail("fs.outside_root").with("path", Dyn::Str(path.0.clone()))) };
        fortis_runtime::test_capabilities::open_write(std::path::Path::new(&root), &path.0).map_err(|r| Self::refused(path, r, "fs.not_found"))
    }

    fn read_bytes(&self, path: &Path) -> Outcome<Vec<u8>> {
        use std::io::Read;
        let mut bytes = Vec::new();
        self.open_read(path, "fs.not_a_file")?.read_to_end(&mut bytes).map_err(|_| Self::not_found(path))?;
        Ok(bytes)
    }

    pub fn read_text(&self, path: &Path) -> Outcome<String> {
        let bytes = self.read_bytes(path)?;
        String::from_utf8(bytes).map_err(|_| fail("fs.invalid_text").with("path", Dyn::Str(path.0.clone())))
    }

    pub fn write_all(&self, path: &Path, text: &str) -> Outcome<()> {
        use std::io::Write;
        self.open_write(path)?.write_all(text.as_bytes()).map_err(|_| Self::not_found(path))
    }

    pub fn read_all(&self, path: &Path) -> Outcome<Vec<u8>> {
        self.read_bytes(path)
    }

    pub fn open(&self, path: &Path) -> Outcome<File> {
        let handle = self.open_read(path, "fs.not_found")?;
        Ok(File { handle: Some(handle), write: false })
    }

    pub fn create(&self, path: &Path) -> Outcome<File> {
        let handle = self.open_write(path)?;
        Ok(File { handle: Some(handle), write: true })
    }

    /// The confinement to a subdirectory (created without following any link, D-1305); a path that leaves the root
    /// gives one that refuses everything.
    pub fn subtree(&self, path: &Path) -> FileSystem {
        use fortis_runtime::test_capabilities::{make_dir, Refusal, UNSUPPORTED};
        let Some(root) = self.root_dir() else { return FileSystem { root: Root::Nothing } };
        match make_dir(std::path::Path::new(&root), &path.0) {
            Ok(full) => {
                let full = full.to_string_lossy().into_owned();
                FileSystem { root: if matches!(self.root, Root::Test(_)) { Root::Test(crate::test_capabilities::subtree(full)) } else { Root::Dir(leak_str(full)) } }
            }
            Err(Refusal::Unsupported) => crate::dynamic(UNSUPPORTED),
            Err(_) => FileSystem { root: Root::Nothing },
        }
    }
}

impl File {
    /// The remaining bytes (the position advances to the end).
    pub fn read_all(&mut self) -> Outcome<Vec<u8>> {
        use std::io::Read;
        let write = self.write;
        let h = self.handle.as_mut().ok_or_else(|| fail("fs.closed"))?;
        if write {
            return Err(fail("fs.wrong_mode"));
        }
        let mut rest = Vec::new();
        h.read_to_end(&mut rest).unwrap_or_else(os_defect);
        Ok(rest)
    }
    /// Appends the bytes.
    pub fn write_all(&mut self, data: &[u8]) -> Outcome<()> {
        use std::io::Write;
        let write = self.write;
        let h = self.handle.as_mut().ok_or_else(|| fail("fs.closed"))?;
        if !write {
            return Err(fail("fs.wrong_mode"));
        }
        h.write_all(data).unwrap_or_else(os_defect);
        Ok(())
    }
    /// Closes the handle; closing twice has no effect.
    pub fn close(&mut self) {
        self.handle = None;
    }
}

// ---- the capability set -------------------------------------------------------------------------------------------

/// `Host.capabilities()`: every development adapter (main only, 11.6). The fields carry the Fortis names.
#[derive(Clone, Copy, Debug)]
#[allow(non_snake_case)]
pub struct Capabilities {
    pub console: Console,
    pub clock: Clock,
    pub random: Random,
    pub network: Network,
    pub process: Process,
    pub environment: Environment,
    pub supervisor: Supervisor,
    pub secretAccess: SecretAccess,
    pub rawSql: RawSql,
    pub fileSystem: FileSystem,
}

/// Whether the process has created the capabilities (11.6; D-110).
static CAPABILITIES_MADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Claim the one creation `flag` guards: true the first time, false on every later call.
fn first_creation(flag: &std::sync::atomic::AtomicBool) -> bool {
    !flag.swap(true, std::sync::atomic::Ordering::SeqCst)
}

/// The capabilities are created once per process (11.6): the checker admits one direct call, in the entry `main`;
/// a second creation means that guarantee is broken, which is the runtime-invariant defect (10.8; D-110).
pub fn capabilities() -> Capabilities {
    if !first_creation(&CAPABILITIES_MADE) {
        crate::defect("runtime_invariant");
    }
    let seed: u64 = std::env::var("FORTIS_DEV_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    Capabilities {
        console: Console(false),
        clock: Clock { frozen: None, test: None },
        random: Random { seed: Some(Box::leak(Box::new(Cell::new(seed)))), test: None },
        network: Network::default(),
        process: Process(()),
        environment: Environment(false),
        supervisor: Supervisor(()),
        secretAccess: SecretAccess(()),
        rawSql: RawSql(()),
        fileSystem: FileSystem { root: Root::Dev },
    }
}

macro_rules! show_cap {
    ($($t:ident),*) => {$(
        impl Show for $t {
            fn show(&self) -> String {
                stringify!($t).into()
            }
        }
    )*};
}
show_cap!(Console, Clock, Random, Network, Process, Environment, Supervisor, SecretAccess, RawSql, FileSystem);

#[cfg(test)]
mod tests {
    use super::*;

    /// LR 15 (D-1143): a secret shows `Secret(` and eight hexadecimal digits keyed once per process, the same on every
    /// thread, never the value.
    /// D-1061, X-1359: narrowing keeps a test's loopback limit and the hosts of both lists; the original is unchanged;
    /// equal lists are kept once. tests/cases/http/allowed_hosts.json checks the rule itself.
    #[test]
    fn a_network_narrows_and_never_widens() {
        let list = |hosts: &[&str]| -> Vec<String> { hosts.iter().map(|h| h.to_string()).collect() };
        for wide in [Network::default(), Network::loopback()] {
            let both = wide.allow_hosts(&list(&["localhost", "API.example.com."])).unwrap();
            let few = both.allow_hosts(&list(&["api.example.com", "example.net"])).unwrap();
            assert_eq!((both.is_loopback(), few.is_loopback()), (wide.is_loopback(), wide.is_loopback()));
            assert_eq!(few.hosts().unwrap().texts(), ["api.example.com"]);
            assert!(wide.hosts().is_none() && wide.resolve("localhost").is_ok() && both.resolve("localhost").is_ok());
            assert_eq!(few.resolve("localhost").unwrap_err().code, "network.not_allowed");
            if wide.is_loopback() {
                // a listed name a test's network cannot reach, refused before any lookup; outside a test the name would
                // go to the system's resolver, which no test asks (X-1420)
                assert_eq!(few.resolve("api.example.com").unwrap_err().code, "network.unreachable");
            }
            assert_eq!(few.allow_hosts(&[]).unwrap().allow_hosts(&list(&["api.example.com"])).unwrap().hosts().unwrap().texts(), [""; 0]);
            assert_eq!(wide.allow_hosts(&list(&["a.example", "user:secret@b.example"])).unwrap_err().code, "network.bad_host");
            let again = wide.allow_hosts(&list(&["api.example.com", "localhost", "localhost."])).unwrap();
            assert!(std::ptr::eq(again.hosts.unwrap(), both.hosts.unwrap()));
        }
    }

    #[test]
    fn a_secret_shows_one_process_keyed_fingerprint() {
        let shown = Secret::configured("hunter2".to_string()).show();
        assert_eq!(shown.len(), 16);
        assert!(shown.starts_with("Secret(") && shown.ends_with(')'));
        assert!(shown[7..15].bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert!(!shown.contains("hunter2"));
        let elsewhere = std::thread::spawn(|| Secret::configured("hunter2".to_string()).show()).join().unwrap();
        assert_eq!(shown, elsewhere);
        assert_ne!(shown, Secret::configured("hunter3".to_string()).show());
    }

    #[test]
    fn supplied_test_capabilities_are_deterministic() {
        let supplied = crate::test_capabilities::Supplied::new(&["Clock", "Random", "Console", "Environment", "FileSystem"], 42).unwrap();
        let clock = supplied.clock();
        assert_eq!(clock.now().0, 0);
        crate::task::block_on(clock.sleep(Duration(123))).unwrap();
        assert_eq!(clock.now().0, 123);
        let console = supplied.console();
        console.print("hello Ann");
        let before = console.printed();
        console.print("again");
        assert_eq!(before, vec!["hello Ann"]);
        assert_eq!(console.printed(), vec!["hello Ann", "again"]);
        let random = supplied.random();
        let replay = random.seeded(42);
        for _ in 0..10 { assert_eq!(random.below(1000000), replay.below(1000000)); }
        assert!(supplied.environment().get("PATH").is_none());
        let fs = supplied.file_system();
        assert_eq!(fs.read_text(&Path("note".into())).unwrap_err().code, "fs.not_found");
        fs.write_all(&Path("note".into()), "stored").unwrap();
        let path = fs.resolve(&Path("note".into())).unwrap();
        assert!(std::path::Path::new(&path).exists());
        drop(supplied);
        assert!(!std::path::Path::new(&path).exists());
    }

    #[test]
    fn elapsed_duration_overflow_is_a_failure() {
        let clock = Clock { frozen: Some(Timestamp(5_000_000_000_000_000_000)), test: None };
        assert_eq!(clock.elapsed_since(Timestamp(-5_000_000_000_000_000_000)).unwrap_err().code, "numeric.overflow");
    }

    #[test]
    fn paths_stay_inside_the_root() {
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let root = folder.path().display().to_string();
        let fs = FileSystem { root: Root::Dir(leak_str(root.clone())) };
        assert_eq!(fs.resolve(&Path("a/b".into())).unwrap(), format!("{root}/a/b"));
        assert_eq!(fs.resolve(&Path("a/../b".into())).unwrap(), format!("{root}/b"));
        assert_eq!(fs.resolve(&Path("../b".into())).err().map(|f| f.code), Some("fs.outside_root"));
        assert_eq!(fs.resolve(&Path("/etc".into())).err().map(|f| f.code), Some("fs.outside_root"));
        assert_eq!(FileSystem { root: Root::Nothing }.resolve(&Path("a".into())).err().map(|f| f.code), Some("fs.outside_root"));
    }

    #[test]
    fn a_secret_never_displays_its_value() {
        let s = Secret(String::from("hunter2"));
        assert!(!s.show().contains("hunter2"));
        assert_eq!(s.show(), Secret(String::from("hunter2")).show());
        assert_eq!(reveal(&s, SecretAccess(()), "test", 1), "hunter2");
    }

    #[test]
    fn a_file_keeps_its_contract() {
        let dir = std::env::temp_dir().join(format!("fortis-host-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap(); // a root is canonical (X-1238)
        let fs = FileSystem { root: Root::Dir(leak_str(dir.display().to_string())) };
        let p = Path::parse("notes.txt").unwrap();
        let mut w = fs.create(&p).unwrap();
        assert_eq!(w.read_all().err().map(|f| f.code), Some("fs.wrong_mode"));
        w.write_all(b"hello ").unwrap();
        w.write_all(b"world").unwrap();
        w.close();
        w.close();
        assert_eq!(w.write_all(b"!").err().map(|f| f.code), Some("fs.closed"));
        let mut r = fs.open(&p).unwrap();
        // POSIX removes an open file's name and the handle reads on; Windows shares an open file for reading and
        // writing, never for deletion, so nothing removes or renames it while it is open (D-2106), and the handle reads
        // on there too (D-2229)
        let removed = std::fs::remove_file(dir.join("notes.txt"));
        assert_eq!(removed.is_err(), cfg!(windows), "{removed:?}");
        assert_eq!(r.read_all().unwrap(), b"hello world");
        assert_eq!(r.read_all().unwrap(), b"");
        assert_eq!(r.write_all(b"x").err().map(|f| f.code), Some("fs.wrong_mode"));
        if cfg!(windows) {
            r.close();
            std::fs::remove_file(dir.join("notes.txt")).unwrap();
        }
        assert_eq!(fs.open(&p).err().map(|f| f.code), Some("fs.not_found"));
        let sub = fs.subtree(&Path::parse("../escape").unwrap());
        assert_eq!(sub.read_text(&p).err().map(|f| f.code), Some("fs.outside_root"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-1305: each refusal of a confined open is its operation's contract failure, and a subtree made through the
    /// no-follow walk confines the operations below it.
    #[test]
    fn confined_opens_keep_each_contract_failure() {
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        std::fs::create_dir(folder.path().join("dir")).unwrap();
        let fs = FileSystem { root: Root::Dir(leak_str(folder.path().display().to_string())) };
        let p = |s: &str| Path::parse(s).unwrap();
        assert_eq!(fs.read_text(&p("dir")).err().map(|f| f.code), Some("fs.not_a_file"));
        assert_eq!(fs.read_all(&p("dir")).err().map(|f| f.code), Some("fs.not_a_file"));
        assert_eq!(fs.open(&p("dir")).err().map(|f| f.code), Some("fs.not_found"));
        assert_eq!(fs.write_all(&p("dir"), "x").err().map(|f| f.code), Some("fs.not_found"));
        assert_eq!(fs.create(&p("missing/new")).err().map(|f| f.code), Some("fs.not_found"));
        assert_eq!(fs.read_text(&p("../escape")).err().map(|f| f.code), Some("fs.outside_root"));
        fs.write_all(&p("dir/new"), "written").unwrap();
        assert_eq!(fs.read_text(&p("dir/new")).unwrap(), "written");
        let sub = fs.subtree(&p("made/deeper"));
        assert!(folder.path().join("made/deeper").is_dir());
        sub.write_all(&p("inner"), "x").unwrap();
        assert!(folder.path().join("made/deeper/inner").is_file());
        assert_eq!(sub.read_text(&p("../../dir/new")).err().map(|f| f.code), Some("fs.outside_root"));
        assert!(matches!(fs.config_file("dir/new"), fortis_runtime::config::FileText::Text(t) if t == "written"));
        assert!(matches!(fs.config_file("dir"), fortis_runtime::config::FileText::Missing));
    }

    #[test]
    fn failed_test_folder_supplies_no_root() {
        const CHILD: &str = "FORTIS_NATIVE_FOLDER_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let supplied = crate::test_capabilities::Supplied::new(&["FileSystem"], 42).unwrap();
            assert_eq!(supplied.file_system().write_all(&Path("probe".into()), "x").unwrap_err().code, "fs.outside_root");
            return;
        }
        let folder = fortis_runtime::test_capabilities::Folder::new().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "host::tests::failed_test_folder_supplies_no_root", "--nocapture"])
            .env(CHILD, "1").env("TMPDIR", folder.path().join("missing")).output().unwrap();
        assert!(out.status.success(), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!folder.path().join("missing").exists());
    }

    #[test]
    fn a_second_creation_is_refused() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert!(first_creation(&flag), "the first creation is admitted");
        assert!(!first_creation(&flag), "a second creation is refused");
        assert!(!first_creation(&flag), "and every later one");
    }

    #[test]
    fn capabilities_are_copy_handles() {
        let caps = capabilities();
        let console = caps.console;
        let again = caps.console;
        let _ = (console, again);
        assert_eq!(Path::parse("").err().map(|f| f.code), Some("path.invalid"));
    }
}
