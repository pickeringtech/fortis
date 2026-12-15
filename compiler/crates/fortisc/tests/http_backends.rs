//! Platform 2.3, 4.1 (v0.3 R1, R5, R10, R11; X-923): every backend serves an `application` alike. Each row of
//! tests/cases/http/serve.json names a program; it is served for real on a loopback port by the VM (`fortisc vm`), by
//! the interpreter (`fortis run`) and natively (`fortisc build`, then the executable), each backend the row is for,
//! and each answers the row's requests with exactly the row's responses (the
//! status, the headers that matter and the body, byte for byte), writes the row's access records and `request.log`
//! records on standard error, and exits 0 when asked to stop (SIGTERM; on Windows a console Ctrl-Break to its own
//! process group, X-1232; fortis_testkit::process). tests/python/http_kit/test_backends.py checks the interpreter
//! against the same table without a toolchain build, and its comment says what a row holds. No text a row's `absent`
//! lists (a key, a token) is in any byte the program writes: either output stream, or any response (R9, R19).
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use fortis_diag::Json;
use fortis_testkit::process;

const GENERATED: &str = "<generated>";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn s<'a>(j: &'a Json, k: &str) -> &'a str {
    j.get(k).and_then(Json::as_str).unwrap_or("")
}

/// A port no listener holds now, drawn from 20000 to 32767, below the range the operating system lends outgoing
/// connections (from 32768 on Linux, 49152 on macOS), so the many connections of gates sharing a machine do not take
/// it before the program binds it (D-1041); tests/python/http_kit/test_backends.py draws the same way. Another harness
/// may still draw it: `serve` then tries a fresh one.
fn free_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    for _ in 0..500 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(Instant::now().elapsed().as_nanos() ^ std::process::id() as u128);
        let port = 20000 + (h.finish() % 12768) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port from 20000 to 32767");
}

const PORT_UNAVAILABLE: &str = "runtime.port_unavailable";
const ATTEMPTS: usize = 5;

/// `pid` and every process below it (Linux's /proc).
fn family(pid: u32) -> Vec<u32> {
    let (mut out, mut todo) = (Vec::new(), vec![pid]);
    while let Some(p) = todo.pop() {
        out.push(p);
        for tid in std::fs::read_dir(format!("/proc/{p}/task")).into_iter().flatten().flatten() {
            let children = std::fs::read_to_string(tid.path().join("children")).unwrap_or_default();
            todo.extend(children.split_whitespace().filter_map(|c| c.parse::<u32>().ok()));
        }
    }
    out
}

/// Whether one of the `listeners` (lsof's `-Fp` lines, `pPID`) is process `pid` or one below it, by `processes` (ps's
/// `pid ppid` lines).
fn below(pid: u32, listeners: &str, processes: &str) -> bool {
    let parent: std::collections::HashMap<u32, u32> = processes
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace().map(str::parse);
            Some((f.next()?.ok()?, f.next()?.ok()?))
        })
        .collect();
    listeners.lines().filter_map(|l| l.strip_prefix('p')?.parse::<u32>().ok()).any(|mut p| {
        let mut seen = Vec::new();
        while p != pid && !seen.contains(&p) {
            seen.push(p);
            match parent.get(&p) {
                Some(above) => p = *above,
                None => return false,
            }
        }
        p == pid
    })
}

/// Whether process `pid`, or one below it, holds a listening TCP socket on `port`, as Linux's /proc says, or macOS's
/// lsof and ps: so the harness talks to the row's program and never to another process that took the port (D-1041,
/// D-2274). None where the system has neither, and the harness then trusts any listener; the Python harness's
/// `listening` is the same.
fn listening(pid: u32, port: u16) -> Option<bool> {
    if cfg!(target_os = "macos") {
        let text = |program: &str, args: &[&str]| Command::new(program).args(args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let listeners = text("/usr/sbin/lsof", &["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fp"])?;
        return Some(below(pid, &listeners, &text("/bin/ps", &["-A", "-o", "pid=,ppid="])?));
    }
    if !Path::new("/proc/net").is_dir() {
        return None;
    }
    let mut inodes = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for line in std::fs::read_to_string(table).unwrap_or_default().lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let local = f.get(1).and_then(|a| a.rsplit_once(':')).and_then(|(_, p)| u16::from_str_radix(p, 16).ok());
            if f.len() > 9 && f[3] == "0A" && local == Some(port) {
                inodes.push(format!("socket:[{}]", f[9]));
            }
        }
    }
    let open = |p: u32| -> Vec<PathBuf> { std::fs::read_dir(format!("/proc/{p}/fd")).into_iter().flatten().flatten().filter_map(|fd| std::fs::read_link(fd.path()).ok()).collect() };
    // a program just started still shows its parent's files for a moment on some kernels (6.10), until its exec has closed
    // them: a listener this process holds is never the program's (D-2280)
    if pid != std::process::id() {
        let ours = open(std::process::id());
        inodes.retain(|i| !ours.iter().any(|o| Path::new(i) == o));
    }
    Some(!inodes.is_empty() && family(pid).into_iter().any(|p| open(p).iter().any(|l| inodes.iter().any(|i| Path::new(i) == l))))
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

