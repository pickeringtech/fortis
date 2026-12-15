//! Platform 4.6, 8.3 (v0.3 R6; X-940): a program's client agrees on every backend. Each row of
//! tests/cases/http/client_programs.json names a program whose constants the harness points at the scripted server
//! (tests/python/http_kit/scripted_server.py, a process of its own): `plain` and `secure` at its plain and HTTPS
//! listeners, `authority` at the test authority's PEM text, and `plainByName` and `secureByName`, where it has them, at
//! the same listeners by the host `localhost`. It runs with the proxy variables naming the scripted server's second
//! listener, which no client reads (X-1359). The program prints what its calls give, and the VM
//! (`fortisc vm --stdout`) and native code (`fortisc build`, then the executable) print exactly the row's lines;
//! tests/python/http_kit/test_client_programs.py checks the interpreter against the same rows.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use fortis_diag::Json;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// The scripted server, which stops when its standard input closes.
struct Scripted {
    child: Child,
    stdin: Option<ChildStdin>,
    ports: Json,
}

impl Scripted {
    fn start() -> Scripted {
        let mut child = Command::new(fortis_testkit::process::python())
            .arg("-I")
            .arg(root().join("tests/python/http_kit/scripted_server.py"))
            .current_dir(root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the scripted server");
        let stdin = child.stdin.take();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Scripted { child, stdin, ports: Json::parse(line.trim()).expect("the scripted server's ports") }
    }

    fn port(&self, name: &str) -> i64 {
        self.ports.get(name).and_then(Json::as_i64).unwrap()
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn s<'a>(j: &'a Json, k: &str) -> &'a str {
    j.get(k).and_then(Json::as_str).unwrap_or("")
}

/// A Fortis string literal holding `text`.
fn fortis_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('$', "\\$"))
}

/// The program's source with the scripted server's URLs and authority in place of its constants.
fn prepared(program: &str, server: &Scripted) -> String {
    let mut src = std::fs::read_to_string(root().join(program)).unwrap();
    for (old, new) in [
        ("\"http://scripted.invalid\"".to_string(), format!("\"http://127.0.0.1:{}\"", server.port("http"))),
        ("\"https://scripted.invalid\"".to_string(), format!("\"https://127.0.0.1:{}\"", server.port("https"))),
        ("\"no authority\"".to_string(), fortis_text(&std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap())),
    ] {
        assert!(src.contains(&old), "{old} is not in {program}");
        src = src.replace(&old, &new);
    }
    for name in ["http", "https"] {
        src = src.replace(&format!("\"{name}://by-name.invalid\""), &format!("\"{name}://localhost:{}\"", server.port(name)));
    }
    src
}

/// `command`, with the variables other HTTP clients read a proxy from set to the scripted server's `other` listener.
fn proxied(command: &mut Command, server: &Scripted) -> std::process::Output {
    for name in ["http_proxy", "https_proxy", "all_proxy"] {
        let proxy = format!("http://127.0.0.1:{}", server.port("other"));
        command.env(name, &proxy).env(name.to_uppercase(), &proxy);
    }
    command.env_remove("no_proxy").env_remove("NO_PROXY").output().expect("run the program")
}

