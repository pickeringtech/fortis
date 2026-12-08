//! v1.0 stream F4: the VM runs each of conformance/programs/v10f4_*.ft with the output, the schedule and the records
//! its markers give, as the interpreter does (tests/python/runtime_edges/test_v10_executors.py): checkpoint parking
//! (D-1619, X-1151), never-started tasks (D-1603, D-1605, X-1152), wake order (D-1613), `move self` (D-1604), a
//! contended `await m.lock()` (D-1614, X-1153) and closure fields of cleanup classes (D-1841).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn marker<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("// {name}: ");
    source.lines().find_map(|l| l.strip_prefix(prefix.as_str())).map(str::trim)
}

/// `// reports: kind:code|kind:field=value,...`: the records, in order, and no others (execute_check.py).
fn reports_match(want: &str, records: &[Vec<(String, String)>]) -> bool {
    let items: Vec<&str> = want.split('|').map(str::trim).filter(|w| !w.is_empty()).collect();
    if items.len() != records.len() {
        return false;
    }
    items.iter().zip(records).all(|(w, r)| {
        let get = |k: &str| r.iter().find(|(name, _)| name == k).map(|(_, v)| v.as_str());
        let (kind, detail) = w.split_once(':').unwrap_or((w, ""));
        if get("kind") != Some(kind) {
            return false;
        }
        if detail.contains('=') {
            detail.split(',').all(|kv| {
                let (k, v) = kv.split_once('=').unwrap();
                get(k) == Some(v)
            })
        } else {
            detail.is_empty() || get("code").or(get("status")) == Some(detail)
        }
    })
}

fn check(name: &str) {
    let path = fortis_names::library::repo_root().join(format!("conformance/programs/v10f4_{name}.ft"));
    let source = std::fs::read_to_string(&path).unwrap();
    let program = fixture::build(&source);
    let observed = fortis_vm::run_main(&program, "v10f4.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{name}: {}", observed.text);
    assert_eq!(observed.out.join("|"), marker(&source, "execute").unwrap(), "{name}: output");
    if let Some(trace) = marker(&source, "execute-trace") {
        assert_eq!(observed.trace.join("|"), trace, "{name}: trace");
    }
    if let Some(want) = marker(&source, "reports") {
        assert!(reports_match(want, &observed.reports), "{name}: records {:?}", observed.reports);
    }
}

#[test]
fn d1619_loops_on_checkpoint_are_cancelled() {
    for name in ["checkpoint_sleeping_parent", "checkpoint_unstarted_sibling", "checkpoint_two_loops_sleeper",
                 "checkpoint_parallel_sleeper", "checkpoint_nested_scope", "checkpoint_finite_sleeper"] {
        check(name);
    }
}

#[test]
fn d1603_d1605_a_never_started_task_consumes_what_it_owns_newest_first() {
    for name in ["unstarted_abandon_call", "unstarted_blocking_capture", "unstarted_scope_fail",
                 "unstarted_blocking_scope_fail", "unstarted_order", "started_order", "unstarted_receiver_order",
                 "unstarted_parallel_call"] {
        check(name);
    }
}

#[test]
fn d1613_d1614_wake_order_and_lock_waits() {
    for name in ["tie_child_before_main", "tie_join_abandon", "tie_join_abandon_late", "lock_waits_for_pool",
                 "lock_waits_report", "lock_waiter_cancelled", "lock_two_waiters", "lock_bound_future"] {
        check(name);
    }
}

#[test]
fn d1604_d1841_owned_self_and_closure_fields() {
    for name in ["move_self_local", "move_self_capture", "move_self_capture_detach", "cleanup_closure_field",
                 "cleanup_closure_field_scope"] {
        check(name);
    }
}
