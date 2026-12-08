//! X-1296 (LR 15; D-59.3, D-1734, D-1958, D-1959): `fortis run --vm` runs `main` with the live host, which writes each
//! console line and each runtime record when the program writes it, in program order, from `main` and from every task,
//! as the interpreter and native code write them; a dynamic check that stops the run, a missing `main` included, is
//! kept whole for the command to say. The sink here collects what the command writes to its two streams.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

use fortis_runtime::output::Stream;
use std::sync::{Arc, Mutex};

type Lines = Arc<Mutex<Vec<(Stream, String)>>>;

fn live(json: bool) -> (fortis_vm::Host, Lines) {
    let lines: Lines = Arc::default();
    let seen = lines.clone();
    let sink = Arc::new(move |stream: Stream, line: &str| seen.lock().unwrap().push((stream, line.to_string())));
    (fortis_vm::Host::Live(fortis_vm::Live { json, sink }), lines)
}

fn run(src: &str, json: bool) -> (fortis_vm::Observed, Vec<(Stream, String)>) {
    let program = fixture::build(src);
    let (host, lines) = live(json);
    let o = fortis_vm::run_main_with(&program, "live.ft", &[], &Default::default(), host);
    let written = lines.lock().unwrap().clone();
    (o, written)
}

fn out(s: &str) -> (Stream, String) {
    (Stream::Stdout, s.to_string())
}
fn err(s: &str) -> (Stream, String) {
    (Stream::Stderr, s.to_string())
}

const INTERLEAVED: &str = "import fortis.host { Console }\n\nerror Bad {\n  code: \"l.bad\"\n  payload { who: String }\n}\n\ntry func main(console: Console) {\n  log.info(\"first\")\n  console.print(\"second\")\n  log.info(\"third\", n: 3)\n  console.print(\"fourth\")\n  fail Bad(who: \"me\")\n}\n";

#[test]
fn console_lines_and_records_are_written_in_program_order() {
    let (o, lines) = run(INTERLEAVED, false);
    assert_eq!(o.exit_code, 1);
    assert_eq!(lines, vec![
        err("info: first"),
        out("second"),
        err("info: third (n: 3)"),
        out("fourth"),
        err("failure l.bad in main at live.ft:13 (who: me)"),
    ]);
    // nothing is left for the command to write again
    assert!(o.out.is_empty() && o.dynamic.is_none());
}

#[test]
fn json_records_are_the_interpreter_s_lines_in_order() {
    let (_, lines) = run(INTERLEAVED, true);
    assert_eq!(lines.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![Stream::Stderr, Stream::Stdout, Stream::Stderr, Stream::Stdout, Stream::Stderr]);
    assert_eq!(lines[0].1, "{\"function\": \"main\", \"kind\": \"log\", \"level\": \"info\", \"message\": \"first\", \"rule\": \"LANG-13-04\"}");
    assert!(lines[4].1.starts_with("{\"annotations\": [], \"cause\": [], \"code\": \"l.bad\""), "{}", lines[4].1);
}

#[test]
fn a_task_writes_where_main_does_when_it_runs() {
    let src = "import fortis.host { Console }\n\nasync func step(console: Shared[Console], n: Int) Int {\n  console.print(\"task ${n}\")\n  log.info(\"in task\", n: n)\n  return n\n}\n\nasync func both(console: Shared[Console]) Int {\n  scope tasks {\n    let t = tasks.launch(step(console, 1))\n    let n = await t\n    return n\n  }\n}\n\nasync func main(out: Console) {\n  let console = Shared.create(move out)\n  console.print(\"before\")\n  let got = await both(console)\n  log.info(\"after\", got: got)\n  console.print(\"end\")\n}\n";
    let (o, lines) = run(src, false);
    assert_eq!(o.exit_code, 0, "{}", o.text);
    assert_eq!(lines, vec![out("before"), out("task 1"), err("info: in task (n: 1)"), err("info: after (got: 1)"), out("end")]);
}

#[test]
fn a_dynamic_check_is_kept_whole_after_what_the_run_wrote() {
    let src = "import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print(\"before\")\n  let mut key: Map[Int, Int] = Map.default()\n  key.set(1, 2)\n  let mut outer: Map[Map[Int, Int], Int] = Map.default()\n  outer.set(move key, 3)\n  console.print(\"never\")\n}\n";
    let (o, lines) = run(src, false);
    assert_eq!((o.exit_code, o.dynamic.as_deref()), (2, Some("{1: 2} is not Hashable")));
    assert_eq!(lines, vec![out("before")]);
    // the harness's view is unchanged
    let kept = fortis_vm::run_main(&fixture::build(src), "live.ft", &[], &Default::default());
    assert_eq!((kept.text.as_str(), kept.dynamic.as_deref()), ("before|dynamic:{1: 2} is not Hashable", Some("{1: 2} is not Hashable")));
}

