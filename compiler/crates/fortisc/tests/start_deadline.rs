//! X-960 (Platform 2.3): a started server's stop ends at its shutdown deadline the same way on every backend. Each row of
//! tests/cases/http/start_deadline.json runs on the VM and natively under a deadline of its own;
//! tests/python/http_kit/test_start_turn.py runs the table on the interpreter. These rows keep a core busy for seconds,
//! so they live in a test binary of their own: cargo runs binaries one at a time, so start_turn.rs's rows never run
//! beside them (D-1160).
use fortis_testkit::Json;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn run(args: &[&std::ffi::OsStr], deadline: Duration, what: &str) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let log = std::env::temp_dir().join(format!("fortis-start-deadline-build-{}-{}.log", std::process::id(), what.replace(['/', ' '], "_")));
    let file = std::fs::File::create(&log).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(args).stdout(Stdio::from(file.try_clone().unwrap())).stderr(Stdio::from(file)).spawn().unwrap();
    let end = Instant::now() + deadline;
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what}: the build passed its deadline: {}", std::fs::read_to_string(&log).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = std::fs::read(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    Output { status, stdout, stderr: vec![] }
}

fn written(dir: &Path, name: &str, source: &str) -> PathBuf {
    let path = dir.join(format!("{name}.ft"));
    std::fs::write(&path, source).unwrap();
    path
}

/// The failure of a request the host refused because the stop had begun, in its access record.
const LATE_POKE: &str = "http.stopping";

/// One row of tests/cases/http/start_deadline.json on one backend: the program under a deadline, a request sent while
/// it computes. Returns its exit code and what it wrote (X-960).
fn deadline_run(mut command: Command, port: u16, within: u64) -> (Option<i32>, String) {
    let log = std::env::temp_dir().join(format!("fortis-start-deadline-{}-{port}.log", std::process::id()));
    let file = std::fs::File::create(&log).unwrap();
    let mut child = command.stdout(Stdio::from(file.try_clone().unwrap())).stderr(Stdio::from(file)).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(within);
    let mut poke = None;
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the stop passed its deadline, and the run its own: {}", std::fs::read_to_string(&log).unwrap_or_default());
        }
        if poke.is_none() {
            if let Ok(mut c) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                use std::io::Write;
                c.write_all(b"GET /hang HTTP/1.1\r\nHost: t\r\n\r\n").unwrap();
                poke = Some(c);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    (status.code(), text)
}

/// X-960: a started server's stop ends at its shutdown deadline the same way on every backend: with a handler still
/// running the process exits 1, with the host's record and one failure line, at once rather than when the handler
/// ends; a handler that ends within it leaves the program to go on. (tests/python/http_kit/test_start_turn.py runs the
/// table on the interpreter.)
#[test]
fn a_stop_ends_at_its_deadline_on_the_vm_and_natively() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = std::env::temp_dir().join(format!("fortis-start-deadline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("http/start_deadline.json") {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let source = row.input.get("source").and_then(Json::as_str).unwrap().replace("PORT", &port.to_string());
        let path = written(&dir, &row.name, &source);
        let bin = dir.join(format!("{}.bin", row.name));
        let built = run(&["build".as_ref(), path.as_os_str(), "--out".as_ref(), bin.as_os_str()], Duration::from_secs(600), &format!("build {}", row.name));
        assert!(built.status.success() && bin.exists(), "{}: {}", row.name, String::from_utf8_lossy(&built.stdout));
        let within = row.expect.get("within_seconds").and_then(Json::as_i64).unwrap() as u64;
        let vm = || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
            c.current_dir(&root).args(["vm".as_ref(), path.as_os_str(), "--stdout".as_ref()]);
            c
        };
        let native = || {
            let mut c = Command::new(&bin);
            c.current_dir(&root);
            c
        };
        let backends: [(&str, &dyn Fn() -> Command); 2] = [("the VM", &vm), ("natively", &native)];
        for (backend, command) in backends {
            // a request the host refused because the stop had begun was read only after the program's seconds of
            // computing, on a loaded machine: the row's case did not happen, so it runs again (up to three times)
            let mut attempt = deadline_run(command(), port, within);
            for _ in 1..3 {
                if !attempt.1.contains(LATE_POKE) {
                    break;
                }
                attempt = deadline_run(command(), port, within);
            }
            let (code, text) = attempt;
            let list = |k: &str| row.expect.get(k).and_then(Json::as_arr).map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>()).unwrap();
            let ok = code == row.expect.get("exit").and_then(Json::as_i64).map(|c| c as i32)
                && list("printed").iter().all(|t| text.contains(t.as_str()))
                && list("not_printed").iter().all(|t| !text.contains(t.as_str()))
                && list("reported").iter().all(|t| text.contains(t.as_str()));
            if !ok {
                failed.push(format!("{} {backend}: exit {code:?}: {text}", row.name));
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
