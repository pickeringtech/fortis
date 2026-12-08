//! v0.7 R4/R5: task defects stop their scope tree and joins retain ownership of completed values.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn run(source: &str) -> fortis_vm::Observed {
    let program = fixture::build(source);
    fortis_vm::run_main(&program, "tasks.ft", &[], &Default::default())
}

#[test]
fn task_defect_stops_siblings_before_the_join_observes_it() {
    let result = run(r#"
import fortis.host { Console, Clock }
async func slow(console: Console, clock: Clock) Int {
  await clock.sleep(20ms)
  console.print("too late")
  return 1
}
async func bad(clock: Clock) Int {
  await clock.sleep(1ms)
  injectDefect("index_out_of_bounds")
  return 2
}
async func main(console: Console, clock: Clock) {
  let pair = await join(slow(console, clock), bad(clock))
  console.print("${pair.0}")
}
"#);
    assert_eq!(result.text, "defect:index_out_of_bounds");
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "task" && v == "bad#2")));
}

#[test]
fn nested_join_preserves_tuple_shape() {
    let result = run(r#"
import fortis.host { Console }
async func value(n: Int) Int => n
async func main(console: Console) {
  let pair = await join(join(value(1), value(2)), value(3))
  let left = pair.0
  console.print("${left.0} ${left.1} ${pair.1}")
}
"#);
    assert_eq!(result.text, "1 2 3");
}

#[test]
fn cancelled_join_reports_a_completed_failure() {
    let result = run(r#"
import fortis.host { Console, Clock }
error Missed {
 code: "review.missed"
}
error Stop {
 code: "review.stop"
}
async func slow(clock: Clock) Int { await clock.sleep(50ms)
 return 1 }
async try func fast(clock: Clock) Int { await clock.sleep(1ms)
 fail Missed() }
async recovers func parent(clock: Clock) {
 let (a, b) = await join(slow(clock), fast(clock))
 discard a
 let n = b or recover -2
 discard n
}
async try func boom(clock: Clock) Int { await clock.sleep(5ms)
 fail Stop() }
async try recovers func work(clock: Clock) Int {
  scope tasks {
    let p = tasks.launch(parent(clock))
    let q = tasks.launch(boom(clock))
    let n = await q or fail
    await p
    return n
  }
}
async recovers func main(console: Console, clock: Clock) {
  let n = await work(clock) or recover -1
  console.print("${n}")
}
"#);
    assert_eq!(result.text, "-1");
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "code" && v == "review.missed")), "{:?}", result.reports);
}

#[test]
fn async_closure_uses_the_common_lambda_task_name() {
    let result = run(r#"
import fortis.host { Console }
async func main(console: Console) {
  scope tasks {
    let f = async fn() Int => 3
    let t = tasks.launch(f())
    let n = await t
    console.print("${n}")
  }
}
"#);
    assert!(result.trace.iter().any(|s| s == "launch lambda#1"), "{:?}", result.trace);
}

#[test]
fn cancelled_join_destroys_a_completed_owned_result() {
    let result = run(r#"
import fortis.host { Console, Clock }
class Res {
  cleanup(editable self) { log.info("destroyed") }
}
error Stop {
  code: "review.stop"
}
async func slow(clock: Clock) Int { await clock.sleep(50ms)
 return 1 }
async func fast(clock: Clock) Res { await clock.sleep(1ms)
 return Res() }
async func parent(clock: Clock) {
  let pair = await join(slow(clock), fast(clock))
}
async try func boom(clock: Clock) Int { await clock.sleep(5ms)
 fail Stop() }
async try func work(clock: Clock) Int {
  scope tasks {
    let p = tasks.launch(parent(clock))
    let q = tasks.launch(boom(clock))
    let n = await q or fail
    await p
    return n
  }
}
async recovers func main(console: Console, clock: Clock) {
  let n = await work(clock) or recover -1
  console.print("${n}")
}
"#);
    assert_eq!(result.text, "-1");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "message" && v == "destroyed")).count(), 1, "{:?}", result.reports);
}

#[test]
fn first_raised_defect_wins_over_a_later_operands_cleanup() {
    let result = run(r#"
import fortis.host { Clock }
async func slow(clock: Clock) Int {
  defer { injectDefect("contract_violation") }
  await clock.sleep(20ms)
  return 1
}
async func bad(clock: Clock) Int {
  await clock.sleep(1ms)
  injectDefect("index_out_of_bounds")
  return 2
}
async func main(clock: Clock) {
  let pair = await join(slow(clock), bad(clock))
}
"#);
    assert_eq!(result.text, "defect:index_out_of_bounds");
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "task" && v == "bad#2")));
}

