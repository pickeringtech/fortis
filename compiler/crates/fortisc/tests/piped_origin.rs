//! LR 10.3 (D-2134): a failure's origin names a program read from a pipe by the path it was given, `/dev/stdin` as
//! `stdin`, on every backend and every run. The interpreter followed the link to the pipe and named it `pipe:[N]`, a
//! number that changed from run to run. The whole `runtime-failure` record is compared: the VM's and the
//! interpreter's, twice each. A native executable carries the name fortisc's `shown_path` gives at build time, the
//! VM's. tests/python/runtime_edges/test_numeric_edges.py tests the interpreter's `shown_path` alone.
//!
//! Unix only: `/dev/stdin` is a POSIX special file, as in this crate's tests/stdin.rs.
#![cfg(unix)]
use fortis_testkit::process::{output_fed_within, python};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const PROGRAM: &str = "error Bad {\n  code: \"probe.bad\"\n}\n\ntry func main() {\n  fail Bad()\n}\n";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The `runtime-failure` record a run writes on standard error, piping the program into `/dev/stdin`.
fn failure_record(mut command: Command) -> fortis_diag::Json {
    let out = output_fed_within(command.current_dir(root()), PROGRAM.as_bytes(), Duration::from_secs(120));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    let line = err.lines().filter(|l| l.contains("\"kind\": \"runtime-failure\"") || l.contains("\"kind\":\"runtime-failure\"")).last();
    fortis_diag::Json::parse(line.unwrap_or_else(|| panic!("no runtime-failure record: {err}"))).unwrap()
}

fn vm() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fortisc"));
    c.args(["vm", "/dev/stdin"]);
    c
}

fn interpreter() -> Command {
    let mut c = Command::new(python());
    c.args(["-I", "bin/fortis", "run", "/dev/stdin"]);
    c
}

#[test]
fn a_piped_program_fails_from_stdin_on_every_backend() {
    let records = [failure_record(vm()), failure_record(vm()), failure_record(interpreter()), failure_record(interpreter())];
    let file = records[0].get("origin").and_then(|o| o.get("file")).and_then(fortis_diag::Json::as_str);
    assert_eq!(file, Some("stdin"), "{:?}", records[0]);
    for r in &records[1..] {
        assert_eq!(r, &records[0]);
    }
}
