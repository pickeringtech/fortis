//! Returned and stored futures keep an unboxed environment and their originating function.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
fn lower(source: &str) -> String {
    let p = fixture::build(source);
    let o = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "tasks".into(), file: "tasks.ft".into(), decl_files: vec![], tests: false };
    fortis_lower::lower(&p, &o).unwrap().main_rs
}
#[test]
fn returned_future_carries_identity() {
    let s = lower("async func late() Int => 1\nfunc pending() Future[Int] => late()\nasync func main() { scope tasks { let t = tasks.launch(pending())\n discard await t } }");
    assert!(s.contains("FutureValue"), "{s}");
    assert!(s.contains("__future.name"), "{s}");
}
#[test]
fn future_class_field_uses_unboxed_hidden_parameter() {
    let s = lower("async func work() Int => 1\nclass Holder { export job: Future[Int] }\nasync recovers func main() { let h = Holder(job: work())\n let Holder(job: j) = move h\n discard await j }");
    assert!(s.contains("pub job: rt::task::FutureValue<__Callable0>"), "{s}");
    assert!(!s.contains("#[derive(PartialEq)]"), "a future has no structural equality: {s}");
    assert!(!s.contains("Box<dyn ::std::future::Future"), "{s}");
}
#[test]
fn launched_closure_uses_lambda_name() {
    let s = lower("async func main() { let f = async fn() Int => 1\n scope tasks { let t = tasks.launch(f())\n discard await t } }");
    assert!(s.contains("FutureValue::new(\"lambda\""), "{s}");
}
#[test]
fn returned_outcome_future_keeps_abandoned_failure_handler() {
    let s = lower("async try func risky() Int => 1\nfunc pending() Future[Outcome[Int]] => risky()\nasync recovers func main() { scope tasks { let t = tasks.launch(pending())\n discard await t or recover 0 } }");
    assert!(s.contains(".launch_try(__future.name, __future.future)"), "{s}");
}
#[test]
fn nested_join_has_typed_cancellation_consumers() {
    let s = lower("async try func risky() Int => 1\nasync recovers func main() { let pair = await join(join(risky(), risky()), risky())\n let (inner, c) = move pair\n let (a, b) = move inner\n discard move a or recover 0\n discard move b or recover 0\n discard move c or recover 0 }");
    assert_eq!(s.matches("rt::task::join_values(").count(), 2, "{s}");
    assert!(s.contains("rt::records::report(&__failure, \"abandoned\")"), "{s}");
}
#[test]
fn detached_blocking_work_uses_owned_registration_for_bound_and_inline_tasks() {
    let s = lower("import fortis.host { Supervisor }\nasync func main(supervisor: Supervisor) { scope tasks {\nlet text = \"owned\" as String\nlet t = tasks.launchBlocking(fn once[move text]() Int => text.scalarCount())\ntasks.detach(move t, supervisor)\nlet next = \"inline\" as String\ntasks.detach(tasks.launchBlocking(fn once[move next]() Int => next.scalarCount()), supervisor)\n} }");
    // owned plain work runs on the blocking pool, whose registration owns what it holds (D-1526)
    assert_eq!(s.matches(".launch_blocking_pooled(").count(), 2, "{s}");
    // work holding a `Shared` handle stays on the scheduler's thread, still owned: tasks running at once would change
    // it out of the interpreter's order (review findings of 11 December; D-3048)
    let s = lower("import fortis.host { Supervisor }\nasync func main(supervisor: Supervisor) { scope tasks {\nlet count = Shared.create(AtomicInt.create(0))\nlet held = count.retain()\nlet t = tasks.launchBlocking(fn once[move held]() Int => held.load())\ntasks.detach(move t, supervisor)\n} }");
    assert_eq!((s.matches(".launch_blocking_pooled(").count(), s.matches(".launch_blocking_detachable(").count()), (0, 1), "{s}");
    // work holding a function value stays on the scheduler's thread, still owned (D-3046)
    let s = lower("import fortis.host { Supervisor }\nfunc twice(n: Int) Int => Int.wrappingAdd(n, n)\nasync func main(supervisor: Supervisor) { scope tasks {\nlet f: fn(Int) Int = twice\nlet t = tasks.launchBlocking(fn once[move f]() Int => f(2))\ntasks.detach(move t, supervisor)\n} }");
    assert_eq!(s.matches(".launch_blocking_detachable(").count(), 1, "{s}");
}
#[test]
fn pool_and_detachable_outcome_tasks_keep_failure_handlers() {
    let parallel = lower("async try func risky() Int => 1\nasync recovers func main() { scope tasks { let t = tasks.launchParallel(risky())\n discard await t or recover 0 } }");
    // its future suspends only where pool work may, so it is made on the CPU worker pool from what it owns (D-1810)
    assert!(parallel.contains(".launch_parallel_pooled_try(\"risky\", __make)"), "{parallel}");
    assert!(parallel.contains("let __make = {  move || async move { risky().await } }"), "{parallel}");
    // one that sleeps suspends on the scheduler's executor: it stays there, as the build's warning says
    let sleeping = lower("import fortis.host { Clock }\nasync try func risky(clock: owned Clock) Int {\n await clock.sleep(1ms)\n return 1\n}\nasync recovers func main(clock: Clock) { scope tasks { let t = tasks.launchParallel(risky(move clock))\n discard await t or recover 0 } }");
    assert!(sleeping.contains(".launch_parallel_try(__future.name, __future.future)"), "{sleeping}");
    let detachable = lower("import fortis.host { Supervisor }\nasync try func risky() Int => 1\nasync func main(supervisor: Supervisor) { scope tasks { let t = tasks.launch(risky())\n tasks.detach(move t, supervisor) } }");
    assert!(detachable.contains(".launch_detachable_try(__future.name, __future.future)"), "{detachable}");
}
#[test]
fn parallel_returned_future_preserves_factory_time_and_origin() {
    let s = lower("async func late() Int => 1\nfunc pending() Future[Int] => late()\nasync func main() { scope tasks { let t = tasks.launchParallel(pending())\n discard await t } }");
    assert!(!s.contains("FutureValue::new(\"pending\""), "a synchronous factory already returns a named future: {s}");
    assert!(!s.contains("async move { pending()"), "the factory runs at the call: {s}");
}