#[test]
fn task_abandon_retains_the_defective_childs_name() {
    let result = run(r#"
import fortis.host { Clock }
async func worker(clock: Clock) {
  defer { injectDefect("contract_violation") }
  await clock.sleep(20ms)
}
async func main(clock: Clock) {
  scope tasks {
    let t = tasks.launch(worker(clock))
    await clock.sleep(1ms)
    move t.abandon()
  }
}
"#);
    assert_eq!(result.text, "defect:contract_violation");
    assert!(result.trace.iter().any(|event| event == "join worker#1"));
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "task" && v == "worker#1")));
}

#[test]
fn a_detached_boundary_keeps_the_main_task_running() {
    let result = run(r#"
import fortis.host { Console, Clock, Supervisor }
async func bad(clock: Clock) {
  await clock.sleep(1ms)
  injectDefect("contract_violation")
}
async func slow(console: Console, clock: Clock) {
  await clock.sleep(10ms)
  console.print("too late")
}
async func boundary(console: Console, clock: Clock) {
  scope tasks {
    let t = tasks.launch(bad(clock))
    let sibling = tasks.launch(slow(console, clock))
    await clock.sleep(20ms)
    await t
    await sibling
  }
}
async func main(console: Console, clock: Clock, supervisor: Supervisor) {
  scope tasks {
    tasks.detach(tasks.launch(boundary(console, clock)), supervisor)
    await clock.sleep(30ms)
    console.print("alive")
  }
}
"#);
    assert_eq!(result.text, "alive");
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "outcome" && v == "Defect")));
}