/// The lines the program prints on `backend`.
fn printed(backend: &str, program: &str, server: &Scripted) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("fortis-http-client-{}-{backend}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(Path::new(program).file_name().unwrap());
    std::fs::write(&path, prepared(program, server)).unwrap();
    let out = if backend == "vm" {
        proxied(Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("vm").arg(&path).arg("--stdout").current_dir(root()), server)
    } else {
        let exe = dir.join("client");
        let built = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("build").arg(&path).arg("--out").arg(&exe).current_dir(root()).output().expect("run fortisc build");
        assert!(built.status.success(), "the native build failed: {}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
        proxied(Command::new(&exe).current_dir(root()), server)
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{backend}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with("observed: ") && !l.starts_with("=== ") && !l.starts_with("trace:")).map(str::to_string).collect()
}

/// Native `start` (R13; X-941): a test starts the application on loopback and its client's requests reach it,
/// the program's thread answering the server's handlers while it waits; a server no one holds stops at the end of
/// its statement. The interpreter runs the same tests in tests/python/http_kit/test_loopback.py.
#[test]
fn native_start_serves_the_loopback_tests() {
    for (fixture, passed) in [("conformance/programs/r13_loopback_server.ft", 5), ("conformance/programs/http_start_tests.ft", 3), ("conformance/programs/http_tls_served.ft", 3), ("conformance/programs/http_test_secret.ft", 1), ("conformance/programs/http_metrics_per_test.ft", 2), ("conformance/programs/http_cleanup_served.ft", 1), ("conformance/programs/http_pages_forms.ft", 2), ("conformance/programs/http_allowed_hosts_served.ft", 6), ("conformance/programs/v11_upload_forms.ft", 3), ("conformance/programs/v11_download.ft", 2)] {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["native", "--tests", fixture]).current_dir(root()).output().expect("run fortisc native --tests");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains(&format!("observed: {passed} passed, 0 failed")), "{fixture}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// The VM's `start` (X-923) passes the same tests, a server no one holds stopping at the end of its statement
/// (D-1028).
#[test]
fn the_vms_start_serves_the_loopback_tests() {
    for (fixture, passed) in [("conformance/programs/r13_loopback_server.ft", 5), ("conformance/programs/http_start_tests.ft", 3), ("conformance/programs/http_tls_served.ft", 3), ("conformance/programs/http_test_secret.ft", 1), ("conformance/programs/http_metrics_per_test.ft", 2), ("conformance/programs/http_cleanup_served.ft", 1), ("conformance/programs/http_pages_forms.ft", 2), ("conformance/programs/http_allowed_hosts_served.ft", 6), ("conformance/programs/v11_upload_forms.ft", 3), ("conformance/programs/v11_download.ft", 2)] {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["test", fixture]).current_dir(root()).output().expect("run fortisc test");
        let text = String::from_utf8_lossy(&out.stdout);
        let want = format!("{{\"failed\":0,\"kind\":\"test-summary\",\"passed\":{passed},");
        assert!(out.status.success() && text.contains(&want), "{fixture}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// D-1126: a test whose request times out while its handler is still running fails with `http.timeout`, and the run
/// goes on to the next test, on the VM and natively (tests/python/http_kit/test_client_programs.py runs the
/// interpreter, whose runner used to stop there).
#[test]
fn a_request_that_times_out_mid_handler_fails_its_test_and_the_run_goes_on() {
    let fixture = "conformance/programs/http_test_timeout_mid_handler.ft";
    let vm = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["test", fixture]).current_dir(root()).output().expect("run fortisc test");
    let text = format!("{}{}", String::from_utf8_lossy(&vm.stdout), String::from_utf8_lossy(&vm.stderr));
    assert!(text.contains("{\"failed\":1,\"kind\":\"test-summary\",\"passed\":1,") && text.contains("\"actual\":\"failure http.timeout\""), "vm: {text}");
    let native = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["native", "--tests", fixture]).current_dir(root()).output().expect("run fortisc native --tests");
    let text = format!("{}{}", String::from_utf8_lossy(&native.stdout), String::from_utf8_lossy(&native.stderr));
    assert!(text.contains("observed: 1 passed, 1 failed") && text.contains("\"actual\":\"failure http.timeout\""), "native: {text}");
}

#[test]
fn every_backend_prints_the_client_table() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/http/client_programs.json")).unwrap()).unwrap();
    for row in table.as_arr().unwrap() {
        let program = s(row.get("input").unwrap(), "program");
        let want: Vec<String> = row.get("expect").and_then(|e| e.get("printed")).and_then(Json::as_arr).unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
        for backend in ["vm", "native"] {
            let server = Scripted::start(); // a program may print what its second listener counted
            assert_eq!(printed(backend, program, &server), want, "{}: {backend}", s(row, "name"));
        }
    }
}

/// D-2330: `Client()`, a client made from no `Network`, is E-NAM-004 (LR 9.2), and neither compiled backend runs it
/// (tests/python/http_kit/test_client_programs.py runs the interpreter).
#[test]
fn a_client_a_program_constructs_runs_on_no_compiled_backend() {
    for backend in ["vm", "native"] {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args([backend, "tests/fixtures/http/kit_handle_constructed.ft"]).current_dir(root()).output().expect("run fortisc");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success() && text.contains("refused:E-NAM-004") && !text.contains("before"), "{backend}: {text}");
    }
}

/// D-2331: no request supplies a capability to an endpoint, since an endpoint that takes one is refused before anything
/// runs (D-2332, E-HTTP-002; tests/python/http_kit/test_client_programs.py runs the interpreter's command).
#[test]
fn no_request_supplies_a_capability_on_the_vm() {
    let fixture = "conformance/programs/d2332_endpoint_capability_bad.ft";
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(["test", fixture]).current_dir(root()).output().expect("run fortisc test");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && text.contains("E-HTTP-002") && !text.contains("test-result"), "{text}");
}

/// F1: the same complete browser flows as the interpreter, each with a fresh database and filesystem.
#[test]
fn v04_browser_flows_agree_on_both_compiled_backends() {
    for fixture in ["v04_session_pages.ft", "v04_reading_list.ft"] {
        for backend in ["test", "native"] {
            let dir = std::env::temp_dir().join(format!("fortis-v04-browser-{}-{fixture}-{backend}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let mut command = Command::new(env!("CARGO_BIN_EXE_fortisc"));
            command.arg(backend);
            if backend == "native" { command.arg("--tests"); }
            let out = command.arg(root().join("conformance/programs").join(fixture)).current_dir(&dir).output().expect("run browser flow");
            std::fs::remove_dir_all(&dir).unwrap();
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            let summary = if backend == "native" { "observed: 1 passed, 0 failed" } else { "\"failed\":0,\"kind\":\"test-summary\",\"passed\":1," };
            assert!(out.status.success() && text.contains(summary), "{fixture} {backend}: {text}");
        }
    }
}

/// D-2346: an endpoint whose parameter is an authority class of the program's own gets none from a request, on the VM and
/// natively (tests/python/http_kit/test_client_programs.py runs the interpreter).
#[test]
fn no_request_supplies_an_authority_of_the_programs_own() {
    for command in [&["test"][..], &["native", "--tests"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).args(command).arg("tests/fixtures/http/authority_parameters.ft").current_dir(root()).output().expect("run fortisc");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("{\"failed\":0,\"kind\":\"test-summary\",\"passed\":1,"), "{command:?}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}
