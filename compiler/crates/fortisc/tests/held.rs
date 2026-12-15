//! `fortisc vm --program --held`, a round of `fortis run --vm --watch` (X-1370): a program that is checked and built says
//! so on its standard input, starts when it is told to, and never starts once the watcher has gone.
//! tests/python/watching has the watcher's own tests, with the reference toolchain's programs.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

fn program(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fortis-held-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ft"), text).unwrap();
    dir
}

fn held(dir: &std::path::Path) -> (Child, UnixStream) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_fortisc"))
        .args(["vm", "--program", "--held"])
        .arg(dir.join("main.ft"))
        .args(["--", "--held", "b"])
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (child, ours)
}

fn ended(child: Child, dir: &std::path::Path) -> (Option<i32>, String, String) {
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    (status.code(), String::from_utf8(stdout).unwrap(), String::from_utf8(stderr).unwrap())
}

const HELLO: &str = "import fortis.host { Console }\n\nfunc main(console: Console, args: List[String]) {\n  console.print(\"${args.count()} arguments\")\n}\n";

#[test]
fn a_held_program_starts_when_it_is_told_to() {
    let dir = program("told", HELLO);
    let (child, mut line) = held(&dir);
    let mut word = [0u8; 6];
    line.read_exact(&mut word).unwrap();
    assert_eq!(&word, b"ready\n");
    line.write_all(b"\n").unwrap();
    assert_eq!(ended(child, &dir), (Some(0), "2 arguments\n".into(), String::new()));
}

#[test]
fn a_held_program_whose_watcher_has_gone_never_starts() {
    let dir = program("gone", HELLO);
    let (child, mut line) = held(&dir);
    line.read_exact(&mut [0u8; 6]).unwrap();
    drop(line);
    assert_eq!(ended(child, &dir), (Some(1), String::new(), String::new()));
}

#[test]
fn a_program_with_a_fault_is_never_ready() {
    let dir = program("fault", &HELLO.replace("\"${args.count()} arguments\"", "1"));
    let (child, mut line) = held(&dir);
    let mut said = Vec::new();
    line.read_to_end(&mut said).unwrap();
    let (status, out, err) = ended(child, &dir);
    assert_eq!((status, said, out), (Some(1), Vec::new(), String::new()));
    assert!(err.contains("E-TYP-040"), "{err}");
}
