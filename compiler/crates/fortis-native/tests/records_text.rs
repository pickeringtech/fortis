//! D-2348 (LR 4.6, 13; X-1365): a native program whose standard error is a terminal writes each record as the text that
//! `fortis run` and `fortis run --vm` write, its named fields in their text order (X-1227) and a program's control
//! characters escaped (X-1228); otherwise its JSON line. The form is the process's, so these run in a process of their own.
use fortis_native::records::{self, Value};
use fortis_native::{Dyn, Failure};
use fortis_runtime::output::{self, Held, Stream};
use std::sync::{Mutex, MutexGuard};

/// What `run` writes to standard error, its records as text or as JSON lines. The form is one for the process, so one
/// test writes at a time.
fn written(text: bool, run: impl FnOnce()) -> Vec<String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one: MutexGuard<()> = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("NO_COLOR", "1");
    std::env::set_var("FORTIS_TELEMETRY", "permit-all");
    fortis_runtime::records::write_as_text(text);
    let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = lines.clone();
    let hold = output::hold(move |item| {
        if let Held::Write(Stream::Stderr, bytes) = item {
            sink.borrow_mut().push(String::from_utf8(bytes).unwrap());
        }
    });
    run();
    drop(hold);
    let out = lines.borrow().clone();
    out
}

const HOSTILE: &str = "a\u{1b}[2J\n\u{9b}z";

fn every_kind() {
    records::log("warn", "could not take 9 nuts", "main");
    records::log_fields("info", HOSTILE, "main", vec![("zeta", HOSTILE.into()), ("alpha", "2".into())]);
    records::event_in("Seen", 1, &["who", "age"], &[("age", &4i64 as &dyn Value), ("who", &HOSTILE as &dyn Value)], None);
    records::frame("Order", 1, "place", &[("zone", "north".into()), ("amount", "3".into())], "success", &[], (1, 2), None);
    records::report(&Failure::new("shop.too_many", "take").with("wanted", Dyn::Int(9)).with("item", Dyn::Int(7)), "report");
    records::defect("out_of_memory", "main");
    records::task_completion("work#1", "failed");
    records::task_lifecycle("work", "not_started");
}

#[test]
fn on_a_terminal_every_record_is_its_text() {
    let shown = "a\\u{1b}[2J\\n\\u{9b}z";
    assert_eq!(written(true, every_kind), vec![
        "warn: could not take 9 nuts\n".to_string(),
        format!("info: {shown} (zeta: {shown}, alpha: 2)\n"),
        format!("event Seen: who={shown}, age=4\n"),
        "frame Order of place [success]: zone=north, amount=3\n".to_string(),
        "failure shop.too_many in take (wanted: 9, item: 7)\n".to_string(),
        "defect out_of_memory terminated task main\n".to_string(),
        "task work#1 completed: failed\n".to_string(),
        "task work: not_started\n".to_string(),
    ]);
}

#[test]
fn off_a_terminal_every_record_is_its_json_line() {
    let lines = written(false, every_kind);
    assert_eq!(lines.len(), 8);
    assert!(lines.iter().all(|l| l.starts_with('{') && l.ends_with("}\n") && l.is_ascii()), "{lines:?}");
    assert_eq!(lines[1], "{\"fields\":{\"alpha\":\"2\",\"zeta\":\"a\\u001b[2J\\n\\u009bz\"},\"function\":\"main\",\"kind\":\"log\",\"level\":\"info\",\"message\":\"a\\u001b[2J\\n\\u009bz\",\"rule\":\"LANG-13-04\"}\n");
    assert_eq!(lines[2], "{\"fields\":{\"age\":\"4\",\"who\":\"a\\u001b[2J\\n\\u009bz\"},\"kind\":\"observation-event\",\"rule\":\"LANG-13-01\",\"schema\":\"Seen\"}\n");
}

#[test]
fn the_bound_holds_and_counts_text_as_it_does_json() {
    let many = |n: i64| move || {
        for i in 0..n {
            records::event_with("Sample", 1, &[("value", &i as &dyn Value)], None);
        }
        records::flush();
    };
    let at = std::thread::spawn(move || written(true, many(1000))).join().unwrap();
    assert_eq!((at.len(), at[999].as_str()), (1000, "event Sample: value=999\n"));
    let past = std::thread::spawn(move || written(true, many(1203))).join().unwrap();
    assert_eq!((past.len(), past[999].as_str()), (1000, "observation buffer overflow: bound 1000, 204 record(s) dropped\n"));
}
