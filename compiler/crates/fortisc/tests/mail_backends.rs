//! X-1419 (Platform 4.7): a program's mailer agrees on every backend. Each row of tests/cases/mail/smtp_programs.json
//! names a program whose constants the harness points at the scripted SMTP server (tests/python/mail_kit/scripted_smtp.py,
//! a process of its own serving the row's scripts in order): `port` at its port and `authority` at the test authority's
//! PEM text. It runs with `SMTP_PASSWORD` set; the program prints what its sends give, and the VM (`fortisc vm
//! --stdout`) and native code (`fortisc build`, then the executable) print exactly the row's lines;
//! tests/python/mail_kit/test_smtp_programs.py checks the interpreter against the same rows.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use fortis_diag::Json;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// The scripted server for one row, which takes its connections in order and then ends.
struct Scripted {
    child: Child,
    _out: BufReader<ChildStdout>,
    port: u16,
}

impl Scripted {
    fn start(name: &str) -> Scripted {
        let mut child = Command::new(fortis_testkit::process::python())
            .arg("-I")
            .arg(root().join("tests/python/mail_kit/scripted_smtp.py"))
            .args(["--program", name])
            .current_dir(root())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the scripted server");
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let port = Json::parse(line.trim()).ok().and_then(|j| j.get("port").and_then(Json::as_i64)).expect("the scripted server's port") as u16;
        Scripted { child, _out: out, port }
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        let _ = self.child.wait();
    }
}

/// A Fortis string literal holding `text`.
fn fortis_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('$', "\\$"))
}

/// The program's source with the scripted server's port in place of its constant `port`, which it must have, and the
/// test authority in place of `"no authority"`, when it has that constant (a program that makes no TLS session has none).
fn prepared(program: &str, port: u16) -> String {
    let src = std::fs::read_to_string(root().join(program)).unwrap();
    let constant = "const port: Int<1..65535> = 2525";
    assert!(src.contains(constant), "{constant} is not in {program}");
    let authority = fortis_text(&std::fs::read_to_string(root().join("tests/fixtures/tls/authority.pem")).unwrap());
    src.replace(constant, &format!("const port: Int<1..65535> = {port}")).replace("\"no authority\"", &authority)
}

/// The lines the program prints on `backend`.
fn printed(backend: &str, name: &str, program: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("fortis-mail-{}-{backend}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(Path::new(program).file_name().unwrap());
    let exe = dir.join("mailer");
    if backend == "native" {
        // the build first, so the server's scripts wait for the program, not for the compiler
        std::fs::write(&path, prepared(program, 2525)).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("build").arg(&path).arg("--out").arg(&exe).current_dir(root()).output().expect("run fortisc build");
        assert!(built.status.success(), "the native build failed: {}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
    }
    let server = Scripted::start(name);
    std::fs::write(&path, prepared(program, server.port)).unwrap();
    let out = if backend == "vm" {
        Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("vm").arg(&path).arg("--stdout").current_dir(root()).env("SMTP_PASSWORD", "s3cret").output().expect("run the program")
    } else {
        let built = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("build").arg(&path).arg("--out").arg(&exe).current_dir(root()).output().expect("run fortisc build");
        assert!(built.status.success(), "the native build failed: {}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));
        Command::new(&exe).current_dir(root()).env("SMTP_PASSWORD", "s3cret").output().expect("run the program")
    };
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{backend}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with("observed: ") && !l.starts_with("=== ") && !l.starts_with("trace:")).map(str::to_string).collect()
}

#[test]
fn every_backend_prints_the_mail_table() {
    let table = Json::parse(&std::fs::read_to_string(root().join("tests/cases/mail/smtp_programs.json")).unwrap()).unwrap();
    for row in table.as_arr().unwrap() {
        let name = row.get("name").and_then(Json::as_str).unwrap();
        let program = row.get("input").and_then(|i| i.get("program")).and_then(Json::as_str).unwrap();
        let want: Vec<String> = row.get("expect").and_then(|e| e.get("printed")).and_then(Json::as_arr).unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
        for backend in ["vm", "native"] {
            assert_eq!(printed(backend, name, program), want, "{name}: {backend}");
        }
    }
}