#[test]
fn stopped_sibling_poisons_its_mutex_before_the_supervisor_resumes() {
    let result = run(r#"
import fortis.host { Console, Clock, Supervisor }
func hold(m: owned Shared[Mutex[Int]]) {
  let h = m.lockBlocking() catch e {
    report e
    return
  }
  checkpoint()
  h.set(7)
}
async func bad() {
  injectDefect("contract_violation")
}
async func boundary(m: owned Shared[Mutex[Int]], clock: Clock) {
  scope tasks {
    let sibling = tasks.launchBlocking(fn once[move m]() { hold(move m) })
    let t = tasks.launch(bad())
    await clock.sleep(20ms)
    await t
    await sibling
  }
}
async func main(console: Console, clock: Clock, supervisor: Supervisor) {
  let m = Shared.create(Mutex.create(1))
  scope tasks {
    tasks.detach(tasks.launch(boundary(m.retain(), clock)), supervisor)
    await clock.sleep(30ms)
    let guard = await m.lock() catch e {
      console.print("${e.code}")
      report e
      return
    }
    console.print("unpoisoned")
  }
}
"#);
    assert_eq!(result.text, "concurrency.poisoned");
}

#[test]
fn shutdown_does_not_emit_an_observed_activation_outcome() {
    use fortis_vm::{executor::Work, machine::{Exit, Halt, Vm}, sync::{Rc, RefCell}, value::{CapVal, Value}};
    let program = fixture::build(r#"
import fortis.host { Clock }
observation Seen {}
@observe(Seen)
async func observed(clock: Clock) { await clock.sleep(10ms) }
func worker() {}
"#);
    let observed = program.functions.iter().position(|f| f.label == "function observed").unwrap();
    let worker = program.functions.iter().position(|f| f.label == "function worker").unwrap();
    let mut vm = Vm::new(&program, "tasks.ft");
    vm.launch(Work::Closure(Value::Func(worker)), "stopped", None, "cooperative").unwrap();
    vm.task = 1;
    vm.launch(Work::Closure(Value::Func(worker)), "other", None, "cooperative").unwrap();
    vm.sched().shutdown();
    let clock = Value::Cap(Rc::new(CapVal { kind: "clock".into(), state: RefCell::new(Default::default()) }));
    let future = vm.call(observed, vec![("clock".into(), clock)], &[]).unwrap();
    assert!(matches!(vm.await_value(future), Err(Exit::Halt(Halt::Shutdown))));
    assert!(!vm.reports.iter().any(|r| r.iter().any(|(k,v)| k == "kind" && v == "observation-frame")), "{:?}", vm.reports);
}

#[test]
fn intrinsic_futures_join_and_launch() {
    for source in [
        include_str!("../../../../conformance/programs/task_intrinsic_sleep_join.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_sleep_nested.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_sleep_bound_join.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_sleep_launch.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_lock_join.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_lock_nested.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_lock_bound_join.ft"),
        include_str!("../../../../conformance/programs/task_intrinsic_lock_launch.ft"),
    ] {
        let result = run(source);
        let expected = source.lines().find_map(|s| s.strip_prefix("// execute: ")).unwrap();
        assert_eq!(result.text, expected, "{source}");
        let name = if source.contains("clock.sleep") { "Clock.sleep" } else { "Mutex.lock" };
        assert!(result.trace.iter().any(|s| s == &format!("launch {name}#1")), "{:?}", result.trace);
    }
}

#[test]
fn synchronous_cancellation_runs_every_frame_cleanup() {
    for source in [
        include_str!("../../../../conformance/programs/task_cancel_sync_blocking.ft"),
            include_str!("../../../../conformance/programs/task_cancel_sync_callback.ft"),
        include_str!("../../../../conformance/programs/task_cancel_sync_parallel.ft"),
        include_str!("../../../../conformance/programs/task_cancel_sync_nested.ft"),
        include_str!("../../../../conformance/programs/task_cancel_sync_method.ft"),
        include_str!("../../../../conformance/programs/task_cancel_sync_value.ft"),
        include_str!("../../../../conformance/programs/task_cancel_sync_abandonable.ft"),
    ] {
        let result = run(source);
        let expected = source.lines().find_map(|s| s.strip_prefix("// execute: ")).unwrap();
        assert_eq!(result.text, expected);
    }
}

#[test]
fn review_join_waits_for_cancelled_operands_before_disposal() {
    let result = run(include_str!("../../../../conformance/programs/task_review_join_order.ft"));
    assert_eq!(result.text, "end");
    let messages: Vec<_> = result.reports.iter().filter_map(|r| r.iter().find(|(k,_)| k == "message").map(|(_,v)| v.as_str())).collect();
    assert_eq!(messages, ["slow deferred", "destroyed"]);
}

#[test]
fn review_join_cancellation_defect_precedes_disposal_defect() {
    let result = run(include_str!("../../../../conformance/programs/task_review_join_order_defect.ft"));
    assert_eq!(result.text, "defect:contract_violation");
    assert!(result.reports.iter().any(|r| r.iter().any(|(k,v)| k == "task" && v == "slow#3")));
}

#[test]
fn review_join_reports_failure_inside_completed_class() {
    let result = run(include_str!("../../../../conformance/programs/task_review_join_wrapped.ft"));
    assert_eq!(result.text, "end");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "reported_by" && v == "abandoned")).count(), 1);
}

#[test]
fn review_supervisor_consumes_async_and_blocking_failures() {
    for (source, task) in [
        (include_str!("../../../../conformance/programs/task_review_detach_failure.ft"), "work#1"),
        (include_str!("../../../../conformance/programs/task_review_detach_blocking.ft"), "work#1"),
    ] {
        let result = run(source);
        assert_eq!(result.text, "end");
        let completion = result.reports.iter().position(|r| r.iter().any(|(k,v)| k == "kind" && v == "task-completion")).unwrap();
        let failure = result.reports.iter().position(|r| r.iter().any(|(k,v)| k == "reported_by" && v == "supervisor")).expect("supervisor reports failure");
        assert!(completion < failure);
        assert!(result.reports[failure].iter().any(|(k,v)| k == "task" && v == task));
        assert!(result.failure_lines.iter().any(|line| line.replace(' ', "").contains(&format!("\"task\":\"{task}\""))));
    }
}

#[test]
fn review_launches_bound_inline_and_nested_composite_futures() {
    for (source, expected) in [
        (include_str!("../../../../conformance/programs/task_review_launch_join.ft"), "1 2"),
        (include_str!("../../../../conformance/programs/task_review_launch_join_inline.ft"), "1 2"),
        (include_str!("../../../../conformance/programs/task_review_launch_join_nested.ft"), "1 2 3"),
    ] {
        let result = run(source);
        assert_eq!(result.text, expected);
        assert!(result.trace.iter().any(|event| event == "launch join#1"));
    }
}

