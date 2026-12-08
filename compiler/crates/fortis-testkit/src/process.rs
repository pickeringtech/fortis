//! Starting other programs from Rust tests on every tier-1 host (D-1770, X-1231).
//!
//! The tests once started `python3`, bounded a child with coreutils `timeout` and stopped a served program with
//! `kill -TERM`. A Windows host has none of these as the tests meant them: an installation of Python there has no
//! `python3`, `timeout` resolves to System32's unrelated `timeout.exe`, and another process's SIGTERM is
//! `TerminateProcess`, a kill no program can answer. So a test starts Python through [`python`], bounds a child with
//! a deadline of its own ([`output_within`], [`status_within`], [`wait_within`]) and asks a served program to stop
//! with [`stop`], as conformance/tools/hostcmd.py does for the gate's tools (X-1234, X-1232).
//!
//! On Unix every command is what it was. A bounded child runs in a process group of its own, as coreutils `timeout`
//! runs it, and past its deadline that whole group is killed, so nothing it started outlives it; a served program is
//! sent SIGTERM with `kill`. On Windows the deadline ends the child's whole tree with `taskkill /T` and then the child
//! with `Child::kill` (D-2226), and a served program, started in a process group of its own, is sent a console
//! Ctrl-Break.
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a child's output streams may stay open after the child has ended, held by a process it started, before
/// the run fails: at least this, or the rest of the deadline when more is left.
const STREAMS_GRACE: Duration = Duration::from_secs(10);

/// The Python interpreter a test starts: `PYTHON` from the environment when it is set and not empty, else the first
/// `python3` on `PATH`, else the first `python` (`python3.exe` and `python.exe` on Windows, where an installation of
/// Python has no `python3`). The gate and tier1.py name their own interpreter in `PYTHON` on Windows. A test panics,
/// saying so, when there is none.
pub fn python() -> PathBuf {
    static FOUND: OnceLock<PathBuf> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            find_python(std::env::var_os("PYTHON"), std::env::var_os("PATH"), std::env::consts::EXE_SUFFIX)
                .unwrap_or_else(|| panic!("no Python interpreter: set PYTHON, or put python3 or python on PATH"))
        })
        .clone()
}

/// [`python`]'s search, given the environment's `PYTHON` and `PATH` and the host's executable suffix.
fn find_python(python: Option<OsString>, path: Option<OsString>, suffix: &str) -> Option<PathBuf> {
    if let Some(named) = python.filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(named));
    }
    let path = path?;
    ["python3", "python"].into_iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(format!("{name}{suffix}")))
            .find(|candidate| runnable(candidate))
            .map(|found| std::path::absolute(&found).unwrap_or(found))
    })
}

/// Whether `path` is a file this host can start: on Unix, one with an execute bit, as a search of `PATH` requires.
fn runnable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Prepares `command` for a deadline ([`wait_within`]). On Unix the child gets a process group of its own, as
/// coreutils `timeout` gives it, so a deadline ends whatever it started too; elsewhere `command` is unchanged.
pub fn bounded(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

/// Waits for `child` until `limit` has passed: its exit status, or None when the deadline passed first and the child
/// was then ended and reaped. On Unix, a child started with [`bounded`] is ended with its whole process group
/// (`kill -KILL`); on Windows every child is ended with its tree (`taskkill /T`, D-2226); every child is ended with
/// `Child::kill`.
pub fn wait_within(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let until = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait().expect("wait for a child") {
            return Some(status);
        }
        let now = Instant::now();
        if now >= until {
            break;
        }
        std::thread::sleep(pause.min(until - now));
        pause = (pause * 2).min(Duration::from_millis(50));
    }
    end(child);
    None
}