#[test]
fn a_missing_main_is_a_dynamic_check() {
    let (o, lines) = run("func one() Int => 1\n", false);
    assert_eq!((o.exit_code, o.dynamic.as_deref(), o.text.as_str()), (2, Some("no main"), "dynamic:no main"));
    assert!(lines.is_empty());
}

#[test]
fn a_defect_record_is_written_after_the_lines_before_it() {
    let src = "import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print(\"before\")\n  injectDefect(\"contract_violation\")\n}\n";
    let (o, lines) = run(src, false);
    assert_eq!(o.exit_code, 3);
    assert_eq!(lines, vec![out("before"), err("defect contract_violation terminated task main")]);
}

#[test]
fn the_record_at_the_bound_is_written_when_the_run_ends() {
    // PROG-NFR-13: 999 records as they happen, then the overflow record with its final count, after the console line
    let src = "import fortis.host { Console }\nobservation Sample {\n  value: Int                         required: all\n}\nfunc main(console: Console) {\n  for i in 1..1200 {\n    record Sample(value: i)\n  }\n  console.print(\"done\")\n}\n";
    let (o, lines) = run(src, false);
    assert_eq!(o.exit_code, 0);
    assert_eq!(lines.len(), 1001);
    assert_eq!(lines[998].0, Stream::Stderr);
    assert_eq!(lines[999], out("done"));
    assert_eq!(lines[1000], err("observation buffer overflow: bound 1000, 201 record(s) dropped"));
}

/// D-1871 (LR 15; X-1274): past the bound a defect's record and the report of a failure escaping `main` are never
/// dropped. Each is written when it happens and is not counted; the overflow record follows when the run ends.
#[test]
fn a_record_that_ends_the_run_is_never_dropped_past_the_bound() {
    let records = "import fortis.host { Console }\nerror Late {\n  code: \"late\"\n}\nobservation Sample {\n  value: Int                         required: all\n}\n";
    let defect = format!("{records}func main(console: Console) {{\n  for i in 1..1200 {{\n    record Sample(value: i)\n  }}\n  console.print(\"done\")\n  injectDefect(\"contract_violation\")\n}}\n");
    let (o, lines) = run(&defect, false);
    assert_eq!(o.exit_code, 3);
    assert_eq!(lines.len(), 1002);
    assert_eq!(lines[999], out("done"));
    assert_eq!(lines[1000], err("defect contract_violation terminated task main"));
    assert_eq!(lines[1001], err("observation buffer overflow: bound 1000, 201 record(s) dropped"));
    let failure = format!("{records}try func main(console: Console) {{\n  for i in 1..1200 {{\n    record Sample(value: i)\n  }}\n  console.print(\"done\")\n  fail Late()\n}}\n");
    let (o, lines) = run(&failure, true);
    assert_eq!(o.exit_code, 1);
    assert_eq!(lines.len(), 1002);
    assert!(lines[1000].1.contains("\"code\": \"late\"") && lines[1000].1.contains("\"reported_by\": \"main\""), "{:?}", lines[1000]);
    assert_eq!(lines[1001], err("{\"bound\": 1000, \"dropped\": 201, \"kind\": \"buffer-overflow\", \"rule\": \"PROG-NFR-13\"}"));
}

/// A `report` statement's record is not the run's end: past the bound it counts as dropped, as before (D-1871 keeps
/// only the records that end the run or its task).
#[test]
fn a_reported_failure_past_the_bound_still_counts() {
    let src = "import fortis.host { Console }\nerror Late {\n  code: \"late\"\n}\nobservation Sample {\n  value: Int                         required: all\n}\ntry func late() Int {\n  fail Late()\n}\nfunc kept() Int {\n  discard late() catch e {\n    report e\n    return 0\n  }\n  return 1\n}\nfunc main(console: Console) {\n  for i in 1..1200 {\n    record Sample(value: i)\n  }\n  console.print(\"done ${kept()}\")\n}\n";
    let (o, lines) = run(src, false);
    assert_eq!(o.exit_code, 0, "{lines:?}");
    assert_eq!(lines.len(), 1001);
    assert_eq!(lines[1000], err("observation buffer overflow: bound 1000, 202 record(s) dropped"));
}