#[test]
fn completed_task_abandon_reports_nested_failure_once() {
    let result = run(r#"
import fortis.host { Console, Clock }
error Bad {
 code: "probe.bad"
}
class Wrapped { export result: Outcome[Int] }
try func failer() Int { fail Bad() }
async func work() Wrapped { return Wrapped(result: failer()) }
async func main(console: Console, clock: Clock) {
 scope tasks {
  let t = tasks.launch(work())
  await clock.sleep(5ms)
  move t.abandon()
 }
 console.print("end")
}
"#);
    assert_eq!(result.text, "end");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "reported_by" && v == "abandoned")).count(), 1);
}

#[test]
fn scope_exit_consumes_completed_nested_failure() {
    let result = run(r#"
import fortis.host { Console, Clock }
error Bad {
 code: "probe.bad"
}
class Wrapped { export result: Outcome[Int] }
try func failer() Int { fail Bad() }
async func work() Wrapped { return Wrapped(result: failer()) }
async try func outer(clock: Clock) Int {
 scope tasks {
  let t = tasks.launch(work())
  await clock.sleep(5ms)
  fail Bad()
 }
}
async recovers func main(console: Console, clock: Clock) {
 let n = await outer(clock) or recover 1
 console.print("${n}")
}
"#);
    assert_eq!(result.text, "1");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "reported_by" && v == "abandoned")).count(), 1);
}

#[test]
fn supervisor_destroys_owned_success_even_if_already_complete_at_detach() {
    for delay in ["", "await clock.sleep(5ms)"] {
        let result = run(&format!(r#"
import fortis.host {{ Console, Clock, Supervisor }}
class Resource {{ cleanup(editable self) {{ log.info("destroyed") }} }}
async func work() Resource {{ return Resource() }}
async func main(console: Console, clock: Clock, sup: Supervisor) {{
 scope tasks {{
  let t = tasks.launch(work())
  {delay}
  tasks.detach(move t, sup)
 }}
 await clock.sleep(5ms)
 console.print("end")
}}
"#));
        assert_eq!(result.text, "end");
        let completion = result.reports.iter().position(|r| r.iter().any(|(k,v)| k == "kind" && v == "task-completion")).unwrap();
        let cleanup = result.reports.iter().position(|r| r.iter().any(|(k,v)| k == "message" && v == "destroyed")).unwrap();
        assert!(completion < cleanup);
        assert_eq!(result.reports.len(), 2);
    }
}

#[test]
fn supervisor_abandons_an_owned_abandonable_result() {
    let result = run(r#"
import fortis.host { Console, Clock, Supervisor }
class Resource implements Abandonable {
 func abandon(owned self) { log.info("abandoned") }
 cleanup(editable self) { log.info("destroyed") }
}
async func work() Resource { return Resource() }
async func main(console: Console, clock: Clock, sup: Supervisor) {
 scope tasks { tasks.detach(tasks.launch(work()), sup) }
 await clock.sleep(5ms)
 console.print("end")
}
"#);
    assert_eq!(result.text, "end");
    let messages: Vec<_> = result.reports.iter().filter_map(|r| r.iter().find(|(k,_)| k == "message").map(|(_,v)| v.as_str())).collect();
    assert_eq!(messages, ["abandoned", "destroyed"]);
}

#[test]
fn cancelled_cold_join_destroys_its_owned_operand_arguments() {
    let result = run(r#"
import fortis.host { Console }
class Resource { cleanup(editable self) { log.info("destroyed") } }
async func work(r: owned Resource) Int { return 1 }
async func main(console: Console) {
 scope tasks {
  let t = tasks.launch(join(work(Resource()), work(Resource())))
  move t.abandon()
 }
 console.print("end")
}
"#);
    assert_eq!(result.text, "end");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "message" && v == "destroyed")).count(), 2);
}

#[test]
fn review_consumption_follows_owned_aggregate_shapes() {
    for source in [
        include_str!("../../../../conformance/programs/task_review_join_record.ft"),
        include_str!("../../../../conformance/programs/task_review_join_enum.ft"),
        include_str!("../../../../conformance/programs/task_review_join_tuple.ft"),
        include_str!("../../../../conformance/programs/task_review_join_list.ft"),
        include_str!("../../../../conformance/programs/task_review_join_optional.ft"),
        include_str!("../../../../conformance/programs/task_review_join_cleanup.ft"),
        include_str!("../../../../conformance/programs/task_review_abandon_wrapped.ft"),
        include_str!("../../../../conformance/programs/task_review_scope_wrapped.ft"),
    ] {
        let result = run(source);
        assert_eq!(result.text, "end");
        assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "reported_by" && v == "abandoned")).count(), 1);
    }
    let result = run(include_str!("../../../../conformance/programs/task_review_join_cleanup.ft"));
    let messages: Vec<_> = result.reports.iter().filter_map(|r| r.iter().find(|(k,_)| k == "message").map(|(_,v)| v.as_str())).collect();
    assert_eq!(messages, ["outer", "", "first", "second"]);
    let result = run(include_str!("../../../../conformance/programs/task_review_join_abandonable.ft"));
    assert_eq!(result.text, "end");
    assert_eq!(result.reports.iter().filter(|r| r.iter().any(|(k,v)| k == "message" && v == "abandoned")).count(), 1);
}

