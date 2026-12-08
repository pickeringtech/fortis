//! v0.8 review round 2 (stream R9): how native code stops where the interpreter and the VM stop.
//! - 7.2, 6.7 (D-1880): an index place and `Array.set` go through `rt::collections::Slot`. In range it reads and
//!   writes the element; an index the checkers proved wrongly stops with the dynamic check the other backends give
//!   (exit 2, `dynamic:index 5 out of range 0..2 (proof-required)`), never a Rust panic (exit 134).
//! - 10.8 (D-1687): unary `-` on a `Duration` is total; negating the minimum count is the `numeric.overflow` defect
//!   (exit 101), as the unit constructors' overflow is.
//! The stopping cases run this test binary again as a child, selected by `FORTIS_R9_CHILD`.
use fortis_native::collections::Slot;
use fortis_native::fixed::FixedList;
use fortis_native::Duration;
use std::process::Command;

/// Run `case` in a child process of this test binary: its exit code and standard error.
fn child(case: &str) -> (Option<i32>, String) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_stops", "--nocapture", "--test-threads=1"])
        .env("FORTIS_R9_CHILD", case)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The child's side: does the one thing `FORTIS_R9_CHILD` names, which must stop the process.
#[test]
fn child_stops() {
    let Ok(case) = std::env::var("FORTIS_R9_CHILD") else { return };
    let mut xs: Vec<i64> = vec![1, 2];
    let mut fixed: FixedList<i64, 4> = FixedList::new();
    fixed.push(1).unwrap();
    match case.as_str() {
        "vec_write" => xs[Slot(5)] = 9,
        "vec_negative" => xs[Slot(-1)] = 9,
        "vec_read" => println!("{}", xs[Slot(2)]),
        "fixed_write" => fixed[Slot(1)] = 9,
        "fixed_read" => println!("{}", fixed[Slot(3)]),
        "duration_min" => println!("{:?}", -Duration(i64::MIN)),
        _ => return,
    }
    println!("not stopped");
}

#[test]
fn an_index_in_range_reads_and_writes() {
    let mut xs: Vec<i64> = vec![1, 2];
    xs[Slot(1)] = 7;
    assert_eq!(xs[Slot(1)], 7);
    let mut fixed: FixedList<String, 3> = FixedList::new();
    fixed.push("a".to_string()).unwrap();
    fixed.push("b".to_string()).unwrap();
    fixed[Slot(0)].push('x');
    fixed[1] = "c".to_string();
    assert_eq!((fixed[Slot(0)].as_str(), fixed[Slot(1)].as_str()), ("ax", "c"));
}

#[test]
fn a_wrongly_proved_index_is_the_dynamic_check() {
    for (case, message) in [
        ("vec_write", "index 5 out of range 0..2"),
        ("vec_negative", "index -1 out of range 0..2"),
        ("vec_read", "index 2 out of range 0..2"),
        ("fixed_write", "index 1 out of range 0..1"),
        ("fixed_read", "index 3 out of range 0..1"),
    ] {
        let (code, stderr) = child(case);
        assert_eq!(code, Some(2), "{case}: {stderr}");
        assert!(stderr.contains(&format!("dynamic:{message} (proof-required)")), "{case}: {stderr}");
    }
}

#[test]
fn negating_a_duration() {
    assert_eq!(-Duration(2_000_000_000), Duration(-2_000_000_000));
    assert_eq!(-Duration(i64::MAX), Duration(-i64::MAX));
    assert_eq!(-Duration(0), Duration(0));
    let (code, stderr) = child("duration_min");
    // a defect's status, 3 on every backend (LR 10.8; X-1217)
    assert_eq!(code, Some(fortis_runtime::failure::EXIT_DEFECT), "{stderr}");
    assert!(stderr.contains("numeric.overflow"), "{stderr}");
}