#[test]
fn completed_results_share_recursive_disposal_for_join_and_launch() {
    let s = lower("class Wrapped { export result: Outcome[Int] }\nasync func fast() Wrapped => Wrapped(result: Outcome.success(1))\nasync recovers func main() { scope tasks { let t = tasks.launch(fast())\n let w = await t\n let Wrapped(result: r) = move w\n discard move r or recover 0 } }");
    assert!(s.contains(".consume_with("), "{s}");
    assert!(s.contains("__completed.result"), "{s}");
    assert!(s.contains("rt::records::report(&__failure, __reported_by)"), "{s}");
}
#[test]
fn blocking_results_also_have_the_typed_consumer() {
    let s = lower("import fortis.host { Supervisor }\ntry func failer() Int => 1\nasync func main(sup: Supervisor) { scope tasks { tasks.detach(tasks.launchBlocking(fn once() Outcome[Int] => failer()), sup) } }");
    assert!(s.contains(".consume_with("), "{s}");
    assert!(s.contains("rt::records::report(&__failure, __reported_by)"), "{s}");
}

#[test]
fn cleanup_runs_before_consuming_takeable_fields_in_declaration_order() {
    let s = lower("class Wrapped { export result: Outcome[Int]\n export label: String\n cleanup(editable self) { log.info(self.label) } }\nasync func fast() Wrapped => Wrapped(result: Outcome.success(1), label: \"resource\")\nasync func main() { scope tasks { let t = tasks.launch(fast())\n move t.abandon() } }");
    assert!(s.contains("pub result: rt::task::CompletedField<rt::Outcome<i64>>"), "{s}");
    assert!(s.contains("(*self_.label)"), "field projections keep their source type: {s}");
    assert!(s.contains("self.__cleanup_done = true"), "cleanup is invoked once: {s}");
    assert!(s.contains("self.__cleanup_done = true; rt::trace::announce_generic"), "announce before cleanup, once: {s}");
    assert!(s.contains("fn drop(&mut self) { self.__completed_cleanup(); }"), "empty shell does not announce twice: {s}");
    assert!(s.contains("__completed.__completed_cleanup();"), "{s}");
    assert!(s.contains("__completed.result.take()"), "{s}");
    assert!(s.contains("__completed.label.take()"), "{s}");
}

#[test]
fn generic_join_consumers_are_forwarded_without_adding_type_bounds() {
    let s = lower("async func value[T](v: owned T) T where T: linear => move v\nasync func pair[T](a: owned T, b: owned T) (T,T) where T: linear => await join(value(move a), value(move b))\nasync func forward[T](a: owned T, b: owned T) (T,T) where T: linear => await pair(move a, move b)\nasync func main() { discard await forward(1, 2) }");
    assert!(s.contains("__consume___ft_54: impl Fn(__ft_54, &str) + Copy + 'static"), "{s}");
    assert!(!s.contains("pub async fn pair<__ft_54: rt::Show"), "{s}");
    assert!(s.contains("let __cold2 = __consume___ft_54;"), "{s}");
    assert!(s.contains("pair(__cold0, __cold1, __cold2)"), "{s}");
    assert!(s.contains("__consume___ft_54(__value, \"abandoned\")"), "{s}");
}