#[test]
fn review_supervisor_consumes_owned_and_wrapped_results() {
    for source in [
        include_str!("../../../../conformance/programs/task_review_detach_owned.ft"),
        include_str!("../../../../conformance/programs/task_review_detach_wrapped.ft"),
    ] {
        let result = run(source);
        assert_eq!(result.text, "end");
        assert_eq!(result.reports.len(), 2);
        assert!(result.reports[0].iter().any(|(k,v)| k == "kind" && v == "task-completion"));
    }
}

#[test]
fn round2_supervisor_disposal_defect_keeps_detached_identity() {
    for source in [include_str!("../../../../conformance/programs/task_consumer_supervisor_cleanup.ft"),
                   include_str!("../../../../conformance/programs/task_consumer_late_cleanup.ft")] {
        let result = run(source);
        assert_eq!(result.text, "end");
        let kinds: Vec<_> = result.reports.iter().filter_map(|r| r.iter().find(|(k,_)| k == "kind").map(|(_,v)| v.as_str())).collect();
        assert_eq!(kinds, ["task-completion", "log", "defect"]);
        assert!(result.reports[2].iter().any(|(k,v)| k == "task" && v == "work#1"));
    }
}
#[test]
fn round2_owned_callable_environments_preserve_consumer() {
    for source in [include_str!("../../../../conformance/programs/task_consumer_closure.ft"),
                   include_str!("../../../../conformance/programs/task_consumer_cold.ft")] {
        let result = run(source);
        assert_eq!(result.text, "end");
        assert_eq!(result.reports.len(), 1);
        assert!(result.reports[0].iter().any(|(k,v)| k == "reported_by" && v == "abandoned"));
    }
}

#[test]
fn round2_environment_matrix_checks_reports_and_order() {
    for source in [
        include_str!("../../../../conformance/programs/task_consumer_async_closure_arg.ft"),
        include_str!("../../../../conformance/programs/task_consumer_async_closure_capture.ft"),
        include_str!("../../../../conformance/programs/task_consumer_blocking_defect.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_cleanup_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_cleanup_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_cleanup_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_enum_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_enum_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_enum_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_field_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_field_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_field_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_generic_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_generic_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_generic_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_list_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_list_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_list_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_nested_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_nested_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_nested_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_optional_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_optional_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_optional_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_order_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_order_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_order_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_record_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_record_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_record_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_tuple_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_tuple_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_closure_tuple_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_cleanup_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_cleanup_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_cleanup_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_enum_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_enum_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_enum_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_field_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_field_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_field_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_generic_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_generic_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_generic_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_list_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_list_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_list_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_nested_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_nested_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_nested_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_optional_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_optional_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_optional_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_order_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_order_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_order_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_record_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_record_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_record_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_tuple_abandon.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_tuple_detach.ft"),
        include_str!("../../../../conformance/programs/task_consumer_cold_tuple_join.ft"),
        include_str!("../../../../conformance/programs/task_consumer_late_cleanup.ft"),
        include_str!("../../../../conformance/programs/task_consumer_supervisor_cleanup.ft"),
    ] {
        let result = run(source);
        assert_eq!(result.text, "end");
        let marker = source.lines().find_map(|line| line.strip_prefix("// reports: ")).unwrap();
        let expected: Vec<_> = marker.split('|').collect();
        assert_eq!(result.reports.len(), expected.len(), "{marker}: {:?}", result.reports);
        for (report, expected) in result.reports.iter().zip(expected) {
            let (kind, fields) = expected.split_once(':').unwrap();
            assert!(report.iter().any(|(k,v)| k == "kind" && v == kind));
            for field in fields.split(',') {
                let (key, value) = field.split_once('=').unwrap();
                assert!(report.iter().any(|(k,v)| k == key && v == value), "{expected}: {report:?}");
            }
        }
    }
}