/// A request over HTTPS (X-942), through fortis-runtime's client trusting the test authority: the answer, and its
/// headers and body as text.
fn send_tls(port: u16, req: &Json) -> (Answer, String) {
    use fortis_runtime::client;
    let mut settings = client::Settings::server(port, true);
    settings.trust.push(std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap());
    let headers: Vec<(String, String)> = match req.get("headers") {
        Some(Json::Obj(hs)) => hs.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
        _ => vec![],
    };
    let r = client::request(&settings, s(req, "method"), s(req, "target"), &headers, s(req, "body")).unwrap_or_else(|e| panic!("an HTTPS request failed: {e:?}"));
    let text = r.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect::<String>() + &r.body;
    let headers = r.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    (Answer { status: r.status, headers, body: r.body }, text)
}

fn send(port: u16, req: &Json, tls: bool) -> (Answer, String) {
    if tls {
        return send_tls(port, req);
    }
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let body = s(req, "body");
    let mut head = format!("{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n", s(req, "method"), s(req, "target"), body.len());
    if let Some(Json::Obj(hs)) = req.get("headers") {
        for (k, v) in hs {
            head.push_str(&format!("{k}: {}\r\n", v.as_str().unwrap_or("")));
        }
    }
    head.push_str("\r\n");
    c.write_all(head.as_bytes()).unwrap();
    c.write_all(body.as_bytes()).unwrap();
    let mut raw = Vec::new();
    let _ = c.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    (Answer { status, headers, body: body.to_string() }, text.clone())
}