#[test]
fn round2_callable_environments_have_typed_disposal() {
    for source in [include_str!("../../../../conformance/programs/task_consumer_closure.ft"),
                   include_str!("../../../../conformance/programs/task_consumer_cold.ft")] {
        let generated = lower(source);
        assert!(generated.contains("rt::task::OwnedEnvironment::new"), "{generated}");
        assert!(generated.contains("rt::task::consume_environment"), "{generated}");
    }
}
#[test]
fn round2_diverging_blocking_consumer_has_result_annotation() {
    let generated = lower(include_str!("../../../../conformance/programs/task_consumer_blocking_defect.ft"));
    assert!(generated.contains("|__value: i64, __reported_by|"), "{generated}");
}

#[test]
fn owned_dynamic_async_future_is_a_named_refusal() {
    let p = fixture::build(include_str!("../../../../conformance/known-defects/d1583_owned_dynamic_async_future.ft"));
    let o = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "tasks".into(), file: "tasks.ft".into(), decl_files: vec![], tests: false };
    let errors = fortis_lower::lower(&p, &o).err().expect("unsupported owned dynamic async receiver");
    assert!(format!("{errors:?}").contains("cold future of async dynamic method `hold` with owned receiver"));
}

#[test]
fn bound_join_keeps_a_typed_operand_tree() {
    let s = lower(include_str!("../../../../conformance/programs/task_cancel_bound_nested_join.ft"));
    assert!(s.contains("rt::task::join_values("), "{s}");
}

#[test]
fn intrinsic_await_uses_the_cold_future_and_cancellation_wrapper() {
    let s = lower("import fortis.host { Clock }\nasync try func main(clock: Clock) { let m = Mutex.create(1)\n { let g = await m.lock() or fail\n discard g }\n await clock.sleep(1ms) }");
    assert!(!s.contains("std::future::ready("), "{s}");
    assert_eq!(s.matches("rt::task::awaited_dispose(").count(), 2, "{s}");
}

#[test]
fn blocking_wrapper_receives_a_callable_not_a_future() {
    let s = lower(include_str!("../../../../conformance/programs/task_blocking_wrapped_value.ft"));
    assert!(s.contains("let __work = pick("), "{s}");
    assert!(s.contains("Ok(__work())"), "{s}");
}

#[test]
fn synchronous_checkpoint_trait_is_refused_with_its_method() {
    let p = fixture::build(include_str!("../../../../conformance/known-defects/d1575_dynamic_checkpoint_method.ft"));
    let o = fortis_lower::Options { runtime: "runtime".into(), crate_name: "unit".into(), file: "unit.ft".into(), decl_files: vec![], tests: false };
    let errors = fortis_lower::lower(&p, &o).err().expect("synchronous trait cannot propagate cancellation");
    assert!(errors.iter().any(|e| e.function.ends_with("Spinner.step") && e.message.contains("synchronous interface method") && e.message.contains("checkpoint")), "{errors:?}");
}

#[test]
fn returned_pool_callback_keeps_recursive_cancellation() {
    for source in [include_str!("../../../../conformance/programs/task_cancel_recursive_wrapper.ft")] {
        let s = lower(source);
        assert!(s.contains("Box::pin(recursive("), "{s}");
        assert!(s.contains("__work().await"), "{s}");
        assert!(!s.contains("checkpoint_sync()"), "{s}");
    }
}

#[test]
fn future_factory_and_field_keep_the_join_tree_bound() {
    let s = lower("async func one() Int => 1\nfunc pair() Future[(Int,Int)] => join(one(), one())\nclass Holder { export future: Future[(Int,Int)] }\nasync recovers func main() { let h = Holder(future: pair())\n let Holder(future: f) = move h\n discard await join(one(), move f) }");
    assert!(s.contains("rt::task::FutureTree<Value = (i64, i64)>"), "{s}");
    assert!(s.contains("rt::task::join_values("), "{s}");
}

#[test]
fn pool_factory_keeps_its_own_returned_callback_reachable() {
    let s = lower("func recursive(n: Int) Int { checkpoint()\n if n > 0 { return recursive(n - 1) }\n return 1 }\nfunc pick(work: fn() Int) fn once() Int { return fn once() Int => recursive(3) }\nasync func main() { scope tasks { let t = tasks.launchBlocking(pick(fn() Int => 2))\n discard await t } }");
    assert!(s.contains("Box::pin(recursive("), "{s}");
    assert!(s.contains("__work().await"), "{s}");
    assert!(!s.contains("checkpoint_sync()"), "{s}");
}