/// Waits for `child` as long as it works: its exit status, or None when it stopped working or `wall` passed, and it was
/// then ended as [`wait_within`] ends one. For a program that computes for as long as the machine takes, where only a
/// hang is a failure: a limit in wall time also fails on a machine that is merely busy (D-2277). On Linux it has stopped
/// working when, over a whole stretch of `idle`, it and the processes below it used less than a hundredth of a core and
/// were hardly ever runnable (a process waiting for a busy core is runnable); elsewhere the system does not say so
/// cheaply, and `wall` alone bounds it. conformance/tools/hostcmd.py's `wait_working` is the gate's.
pub fn wait_working(child: &mut Child, idle: Duration, wall: Duration) -> Option<ExitStatus> {
    let until = Instant::now() + wall;
    // reading every process costs some milliseconds: forty looks a stretch, and at most twenty a second
    let every = (idle / 40).clamp(Duration::from_millis(50), Duration::from_secs(1));
    let (mut since, mut start, mut looks, mut runnable, mut looked) = (Instant::now(), activity(child.id()), 0u32, 0u32, Instant::now());
    while Instant::now() < until {
        if let Some(status) = child.try_wait().expect("wait for a child") {
            return Some(status);
        }
        if looked.elapsed() < every {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        looked = Instant::now();
        if let (Some((spent, running)), Some((before, _))) = (activity(child.id()), start) {
            looks += 1;
            runnable += u32::from(running);
            if since.elapsed() >= idle {
                // clock ticks are hundredths of a second, so a hundredth of a core is one tick a second
                if spent.saturating_sub(before) < idle.as_secs().max(1) && runnable * 10 < looks {
                    break;
                }
                (since, start, looks, runnable) = (Instant::now(), Some((spent, running)), 0, 0);
            }
        }
    }
    end(child);
    None
}

/// What Linux's /proc says of process `pid` and those below it: the clock ticks of CPU they have used, and whether one
/// is runnable. None where there is no /proc, or the process has ended.
fn activity(pid: u32) -> Option<(u64, bool)> {
    let mut processes = std::collections::HashMap::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(p) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read(entry.path().join("stat")) else { continue };
        let stat = String::from_utf8_lossy(&stat).into_owned();
        let Some((_, rest)) = stat.rsplit_once(')') else { continue };
        let f: Vec<&str> = rest.split_whitespace().collect();
        if let (Some(Ok(parent)), Some(Ok(user)), Some(Ok(system))) = (f.get(1).map(|x| x.parse::<u32>()), f.get(11).map(|x| x.parse::<u64>()), f.get(12).map(|x| x.parse::<u64>())) {
            processes.insert(p, (parent, user + system, f[0] == "R"));
        }
    }
    processes.get(&pid)?;
    let (mut spent, mut running) = (0, false);
    for p in processes.keys() {
        let mut above = *p;
        // a chain of parents is short; the bound is for one that changes while it is read
        for _ in 0..64 {
            if above == pid {
                spent += processes[p].1;
                running |= processes[p].2;
                break;
            }
            match processes.get(&above) {
                Some((parent, _, _)) => above = *parent,
                None => break,
            }
        }
    }
    Some((spent, running))
}

