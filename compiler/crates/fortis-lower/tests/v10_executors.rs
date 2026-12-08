//! v1.0 stream F4: the native lowering of a launched call that takes owned arguments and lends temporaries (one
//! environment, newest first; D-1605, X-1152), of a cleanup class with a closure field (takeable slots, so the
//! owned-result consumer walks the closure; D-1841) and of `await m.lock()` (a waiting future; D-1614, X-1153).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(name: &str) -> String {
    let path = fortis_names::library::repo_root().join(format!("conformance/programs/v10f4_{name}.ft"));
    let program = fixture::build(&std::fs::read_to_string(path).unwrap());
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "v10f4".into(),
        file: "v10f4.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {name}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));
    lowered.main_rs
}

#[test]
fn d1605_owned_arguments_and_lent_temporaries_are_one_environment_newest_first() {
    let rust = lowered("unstarted_order");
    // a-lent, b-owned, c-lent, d-owned are __p0 to __p3: reverse parameter order, the lent ones borrowed from it
    assert!(rust.contains("rt::task::OwnedEnvironment::new((__p3, __p2, __p1, __p0,)"), "{rust}");
    assert!(rust.contains("let __all = __cold.take(); let __p3 = __all.0; let __p2 = &__all.1; let __p1 = __all.2; let __p0 = &__all.3;"), "{rust}");
    // a launch that only lends keeps its newest-first tuple
    assert!(!lowered("checkpoint_unstarted_sibling").contains("let __all = "));
}

#[test]
fn d1841_a_cleanup_class_with_a_closure_field_uses_takeable_slots() {
    let rust = lowered("cleanup_closure_field");
    assert!(rust.contains("rt::task::CompletedField<"), "{rust}");
    assert!(rust.contains("pub __cleanup_done: bool"), "{rust}");
}

#[test]
fn d1614_await_lock_is_a_waiting_future() {
    let rust = lowered("lock_waits_for_pool");
    assert!(rust.contains("__mutex.read().lock()"), "{rust}");
    assert!(!rust.contains("Ok::<_, rt::task::Cancelled>(__mutex"), "{rust}");
}