fn wait(child: &mut Child, limit: Duration) -> Option<i32> {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if let Ok(Some(st)) = child.try_wait() {
            return st.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// What a backend did: the answers, the exit status after SIGTERM, the JSON records it wrote to standard error,
/// everything it wrote (both output streams and every response, whole), and how long it took to exit after SIGTERM.
type Served = (Vec<Answer>, Option<i32>, Vec<Json>, String, Duration);

/// Send a request a row holds (`"hold": true`) and leave it running: its connection stays open, its answer is never
/// read, and the harness goes on once the handler has written a `request.log` record naming the request (D-1038), or,
/// with `"until": "access"`, once the host has written its access record, which it writes as the answer is made and
/// before any byte of it is sent, so a stop never starts before the answer has begun however loaded the machine is
/// (D-2558).
fn hold(port: u16, req: &Json, err_path: &Path) -> TcpStream {
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let id = req.get("headers").and_then(|h| h.get("X-Request-Id")).and_then(Json::as_str).unwrap_or("").to_string();
    let kind = if s(req, "until") == "access" { "access" } else { "log" };
    let head = format!("{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\nX-Request-Id: {id}\r\n\r\n", s(req, "method"), s(req, "target"));
    c.write_all(head.as_bytes()).unwrap();
    // a loaded machine may take seconds to make a large answer
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let err = std::fs::read_to_string(err_path).unwrap_or_default();
        if err.lines().filter(|l| l.starts_with('{')).filter_map(|l| Json::parse(l).ok()).any(|r| s(&r, "kind") == kind && s(&r, "request") == id) {
            return c;
        }
        assert!(Instant::now() < until, "the held request {id} never reached its {kind} record");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A package's directory, copied.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// What a client gave, the exit status after SIGTERM, the JSON records on standard error, both output streams, and
/// how long the program took to exit after SIGTERM.
type Run<T> = (T, Option<i32>, Vec<Json>, String, Duration);

/// The client that sends a serve.json row's requests: their answers and their text, and the connections of the
/// requests it holds (`hold`), which stay open until the program has exited.
fn requests(input: &Json) -> impl FnMut(u16, &Path) -> ((Vec<Answer>, Vec<String>), Vec<TcpStream>) + '_ {
    let tls = input.get("tls").and_then(Json::as_bool).unwrap_or(false);
    move |port, err_path| {
        let (mut answers, mut raw, mut held) = (Vec::new(), Vec::new(), Vec::new());
        for r in input.get("requests").and_then(Json::as_arr).unwrap() {
            if matches!(r.get("hold"), Some(Json::Bool(true))) {
                held.push(hold(port, r, err_path));
            } else {
                let (a, text) = send(port, r, tls);
                answers.push(a);
                raw.push(text);
            }
        }
        ((answers, raw), held)
    }
}

/// A row's run as `check` judges it: the client's text joins what the program wrote.
fn served(run: Run<(Vec<Answer>, Vec<String>)>) -> Served {
    let ((answers, raw), code, records, written, took) = run;
    let written = std::iter::once(written).chain(raw).collect::<Vec<_>>().join("\n");
    (answers, code, records, written, took)
}

/// `serve_once` on a fresh port, again when the program could not bind the one it was given (D-1041): whatever
/// answered on that port then was not the row's program, so nothing it answered is judged.
fn serve(command: &[String], input: &Json, tag: &str) -> Served {
    served(serve_with(command, input, tag, requests(input)))
}

/// Serve the row's program on `port` and send its requests (`serve_with_once`); None when the program could not bind
/// the port.
fn serve_once(command: &[String], input: &Json, tag: &str, port: u16) -> Option<Served> {
    serve_with_once(command, input, tag, port, &mut requests(input)).map(served)
}

/// `serve_with_once` on fresh ports, as `serve` (D-1041), with any client: the boundary corpus's raw and TLS
/// connections (X-945) as a row's requests.
fn serve_with<T>(command: &[String], input: &Json, tag: &str, mut client: impl FnMut(u16, &Path) -> (T, Vec<TcpStream>)) -> Run<T> {
    for _ in 0..ATTEMPTS {
        if let Some(run) = serve_with_once(command, input, tag, free_port(), &mut client) {
            return run;
        }
    }
    panic!("{tag}: the program could not bind any of {ATTEMPTS} free ports");
}

/// Serve the row's program with `command` on `port`, let `client` talk to it once the program itself listens there
/// (given the port and the path of the program's standard error), and ask it to stop (`process::stop`: SIGTERM, or a
/// console Ctrl-Break on Windows). Natively (`command` empty) the program is built first and its executable serves.
/// The connections the client hands back stay open until the program has exited. None when the program could not
/// bind the port.
fn serve_with_once<T>(command: &[String], input: &Json, tag: &str, port: u16, client: &mut dyn FnMut(u16, &Path) -> (T, Vec<TcpStream>)) -> Option<Run<T>> {
    // a package (D-1056): its directory, and the module whose text holds the `run` call
    let package = input.get("package").and_then(Json::as_str);
    let entry_name = package.map(|p| format!("{p}/{}", s(input, "entry")));
    let program = entry_name.as_deref().unwrap_or_else(|| s(input, "program"));
    let src = std::fs::read_to_string(root().join(program)).unwrap();
    let run = s(input, "run");
    assert!(src.contains(run), "`{run}` is not in {program}");
    let served = match input.get("served").and_then(Json::as_str) {
        Some(text) => text.replace("{port}", &port.to_string()),
        None => run.replacen("(network, ", &format!("(network, port: {port}, "), 1),
    };
    let mut src = src.replace(run, &served);
    for pair in input.get("replace").and_then(Json::as_arr).map(|v| v.as_slice()).unwrap_or(&[]) {
        let (old, new) = (pair.as_arr().unwrap()[0].as_str().unwrap(), pair.as_arr().unwrap()[1].as_str().unwrap());
        assert!(src.contains(old), "`{old}` is not in {program}");
        src = src.replace(old, &new.replace("{port}", &port.to_string()));
    }
    let dir = std::env::temp_dir().join(format!("fortis-http-backends-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = match package {
        Some(p) => {
            let to = dir.join(Path::new(p).file_name().unwrap());
            copy_tree(&root().join(p), &to);
            std::fs::write(to.join(s(input, "entry")), src).unwrap();
            to
        }
        None => {
            let path = dir.join(Path::new(program).file_name().unwrap());
            std::fs::write(&path, src).unwrap();
            path
        }
    };
    let err_path = dir.join("stderr.txt");
    let out_path = dir.join("stdout.txt");
    let mut cmd = if command.is_empty() {
        let exe = dir.join("served");
        // one build of a crate at a time in this process: the crate's files are build/native-build/fb_<stem> (D-2247)
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let lock = crate_lock(&stem);
        let held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let built = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("build").arg(&path).arg("--out").arg(&exe).current_dir(root()).output().expect("run fortisc build");
        drop(held);
        assert!(built.status.success(), "{tag}: the native build failed: {}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
        Command::new(&exe)
    } else {
        let mut c = Command::new(&command[0]);
        c.args(&command[1..]).arg(&path);
        c
    };
    cmd.current_dir(root());
    cmd.stdout(std::fs::File::create(&out_path).unwrap()).stderr(std::fs::File::create(&err_path).unwrap());
    if let Some(Json::Obj(vars)) = input.get("environment") {
        for (k, v) in vars {
            cmd.env(k, v.as_str().unwrap_or(""));
        }
    }
    let mut child = process::served(&mut cmd).spawn().expect("start the backend");
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        // the program's own listener, where the system can say whose a listener is; else any
        if listening(child.id(), port) != Some(false) && TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        if let Ok(Some(st)) = child.try_wait() {
            let early = std::fs::read_to_string(&err_path).unwrap_or_default() + &std::fs::read_to_string(&out_path).unwrap_or_default();
            if early.contains(PORT_UNAVAILABLE) {
                let _ = std::fs::remove_dir_all(&dir);
                return None;
            }
            panic!("{tag}: the program ended ({st}) before it served: {early}");
        }
        if Instant::now() > until {
            let _ = child.kill();
            panic!("{tag}: the program never bound its port");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // a client that fails is judged once the program's own records say whether it held the port
    let sent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| client(port, &err_path)));
    process::stop(&mut child);
    let stopping = Instant::now();
    let code = wait(&mut child, Duration::from_secs(60));
    let took = stopping.elapsed();
    let sent = sent.map(|(given, held)| {
        drop(held);
        given
    });
    let err = std::fs::read_to_string(&err_path).unwrap_or_default();
    let records = err.lines().filter(|l| l.starts_with('{')).filter_map(|l| Json::parse(l).ok()).collect();
    let out = std::fs::read_to_string(&out_path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    // another process held the port, and the answers were not the program's
    if err.contains(PORT_UNAVAILABLE) || out.contains(PORT_UNAVAILABLE) {
        return None;
    }
    match sent {
        Ok(given) => Some((given, code, records, [out, err].join("\n"), took)),
        Err(e) => std::panic::resume_unwind(e),
    }
}

fn generated(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// fortis-runtime's relay ends the process this long after the deadline (`DEADLINE_GRACE`).
const GRACE: Duration = Duration::from_millis(200);
/// What a loaded machine may take to finish the exit, below the 60 s the harness waits for it, so a process that
/// never exits still fails (D-1040).
const MARGIN: Duration = Duration::from_secs(40);

/// When a process whose request is still running at its shutdown deadline (`1s`, `500ms`) exits after SIGTERM: not
/// before the deadline, and by the deadline, the grace and the margin (D-1038, D-1040); tests/python/http_kit/
/// test_backends.py's `exit_window` is the same.
fn exit_window(deadline: &str) -> (Duration, Duration) {
    let d = match deadline.strip_suffix("ms") {
        Some(ms) => Duration::from_millis(ms.parse().unwrap()),
        None => Duration::from_secs(deadline.trim_end_matches('s').parse().unwrap()),
    };
    (d, d + GRACE + MARGIN)
}

fn check(tag: &str, expect: &Json, (answers, code, records, written, took): Served) {
    assert_eq!(code, expect.get("exit").and_then(Json::as_i64).map(|c| c as i32), "{tag}: the exit status after SIGTERM");
    // a request still running at the deadline: the process exits then, not when its handler returns (D-1038)
    if let Some(deadline) = expect.get("exits_at_deadline").and_then(Json::as_str) {
        let (low, high) = exit_window(deadline);
        assert!(took >= low && took < high, "{tag}: the process took {took:?} to exit after SIGTERM, outside {low:?}..{high:?}");
    }
    let want = expect.get("responses").and_then(Json::as_arr).unwrap();
    assert_eq!(answers.len(), want.len(), "{tag}");
    for (i, (have, want)) in answers.iter().zip(want).enumerate() {
        let at = format!("{tag}: request {i}");
        assert_eq!(have.status as i64, want.get("status").and_then(Json::as_i64).unwrap(), "{at}: {}", have.body);
        if let Some(Json::Obj(hs)) = want.get("headers") {
            for (k, v) in hs {
                let got = have.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
                match v.as_str() {
                    Some(GENERATED) => assert!(got.is_some_and(generated), "{at}: {k} is {got:?}"),
                    Some(v) => assert_eq!(got, Some(v), "{at}: {k}"),
                    None => assert_eq!(got, None, "{at}: {k}"),
                }
            }
        }
        if let Some(b) = want.get("body").and_then(Json::as_str) {
            assert_eq!(have.body, b, "{at}");
        }
        for line in want.get("lines").and_then(Json::as_arr).map(|v| v.as_slice()).unwrap_or(&[]) {
            let line = line.as_str().unwrap();
            assert!(have.body.lines().any(|l| l == line), "{at}: no line `{line}` in\n{}", have.body);
        }
    }
    let access: Vec<Json> = records
        .iter()
        .filter(|r| s(r, "kind") == "access")
        .map(|r| {
            let id = s(r, "request");
            Json::Arr(vec![Json::str(if generated(id) { GENERATED } else { id }), Json::str(s(r, "route")), r.get("status").cloned().unwrap_or(Json::Null)])
        })
        .collect();
    assert_eq!(Json::Arr(access).to_line(), expect.get("access").unwrap().to_line(), "{tag}: the access records");
    let logs: Vec<Json> = records
        .iter()
        .filter(|r| s(r, "kind") == "log" && r.get("request").is_some())
        .map(|r| Json::Arr(vec![Json::str(s(r, "message")), Json::str(s(r, "request")), Json::str(s(r, "route")), r.get("fields").cloned().unwrap_or(Json::Obj(Default::default()))]))
        .collect();
    assert_eq!(Json::Arr(logs).to_line(), expect.get("logs").unwrap().to_line(), "{tag}: the request's log records");
    for text in expect.get("absent").and_then(Json::as_arr).map(|v| v.as_slice()).unwrap_or(&[]) {
        assert!(!written.contains(text.as_str().unwrap()), "{tag}: a secret the row lists is in what the program wrote");
    }
    // what the program must write: the state's cleanup record once it has stopped (Platform 2.3; D-1125)
    for text in expect.get("present").and_then(Json::as_arr).map(|v| v.as_slice()).unwrap_or(&[]) {
        assert!(written.contains(text.as_str().unwrap()), "{tag}: the program never wrote {text:?}");
    }
}

/// The lock a native build of crate `stem` holds in this process: `fortisc build` keeps a crate's generated files,
/// stamp and executable in one directory, so two rows, or two tests, building one program at once race there.
fn crate_lock(stem: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>> = std::sync::OnceLock::new();
    LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).entry(stem.to_string()).or_default().clone()
}

/// The native crate a row's program builds (`fortisc build` names it after the program file's or package's stem).
fn crate_of(row: &Json) -> String {
    let input = row.get("input").unwrap();
    let program = input.get("package").and_then(Json::as_str).unwrap_or_else(|| s(input, "program"));
    Path::new(program).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Run `each` over `rows`, up to six rows at once (D-2247: the table's rows ran one after another, about 15 s each, for
/// five minutes). A row serves in a temporary directory of its own on ports of its own; the rows that build one native
/// crate run on one thread, in the table's order, as every row did before. Every row runs; the test fails with each
/// failing row's message.
fn rows_at_once<'r>(rows: Vec<&'r Json>, each: impl Fn(&'r Json) + Sync) {
    let mut groups: Vec<(String, Vec<&'r Json>)> = Vec::new();
    for row in rows {
        let key = crate_of(row);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => g.push(row),
            None => groups.push((key, vec![row])),
        }
    }
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get()).min(6).min(groups.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| loop {
                let g = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some((_, rows)) = groups.get(g) else { break };
                for row in rows {
                    if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| each(row))) {
                        let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|m| m.to_string())).unwrap_or_default();
                        failures.lock().unwrap().push(format!("{}: {why}", s(row, "name")));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{} rows failed:\n{}", failures.len(), failures.join("\n"));
}

/// Each backend and the command that serves a program (natively, none: the program is built, then run).
fn backends() -> Vec<(&'static str, Vec<String>)> {
    let interpreter = vec![process::python().to_string_lossy().into_owned(), "-I".into(), root().join("bin/fortis").to_string_lossy().into_owned(), "run".into()];
    vec![("vm", vec![env!("CARGO_BIN_EXE_fortisc").to_string(), "vm".into()]), ("interpreter", interpreter), ("native", vec![])]
}

/// Whether a row runs on a backend: every backend, unless its input names the ones it is for (`backends`).
fn runs_on(row: &Json, backend: &str) -> bool {
    match row.get("input").and_then(|i| i.get("backends")).and_then(Json::as_arr) {
        Some(names) => names.iter().any(|n| n.as_str() == Some(backend)),
        None => true,
    }
}

/// A TLS connection as the corpus's stream (a row with `tls`, X-945).
struct Tls(fortis_runtime::client::TlsStream);

impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Tls {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl fortis_testkit::corpus::Stream for Tls {
    fn shutdown_write(&mut self) -> std::io::Result<()> {
        self.0.shutdown_write()
    }

    fn set_read_timeout(&self, t: Option<Duration>) -> std::io::Result<()> {
        self.0.set_read_timeout(t)
    }
}

/// The release check's item 7 (Platform 4.2; PLAT-08-04; X-945): each row of tests/cases/http/boundary.json with a
/// program is served by each backend it is for, which answers every malformed request of the row's connections with
/// the row's 4xx problems (fortis_testkit::corpus sends them and reads the answers), writes the row's access records,
/// and, still serving afterwards, exits 0 on SIGTERM. The rows with `settings` are the host's alone
/// (fortis-runtime/tests/server.rs).
#[test]
fn every_backend_holds_the_boundary() {
    use fortis_testkit::corpus;
    // the upload corpus's rows are served the same way (Platform 4.2, Uploads; X-1408)
    let tables: Vec<Json> = ["boundary", "uploads"].iter().map(|t| Json::parse(&std::fs::read_to_string(root().join(format!("tests/cases/http/{t}.json"))).unwrap()).unwrap()).collect();
    let rows: Vec<&Json> = tables.iter().flat_map(|t| t.as_arr().unwrap()).filter(|row| row.get("input").unwrap().get("program").is_some()).collect();
    rows_at_once(rows, |row| {
        let input = row.get("input").unwrap();
        let expect = row.get("expect").unwrap();
        let tls = input.get("tls").and_then(Json::as_bool).unwrap_or(false);
        let authority = std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap();
        for (backend, command) in backends().into_iter().filter(|(b, _)| runs_on(row, b)) {
            let tag = format!("{}-{backend}", s(row, "name"));
            let (seen, code, records, _, _) = serve_with(&command, input, &tag, |port, _| {
                let (connections, wanted) = (input.get("connections").unwrap(), expect.get("connections").unwrap());
                let seen = if tls {
                    let connect = || Box::new(Tls(fortis_runtime::client::tls_stream(port, &authority).expect("a TLS connection"))) as Box<dyn corpus::Stream>;
                    corpus::converse_with(&connect, connections, wanted)
                } else {
                    corpus::converse(port, connections, wanted)
                };
                (seen, Vec::new())
            });
            corpus::check(&tag, input, expect, &seen, &records);
            assert_eq!(code, expect.get("exit").and_then(Json::as_i64).map(|c| c as i32), "{tag}: the exit status after SIGTERM");
        }
    });
}

#[test]
fn a_listener_is_the_programs_when_it_or_a_process_above_it_is() {
    let processes = "    1     0\n  500     1\n  501   500\n  502   501\n  900     1\n";
    for (listeners, ours) in [("p500\nf3\n", true), ("p502\nf7\n", true), ("p900\nf3\n", false), ("p900\nf3\np501\nf4\n", true), ("", false), ("p77\nf3\n", false)] {
        assert_eq!(below(500, listeners, processes), ours, "{listeners:?}");
    }
}

/// D-2280: a program that shows the harness's own listener among its files, as one just started may, does not listen: here
/// it is given the listener as its standard input.
#[cfg(target_os = "linux")]
#[test]
fn the_harnesss_own_listener_is_never_the_programs() {
    let holder = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = holder.local_addr().unwrap().port();
    let given = std::os::fd::OwnedFd::from(holder.try_clone().unwrap());
    let mut child = Command::new("sleep").arg("60").stdin(given).spawn().unwrap();
    let seen = (listening(child.id(), port), listening(std::process::id(), port));
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen, (Some(false), Some(true)));
}

/// D-1041: a port another process holds is never judged as the program's, on the VM as on the interpreter (the
/// Python harness's `Ports` tests); `serve` then draws another.
#[test]
fn a_port_another_process_holds_is_not_the_programs() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http/serve.json")).unwrap()).unwrap();
    let row = table.as_arr().unwrap().iter().find(|r| s(r, "name") == "tally").unwrap();
    // another process's listener on the port, which closes every connection it is sent: the harness reaches it, not
    // the program, and must not judge what it answers. It listens on the address the program binds (loopback). Only
    // Linux also refuses a specific address while another socket listens on the wildcard: BSD's rules (macOS's) let
    // the more specific socket bind, with the SO_REUSEADDR that Rust's listeners set on POSIX, and on Windows a wildcard
    // listener without SO_EXCLUSIVEADDRUSE keeps no specific bind out either, so the wildcard holds the port on Linux
    // alone (D-2222; tests/python/http_kit/test_server.py's D-2210)
    let holders: &[&str] = if cfg!(any(target_os = "linux", target_os = "android")) { &["127.0.0.1", "0.0.0.0"] } else { &["127.0.0.1"] };
    for (i, address) in holders.iter().enumerate() {
        let holder = TcpListener::bind((*address, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in holder.incoming() {
                drop(c);
            }
        });
        if let Some(ours) = listening(std::process::id(), port) {
            assert!(ours, "this process's listener is its own");
        }
        let vm = vec![env!("CARGO_BIN_EXE_fortisc").to_string(), "vm".into()];
        assert!(serve_once(&vm, row.get("input").unwrap(), &format!("taken-vm-{i}"), port).is_none(), "{address}");
    }
    for p in (0..20).map(|_| free_port()) {
        assert!((20000..=32767).contains(&p), "{p}");
    }
}

#[test]
fn every_backend_answers_the_table() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http/serve.json")).unwrap()).unwrap();
    for row in table.as_arr().unwrap() {
        if let Some(deadline) = row.get("expect").and_then(|e| e.get("exits_at_deadline")).and_then(Json::as_str) {
            let program = s(row.get("input").unwrap(), "program");
            let src = std::fs::read_to_string(root().join(program)).unwrap();
            assert!(src.contains(&format!("shutdownDeadline: {deadline}")), "{program} does not declare the row's deadline {deadline}");
        }
    }
    rows_at_once(table.as_arr().unwrap().iter().collect(), |row| {
        for (backend, command) in backends().into_iter().filter(|(b, _)| runs_on(row, b)) {
            let tag = format!("{}-{backend}", s(row, "name"));
            check(&tag, row.get("expect").unwrap(), serve(&command, row.get("input").unwrap(), &tag));
        }
    });
}

/// D-2247: the rows that build one native crate share a group, in the table's order; every row of each table is in
/// exactly one group.
#[test]
fn rows_that_build_one_crate_run_in_turn() {
    for table in ["serve.json", "boundary.json"] {
        let rows = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http").join(table)).unwrap()).unwrap();
        let rows: Vec<&Json> = rows.as_arr().unwrap().iter().filter(|r| table == "serve.json" || r.get("input").unwrap().get("program").is_some()).collect();
        let seen = std::sync::Mutex::new(Vec::new());
        rows_at_once(rows.clone(), |row| seen.lock().unwrap().push((crate_of(row), s(row, "name").to_string())));
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), rows.len(), "{table}");
        for (key, _) in &seen {
            let order: Vec<&String> = seen.iter().filter(|(k, _)| k == key).map(|(_, n)| n).collect();
            let want: Vec<String> = rows.iter().filter(|r| crate_of(r) == *key).map(|r| s(r, "name").to_string()).collect();
            assert_eq!(order, want.iter().collect::<Vec<_>>(), "{table}: {key}");
        }
    }
    assert_eq!(crate_of(&Json::parse(r#"{"input": {"package": "tests/fixtures/http/shop", "entry": "src/main.ft"}}"#).unwrap()), "shop");
    assert_eq!(crate_of(&Json::parse(r#"{"input": {"program": "conformance/programs/http_serve_ok.ft"}}"#).unwrap()), "http_serve_ok");
}

/// v0.5 K1: method failure mapping and refined secret fields through real listeners.
#[test]
fn method_aspects_and_refined_secret_forms() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http/serve.json")).unwrap()).unwrap();
    let row = table.as_arr().unwrap().iter().find(|r| s(r, "name") == "method_aspect_and_refined_secret_form").unwrap();
    for (backend, command) in backends() {
        let tag = format!("k1-{backend}");
        check(&tag, row.get("expect").unwrap(), serve(&command, row.get("input").unwrap(), &tag));
    }
}

/// Platform 5.5 (jobs and schedules; v1.1, X-1410): a served application runs its jobs by itself on every backend.
/// conformance/programs/jobs_served_ok.ft is served for real; two orders enqueue a receipt each, of which the first
/// is sent and the second refused, to retry an hour later; its every-second schedule runs; `/metrics` counts the runs
/// under the label `name`. Asked to stop, the program drops the waiting retry with a `job.dropped` record and exits 0.
/// The waits are for records, each with a deadline a loaded machine meets, never a sleep.
#[test]
fn every_backend_runs_the_jobs_it_serves() {
    let input = Json::parse(r#"{"program": "conformance/programs/jobs_served_ok.ft", "run": "Orders.run(network, clock, state: Shop())", "served": "Orders.run(network, clock, port: {port}, state: Shop())"}"#).unwrap();
    let record = |l: &str| Json::parse(l).ok();
    let has = |err: &Path, wanted: &dyn Fn(&Json) -> bool| std::fs::read_to_string(err).unwrap_or_default().lines().filter_map(record).any(|r| wanted(&r));
    let input = &input;
    {
        for (backend, command) in backends() {
            let tag = format!("jobs-{backend}");
            let (metrics, code, records, written, _) = serve_with(&command, input, &tag, |port, err| {
                for (id, order) in [("j1", 3), ("j2", 7)] {
                    let req = Json::parse(&format!(r#"{{"method": "POST", "target": "/orders", "headers": {{"X-Request-Id": "{id}", "Content-Type": "application/json"}}, "body": "{{\"order\":{order}}}"}}"#)).unwrap();
                    let (answer, _) = send(port, &req, false);
                    assert_eq!(answer.status, 201, "{tag}: an order is answered 201 once its receipt is enqueued");
                }
                let job = |outcome: &'static str, trigger: &'static str| move |r: &Json| s(r, "kind") == "job" && s(r, "outcome") == outcome && s(r, "trigger") == trigger;
                let until = Instant::now() + Duration::from_secs(60);
                while !(has(err, &job("succeeded", "queue")) && has(err, &job("retrying", "queue")) && has(err, &job("succeeded", "schedule"))) {
                    assert!(Instant::now() < until, "{tag}: the runs' records did not come within the deadline: {}", std::fs::read_to_string(err).unwrap_or_default());
                    std::thread::sleep(Duration::from_millis(20));
                }
                let req = Json::parse(r#"{"method": "GET", "target": "/metrics", "headers": {"X-Request-Id": "j3"}}"#).unwrap();
                (send(port, &req, false).0.body, vec![])
            });
            assert_eq!(code, Some(0), "{tag}: a stop with a run waiting to retry exits 0: {written}");
            assert!(metrics.contains("job_runs_total{name=\"main.Shop.sendReceipt\",outcome=\"succeeded\"} 1"), "{tag}: {metrics}");
            assert!(metrics.contains("job_runs_total{name=\"main.Shop.sendReceipt\",outcome=\"retrying\"} 1"), "{tag}: {metrics}");
            assert!(metrics.contains("# TYPE jobs_waiting gauge"), "{tag}: {metrics}");
            let receipt = records.iter().find(|r| s(r, "kind") == "job" && s(r, "outcome") == "succeeded" && s(r, "trigger") == "queue").expect("the sent receipt's record");
            assert_eq!((s(receipt, "job"), receipt.get("attempt").and_then(Json::as_i64)), ("main.Shop.sendReceipt", Some(1)), "{tag}");
            assert_eq!(s(receipt, "run").len(), 32, "{tag}: a run's ID is 32 hexadecimal digits");
            let refused = records.iter().find(|r| s(r, "kind") == "job" && s(r, "outcome") == "retrying").expect("the refused receipt's record");
            assert_eq!((s(refused, "failure"), s(refused, "retry")), ("mail.refused", "3600"), "{tag}");
            let logged = records.iter().find(|r| s(r, "kind") == "log" && s(r, "message") == "sending").expect("the run's log record");
            assert_eq!(s(logged, "job"), "main.Shop.sendReceipt", "{tag}: a run's logger names its job");
            let dropped = records.iter().find(|r| s(r, "kind") == "log" && s(r, "level") == "warn" && s(r, "job") == "main.Shop.sendReceipt").expect("the job.dropped record");
            let fields = dropped.get("fields").unwrap();
            assert_eq!((s(fields, "reason"), s(fields, "count")), ("job.dropped", "1"), "{tag}");
        }
    }
}