/// Ends `child` and what it started, and reaps it.
fn end(child: &mut Child) {
    // The child is not yet reaped, so its process ID still names it and any group it leads.
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    // Windows has no group a kill reaches: the child's tree, by parent process, as conformance/tools/gate.py's
    // `run_tree` and soundness_check.py's `stop_tree` end one (`taskkill /T`), so that nothing the child started holds
    // its output, its files or a port past its deadline (D-2226).
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Starts `command` with its standard streams as the caller set them, [`bounded`], and waits for it within `limit`
/// ([`wait_within`]): its exit status, or None when the deadline passed and it was ended.
pub fn status_within(command: &mut Command, limit: Duration) -> Option<ExitStatus> {
    let shown = format!("{command:?}");
    let mut child = bounded(command).spawn().unwrap_or_else(|e| panic!("cannot start {shown}: {e}"));
    wait_within(&mut child, limit)
}

/// Runs `command` as `Command::output` runs it (standard input empty, both output streams captured), [`bounded`],
/// within `limit`. Past the deadline the child is ended and the test fails, naming the command, the limit and what
/// the child had written.
pub fn output_within(command: &mut Command, limit: Duration) -> Output {
    run(command, None, limit)
}

/// As [`output_within`], with `input` written to the child's standard input, which is then closed.
pub fn output_fed_within(command: &mut Command, input: &[u8], limit: Duration) -> Output {
    run(command, Some(input), limit)
}

fn run(command: &mut Command, input: Option<&[u8]>, limit: Duration) -> Output {
    let shown = format!("{command:?}");
    let until = Instant::now() + limit;
    bounded(command)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap_or_else(|e| panic!("cannot start {shown}: {e}"));
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("a piped standard input");
        let input = input.to_vec();
        // a thread of its own, so a child that writes before it has read everything cannot block on a full pipe
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let stdout = Drain::start(child.stdout.take().expect("a piped standard output"));
    let stderr = Drain::start(child.stderr.take().expect("a piped standard error"));
    let status = wait_within(&mut child, until.saturating_duration_since(Instant::now()));
    // the streams end when the child and every process that inherited them have ended
    let streams_until = until.max(Instant::now() + STREAMS_GRACE);
    let closed = stdout.finish(streams_until) & stderr.finish(streams_until);
    let (stdout, stderr) = (stdout.take(), stderr.take());
    let held = if closed { "" } else { "; a process it started still holds its output" };
    match status {
        Some(status) if closed => Output { status, stdout, stderr },
        Some(status) => panic!("{shown} exited ({status}){held}; it wrote:{}", written(&stdout, &stderr)),
        None => panic!("{shown}: no exit within {limit:?}, so it was ended{held}; it wrote:{}", written(&stdout, &stderr)),
    }
}

fn written(stdout: &[u8], stderr: &[u8]) -> String {
    let tail = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes);
        let start = text.char_indices().rev().nth(4000).map_or(0, |(i, _)| i);
        text[start..].to_string()
    };
    format!("\n--- standard output (its end)\n{}\n--- standard error (its end)\n{}", tail(stdout), tail(stderr))
}

/// One of a child's output streams, read to its end on a thread of its own, keeping what has arrived so far.
struct Drain {
    bytes: Arc<Mutex<Vec<u8>>>,
    ended: mpsc::Receiver<()>,
}

impl Drain {
    fn start(mut stream: impl Read + Send + 'static) -> Drain {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (tx, ended) = mpsc::channel();
        let kept = bytes.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => kept.lock().unwrap().extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(());
        });
        Drain { bytes, ended }
    }

    /// Whether the stream reached its end by `until`.
    fn finish(&self, until: Instant) -> bool {
        self.ended.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok()
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes.lock().unwrap())
    }
}

/// Windows's flag for a new process group (`CREATE_NEW_PROCESS_GROUP`), as conformance/tools/hostcmd.py names it.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Prepares `command` for [`stop`]. On Windows the program gets a process group of its own
/// (`CREATE_NEW_PROCESS_GROUP`): a console Ctrl-Break reaches a whole group, and sent to a process that leads none it
/// reaches every process on the console, this test's own among them. Elsewhere `command` is unchanged.
pub fn served(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command
}

