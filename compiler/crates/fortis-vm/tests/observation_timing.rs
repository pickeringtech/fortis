//! v0.5 R3: every completed observed activation carries timing, while an event does not.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn observed_activation_is_timed() {
    let program = fixture::build("observation S {}\n@observe(S)\nfunc observed() {}\nfunc main() { observed() }\n");
    let observed = fortis_vm::run_main(&program, "timing.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    let frame = observed.reports.iter().find(|r| r.iter().any(|(k, v)| k == "kind" && v == "observation-frame")).unwrap();
    let get = |name: &str| frame.iter().find(|(k, _)| k == name).unwrap().1.parse::<u128>().unwrap();
    assert!(get("start") > 0);
    let _ = get("duration");
}

#[test]
fn launched_task_captures_its_parent_context() {
    use fortis_runtime::tracing::{activate, capture, Context};
    let program = fixture::build("func main() {}\n");
    let mut vm = fortis_vm::machine::Vm::new(&program, "timing.ft");
    let parent = Context { trace_id: "1".repeat(32), span_id: "2".repeat(16), sampled: true, tracestate: None };
    {
        let _context = activate(Some(parent.clone()));
        vm.launch(fortis_vm::executor::Work::Closure(fortis_vm::value::Value::Void), "child", None, "cooperative").unwrap();
    }
    assert!(capture().is_none());
    let scheduler = vm.sched.as_ref().unwrap();
    assert_eq!(scheduler.lock().tasks[1].trace_context, Some(parent));
}

#[test]
fn test_runner_forwards_typed_observation_records_before_the_result() {
    let program = fixture::build("observation S { value: String<scalars: 0..20> }\n@observe(S)\nfunc observed() {\n capture value = \"a,b=c\"\n record S(value: \"event,=value\")\n}\ntest \"records\" { observed() }\n");
    let out = fortis_vm::testing::run(&program, "timing.ft", &Default::default());
    assert_eq!((out.passed, out.failed), (1,0));
    let kinds: Vec<_> = out.records.iter().filter_map(|r| r.get("kind").and_then(fortis_diag::Json::as_str)).collect();
    assert_eq!(&kinds[..3], &["observation-event", "observation-frame", "test-result"]);
    let frame = &out.records[1];
    assert!(frame.get("start").and_then(fortis_diag::Json::as_i64).unwrap() > 0);
    assert!(frame.get("duration").and_then(fortis_diag::Json::as_i64).unwrap() >= 0);
    assert!(matches!(frame.get("fields"), Some(fortis_diag::Json::Obj(_))));
}
