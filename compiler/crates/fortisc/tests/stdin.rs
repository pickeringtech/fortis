//! D-714, D-1545, X-1138: bounded streams retain one source snapshot per command.
//!
//! Unix only: every case names its source `/dev/stdin`, and one backs it with `/dev/zero`, POSIX special files that
//! Windows does not have. tests/python/diagnostic_records/test_source_operands.py, this file's peer, is skipped off
//! POSIX for the same reason (X-1241; D-1770, X-1231).
#![cfg(unix)]
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn source_input(command: &[&str], input: Stdio, source: Option<Vec<u8>>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .args(command)
        .args(["/dev/stdin", "--format", "json"])
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let writer = source.map(|source| {
        let mut pipe = child.stdin.take().unwrap();
        std::thread::spawn(move || { let _ = pipe.write_all(&source); })
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let completed = loop {
        if child.try_wait().unwrap().is_some() { break true; }
        if Instant::now() >= deadline { break false; }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !completed { let _ = child.kill(); }
    let output = child.wait_with_output().unwrap();
    if let Some(writer) = writer { writer.join().unwrap(); }
    assert!(completed, "source command timed out: {output:?}");
    output
}

fn assert_nonregular_refusal(out: Output) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let actual = fortis_diag::Json::parse(std::str::from_utf8(&out.stdout).unwrap().trim()).unwrap();
    let expected = fortis_diag::Json::parse(r#"{
        "class": "Names and modules", "code": "E-NAM-001", "column": 1,
        "fields": {"candidates": [], "name": ""}, "file": "/dev/stdin", "line": 1,
        "message": "cannot read source: not a regular file", "rule": "LANG-04-01",
        "severity": "error", "status": "violated"
    }"#).unwrap();
    assert_eq!(actual, expected);
}

fn piped(command: &[&str], source: &str) -> Output {
    source_input(command, Stdio::piped(), Some(source.as_bytes().to_vec()))
}

#[test]
fn check_accepts_piped_source() {
    let out = piped(&["check"], "func main() {}\n");
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn check_rejects_piped_invalid_source() {
    let out = piped(&["check"], "func main() { missing() }\n");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("`missing`"), "{out:?}");
}

#[test]
fn test_retains_piped_failing_test() {
    let out = piped(&["test"], "test \"fails\" { expect false }\n");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let summary = fortis_diag::Json::parse(std::str::from_utf8(&out.stdout).unwrap().trim()).unwrap();
    assert_eq!(summary.get("failed").and_then(|v| v.as_i64()), Some(1));
}

#[test]
fn vm_retains_piped_program() {
    let out = piped(&["vm", "--stdout"], "import fortis.host { Console }\nfunc main(console: Console) { console.print(\"retained\") }\n");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "retained\n");
}

#[test]
fn pipe_over_limit_is_refused() {
    let out = source_input(&["check"], Stdio::piped(), Some(vec![b' '; 16 * 1024 * 1024 + 1]));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let record = fortis_diag::Json::parse(std::str::from_utf8(&out.stdout).unwrap().trim()).unwrap();
    assert_eq!(record.get("code").and_then(|v| v.as_str()), Some("E-NAM-001"));
    assert_eq!(record.get("message").and_then(|v| v.as_str()), Some("cannot read source: source is too large (limit 16777216 bytes)"));
}

#[test]
fn stdin_backed_by_a_device_has_no_path_exemption() {
    for command in [vec!["check"], vec!["test"], vec!["vm", "--stdout"]] {
        let device = std::fs::File::open("/dev/zero").unwrap();
        assert_nonregular_refusal(source_input(&command, Stdio::from(device), None));
    }
}

#[test]
fn inspection_commands_read_piped_source() {
    for command in [vec!["view"], vec!["fmt", "--layout"], vec!["fmt", "--claims"],
                    vec!["elaborate", "--before-models"]] {
        let out = piped(&command, "func main() {}\n");
        assert!(out.status.success(), "{command:?}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("main"), "{command:?}: {out:?}");
    }
}