/// Asks a program started with [`served`] to stop as an operator asks it (Platform 2.3; X-1232): on Unix with
/// SIGTERM, sent with `kill` as these tests always sent it; on Windows with a console Ctrl-Break to its process group,
/// sent through [`python`] as conformance/tools/hostcmd.py's `shutdown` sends it, since std sends neither. Whether
/// the request was delivered; a program that has already ended is not asked.
pub fn stop(child: &mut Child) -> bool {
    if !matches!(child.try_wait(), Ok(None)) {
        return false;
    }
    let pid = child.id().to_string();
    #[cfg(windows)]
    let mut request = {
        let mut c = Command::new(python());
        c.args(["-I", "-c", "import os, signal, sys; os.kill(int(sys.argv[1]), signal.CTRL_BREAK_EVENT)", &pid]);
        c
    };
    #[cfg(not(windows))]
    let mut request = {
        let mut c = Command::new("kill");
        c.args(["-TERM", &pid]);
        c
    };
    request.stdin(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The programs the tests below start: this test binary again, running only this test, which does what
    /// FORTIS_TESTKIT_PROBE names. Run without it, it does nothing.
    #[test]
    fn probe() {
        let Some(what) = std::env::var_os("FORTIS_TESTKIT_PROBE") else { return };
        match what.to_str().unwrap() {
            "echo" => {
                let mut input = Vec::new();
                std::io::stdin().read_to_end(&mut input).unwrap();
                println!("echo: {}", String::from_utf8_lossy(&input));
                eprintln!("to standard error");
                std::process::exit(3);
            }
            "exit" => std::process::exit(3),
            "compute" => {
                let until = Instant::now() + Duration::from_secs(4);
                while Instant::now() < until {
                    std::hint::black_box((0..10_000u64).sum::<u64>());
                }
                std::process::exit(3)
            }
            "compute-below" => {
                let status = probe_command("compute").stdout(Stdio::null()).status().unwrap();
                std::process::exit(status.code().unwrap_or(1))
            }
            "sleep" => {
                println!("ready");
                std::thread::sleep(Duration::from_secs(30));
            }
            "family" => {
                let grandchild = probe_command("sleep").spawn().unwrap();
                println!("grandchild {}", grandchild.id());
                std::thread::sleep(Duration::from_secs(30));
            }
            other => panic!("no probe {other}"),
        }
    }

    fn probe_command(what: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "process::tests::probe", "--nocapture", "--test-threads=1"]).env("FORTIS_TESTKIT_PROBE", what);
        c
    }

    fn panic_text(result: std::thread::Result<Output>) -> String {
        let e = result.expect_err("the run fails");
        e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("fortis-testkit-process-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn program(&self, dir: &str, name: &str) -> PathBuf {
            let path = self.0.join(dir).join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn python_is_named_by_python_then_found_as_python3_then_python() {
        let folder = Folder::new("python");
        let (first, second) = (folder.0.join("first"), folder.0.join("second"));
        let plain = folder.program("first", "python");
        let three = folder.program("second", "python3");
        let path = || Some(std::env::join_paths([&first, &second]).unwrap());
        // python3 anywhere on PATH comes before python, as the tests always started python3
        assert_eq!(find_python(None, path(), ""), Some(three.clone()));
        assert_eq!(find_python(Some(OsString::new()), path(), ""), Some(three.clone()));
        assert_eq!(find_python(Some("/chosen/python".into()), path(), ""), Some(PathBuf::from("/chosen/python")));
        std::fs::remove_file(&three).unwrap();
        assert_eq!(find_python(None, path(), ""), Some(plain.clone()));
        // Windows's names carry its suffix
        let exe = folder.program("second", "python.exe");
        assert_eq!(find_python(None, path(), ".exe"), Some(exe));
        std::fs::remove_file(&plain).unwrap();
        assert_eq!(find_python(None, path(), ""), None);
        assert_eq!(find_python(None, None, ""), None);
        // a directory by the name is not an interpreter
        std::fs::create_dir_all(first.join("python3")).unwrap();
        assert_eq!(find_python(None, path(), ""), None);
    }

    /// On Unix PATH's search skips a file without an execute bit, as starting `python3` by name did.
    #[cfg(unix)]
    #[test]
    fn a_python_that_cannot_be_run_is_passed_over() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("modes");
        let (first, second) = (folder.0.join("first"), folder.0.join("second"));
        let blocked = folder.program("first", "python3");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
        let usable = folder.program("second", "python3");
        assert_eq!(find_python(None, Some(std::env::join_paths([&first, &second]).unwrap()), ""), Some(usable));
    }

    #[test]
    fn output_within_gives_what_output_gives() {
        let out = output_fed_within(&mut probe_command("echo"), b"fed text", Duration::from_secs(300));
        assert_eq!(out.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&out.stdout).contains("echo: fed text"), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("to standard error"), "{out:?}");
        // standard input is empty, as Command::output leaves it
        let out = output_within(&mut probe_command("echo"), Duration::from_secs(300));
        assert_eq!(out.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&out.stdout).contains("echo: \n"), "{out:?}");
    }

    #[test]
    fn a_child_past_its_deadline_is_ended_and_fails_the_test() {
        let started = Instant::now();
        let text = panic_text(std::panic::catch_unwind(|| output_within(&mut probe_command("sleep"), Duration::from_secs(1))));
        assert!(text.contains("no exit within 1s, so it was ended"), "{text}");
        assert!(text.contains("FORTIS_TESTKIT_PROBE") || text.contains("process::tests::probe"), "the command is named: {text}");
        assert!(started.elapsed() < Duration::from_secs(25), "{:?}", started.elapsed());
    }

    /// The deadline ends the child's whole process group on Unix and its whole tree on Windows (D-2226), so a process
    /// it started no longer holds its output; on another host that process may live on, and the run still ends,
    /// STREAMS_GRACE later.
    #[test]
    fn a_deadline_ends_the_run_even_when_the_child_started_another_process() {
        let started = Instant::now();
        let text = panic_text(std::panic::catch_unwind(|| output_within(&mut probe_command("family"), Duration::from_secs(2))));
        assert!(text.contains("no exit within 2s, so it was ended"), "{text}");
        assert!(started.elapsed() < Duration::from_secs(40), "{:?}", started.elapsed());
        #[cfg(any(unix, windows))]
        assert!(!text.contains("still holds its output"), "{text}");
    }

    #[test]
    fn status_within_gives_the_status_or_none_past_the_deadline() {
        let mut exits = probe_command("exit");
        exits.stdout(Stdio::null());
        assert_eq!(status_within(&mut exits, Duration::from_secs(300)).and_then(|s| s.code()), Some(3));
        let mut sleeps = probe_command("sleep");
        sleeps.stdout(Stdio::null());
        assert_eq!(status_within(&mut sleeps, Duration::from_secs(1)), None);
    }

    /// D-2277: a program that computes for longer than the idle limit is let finish, in itself or in a process below it;
    /// one that sleeps is ended at the idle limit, and one that never ends at the wall limit.
    #[test]
    fn wait_working_tells_a_hang_from_a_long_computation() {
        let wait = |what: &str, idle: u64, wall: u64| {
            let mut child = bounded(probe_command(what).stdout(Stdio::null())).spawn().unwrap();
            let started = Instant::now();
            (wait_working(&mut child, Duration::from_secs(idle), Duration::from_secs(wall)).map(|s| s.code()), started.elapsed())
        };
        assert_eq!(wait("compute", 1, 300).0, Some(Some(3)));
        assert_eq!(wait("compute-below", 1, 300).0, Some(Some(3)));
        let (ended, took) = wait("compute", 60, 1);
        assert!(ended.is_none() && took < Duration::from_secs(4), "{ended:?} after {took:?}");
        if Path::new("/proc/self/stat").exists() {
            let (ended, took) = wait("sleep", 2, 300);
            assert!(ended.is_none() && took < Duration::from_secs(25), "{ended:?} after {took:?}");
        }
    }

    #[test]
    fn stop_asks_a_served_program_to_end() {
        use std::io::BufRead;
        let mut command = probe_command("sleep");
        let mut child = served(&mut command).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().unwrap();
        let lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
        // the program is running, and so can take the request
        for line in lines {
            // libtest writes "test process::tests::probe ... " on the same line first
            if line.unwrap().ends_with("ready") {
                break;
            }
        }
        assert!(stop(&mut child), "the request was delivered");
        let status = wait_within(&mut child, Duration::from_secs(60)).expect("the program ended when asked");
        assert!(!status.success(), "{status}");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(15), "SIGTERM");
        }
        assert!(!stop(&mut child), "an ended program is not asked");
    }
}
