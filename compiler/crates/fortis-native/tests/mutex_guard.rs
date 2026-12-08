//! D-1002: a guard taken through a `Shared`'s read guard holds the mutex's state, so it outlives the read guard; the
//! lock stays exclusive while it lives and is free again when it is dropped (12.7).
use fortis_native::{Mutex, Shared};

#[test]
fn a_guard_outlives_the_shared_read_it_was_taken_through() {
    let m = Shared::create(Mutex::create(1i64));
    let g = (*m.read()).lock_blocking().unwrap();
    g.set(2);
    assert_eq!(g.get(), 2);
    assert!((*m.read()).lock_blocking().is_err(), "the lock is held while the guard lives");
    drop(g);
    let again = (*m.read()).lock_blocking().unwrap();
    assert_eq!(again.replace(3), 2);
    assert_eq!(again.get(), 3);
}

/// D-1067: a guard read as a value (`recover g`) is another loan of the locked value; dropping it leaves the lock to
/// the guard that took it.
#[test]
fn an_alias_of_a_guard_leaves_the_lock_to_the_guard() {
    let m = Shared::create(Mutex::create(1i64));
    let g = (*m.read()).lock_blocking().unwrap();
    let alias = g.alias();
    alias.set(4);
    drop(alias);
    assert!((*m.read()).lock_blocking().is_err(), "the guard still holds the lock");
    assert_eq!(g.get(), 4);
    drop(g);
    assert!((*m.read()).lock_blocking().is_ok());
}
