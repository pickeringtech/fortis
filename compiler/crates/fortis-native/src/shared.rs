//! Shared ownership and synchronisation (7.8, 12.7): `Shared[T]` is an atomically reference-counted owner whose
//! duplication is an explicit `retain`, `Weak[T]` its non-owning handle, `Mutex[T]` a lock any thread may take, and
//! the atomics are the standard library's. Every one of them is `Send` and `Sync` when what it holds is, so pooled
//! work may hold them (Appendix C.1; D-1809).
//!
//! No run-time loan check is needed here: a `Shared[T]` gives read access only (7.8), so it lends `&T`; mutation goes
//! through a `Mutex[T]`, whose Fortis lock (`Hold`) gives one task the value at a time, or through an atomic. The
//! standard mutex around a `Mutex[T]`'s value is taken only for one `get`, `set` or `replace`, under that lock.

use std::sync::{Arc, Condvar, Weak};

use crate::show::Show;

#[derive(Debug)]
pub struct Shared<T>(pub Arc<T>);

impl<T> Shared<T> {
    pub fn create(v: T) -> Shared<T> {
        Shared(Arc::new(v))
    }
    /// `s.retain()`: a second strong handle (the only way to duplicate one); an atomic increment (7.8)
    pub fn retain(&self) -> Shared<T> {
        Shared(Arc::clone(&self.0))
    }
    pub fn downgrade(&self) -> WeakRef<T> {
        WeakRef(Arc::downgrade(&self.0))
    }
    /// The value, read through the handle: a read loan (7.8).
    pub fn read(&self) -> &T {
        &self.0
    }
}

impl<T: Show> Show for Shared<T> {
    fn show(&self) -> String {
        self.0.show()
    }
}
impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, o: &Self) -> bool {
        *self.0 == *o.0
    }
}

#[derive(Debug)]
pub struct WeakRef<T>(pub Weak<T>);

impl<T> WeakRef<T> {
    pub fn upgrade(&self) -> Option<Shared<T>> {
        self.0.upgrade().map(Shared)
    }
    pub fn retain(&self) -> WeakRef<T> {
        WeakRef(Weak::clone(&self.0))
    }
}
impl<T> Show for WeakRef<T> {
    fn show(&self) -> String {
        "Weak".into()
    }
}

fn locked<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A `Mutex[T]`. Its state is reference-counted so that a guard holds the state itself, not a borrow of the mutex:
/// a mutex reached through a `Shared` is read through a temporary, and a guard borrowing through it could not
/// outlive the statement that took the lock (rustc E0716; D-1002). The checkers keep the guard a loan of its mutex
/// (12.7), so the guard never outlives the mutex in a program.
#[derive(Debug)]
pub struct Mutex<T> {
    state: Arc<MutexState<T>>,
}
#[derive(Debug)]
struct MutexState<T> {
    value: std::sync::Mutex<T>,
    hold: std::sync::Mutex<Hold>,
    /// a lock was released, or its holder's thread stopped running tasks
    freed: Condvar,
}
/// The Fortis lock: whether a task holds it, which task (its executor's identity and its task; 12.7, D-1614), and
/// the thread that runs that task (`task::Runner`).
#[derive(Debug, Default)]
struct Hold {
    held: bool,
    holder: (u64, usize),
    runner: Option<crate::task::Runner>,
}
impl<T> Mutex<T> {
    pub fn create(v: T) -> Mutex<T> {
        Mutex { state: Arc::new(MutexState { value: std::sync::Mutex::new(v), hold: std::sync::Mutex::new(Hold::default()), freed: Condvar::new() }) }
    }
    /// `m.lockBlocking()`: the guard, or `mutex.deadlock` when the lock is held by this task, or by another that
    /// cannot run until this one gives way (12.7; X-917). Natively a task on another thread that is running now gives
    /// the lock back without this one giving way, so the call waits for it: until it unlocks, or stops running with
    /// the lock held (parked at a checkpoint), which is the deadlock (12.7; D-1809).
    pub fn lock_blocking<'a>(&self) -> crate::Outcome<Guard<'a, T>> {
        let me = crate::task::identity();
        let runner = crate::task::runner();
        let mut hold = locked(&self.state.hold);
        loop {
            if !hold.held {
                return Ok(Self::take(&self.state, &mut hold, me, runner));
            }
            let elsewhere = hold.runner.as_ref().is_some_and(|r| !r.same(&runner) && r.running());
            if hold.holder == me || !elsewhere {
                return Err(crate::Failure::new("mutex.deadlock", ""));
            }
            // the holder's thread runs it now: wait for the unlock, looking again at whether it still runs
            hold = self.state.freed.wait_timeout(hold, std::time::Duration::from_millis(2)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    fn take<'a>(state: &Arc<MutexState<T>>, hold: &mut Hold, me: (u64, usize), runner: crate::task::Runner) -> Guard<'a, T> {
        hold.held = true;
        hold.holder = me;
        hold.runner = Some(runner);
        Guard { mutex: Arc::clone(state), loan: std::marker::PhantomData, owner: true }
    }
    /// `await m.lock()`, cold until polled (X-1135): the task suspends until the lock is free, so another task that
    /// holds it across a `checkpoint()` gives way. It fails `mutex.deadlock` only when this task holds the lock, or
    /// when the holder is no task of this executor, which could never give way (12.7; X-917, X-1153, D-1614).
    pub fn lock<'a>(&self) -> impl std::future::Future<Output = crate::task::Async<crate::Outcome<Guard<'a, T>>>> + use<'a, T>
    where
        T: 'a,
    {
        let state = Arc::clone(&self.state);
        crate::task::lock_wait(move || {
            let me = crate::task::identity();
            let mut hold = locked(&state.hold);
            if hold.held && hold.holder != me && hold.holder.0 == me.0 {
                return None;
            }
            if hold.held {
                return Some(Err(crate::Failure::new("mutex.deadlock", "")));
            }
            Some(Ok(Self::take(&state, &mut hold, me, crate::task::runner())))
        })
    }
}

/// A `MutexGuard[T]`: the exclusive access its lock granted, until it is dropped (12.7). Reads and writes go through
/// `&self`, as the guard is a loan of the value, not a mutable binding (D-23). The lifetime is the loan's in the
/// generated code's types; the guard holds the mutex's state, so it outlives a temporary the mutex was read through.
#[derive(Debug)]
pub struct Guard<'a, T> {
    mutex: Arc<MutexState<T>>,
    loan: std::marker::PhantomData<&'a ()>,
    /// the guard the lock granted, which unlocks when dropped; a copy of the loan (`recover g`) does not (D-1067)
    owner: bool,
}
impl<'a, T> Guard<'a, T> {
    /// The guard read as a value where the program keeps using it (`recover g`, then `g.get()`): the same loan of the
    /// locked value, which leaves the lock to the guard that took it, as on the interpreter and the VM (12.7; D-1067).
    pub fn alias(&self) -> Guard<'a, T> {
        Guard { mutex: Arc::clone(&self.mutex), loan: std::marker::PhantomData, owner: false }
    }
}
impl<T> Guard<'_, T> {
    /// `guard.get()`: a copy of the protected value.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        locked(&self.mutex.value).clone()
    }
    /// `guard.set(value)`: the old value is dropped, after the value's own lock is given back (its `cleanup` may
    /// read other mutexes).
    pub fn set(&self, v: T) {
        let old = std::mem::replace(&mut *locked(&self.mutex.value), v);
        drop(old);
    }
    /// `guard.replace(value)`: the old value, now the caller's.
    pub fn replace(&self, v: T) -> T {
        std::mem::replace(&mut *locked(&self.mutex.value), v)
    }
}
impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        if self.owner {
            let mut hold = locked(&self.mutex.hold);
            hold.held = false;
            hold.runner = None;
            drop(hold);
            self.mutex.freed.notify_all();
        }
    }
}

/// Failure reads cannot have release ordering (LR 12.7; X-1130).
fn failure_order(order: std::sync::atomic::Ordering) -> std::sync::atomic::Ordering {
    use std::sync::atomic::Ordering;
    match order { Ordering::Release => Ordering::Relaxed, _ => order }
}

#[derive(Debug, Default)]
pub struct AtomicInt(std::sync::atomic::AtomicI64);
impl AtomicInt {
    pub fn create(v: i64) -> AtomicInt { AtomicInt(std::sync::atomic::AtomicI64::new(v)) }
    pub fn load(&self) -> i64 { self.load_ordered(std::sync::atomic::Ordering::SeqCst) }
    pub fn store(&self, v: i64) { self.store_ordered(v, std::sync::atomic::Ordering::SeqCst) }
    pub fn fetch_add(&self, d: i64) -> i64 { self.fetch_add_ordered(d, std::sync::atomic::Ordering::SeqCst) }
    pub fn load_ordered(&self, order: std::sync::atomic::Ordering) -> i64 { self.0.load(order) }
    pub fn store_ordered(&self, v: i64, order: std::sync::atomic::Ordering) { self.0.store(v, order) }
    pub fn fetch_add_ordered(&self, d: i64, order: std::sync::atomic::Ordering) -> i64 { self.0.fetch_add(d, order) }
    pub fn compare_exchange(&self, expected: i64, new: i64, order: std::sync::atomic::Ordering) -> bool {
        self.0.compare_exchange(expected, new, order, failure_order(order)).is_ok()
    }
}
#[derive(Debug, Default)]
pub struct AtomicBool(std::sync::atomic::AtomicBool);
impl AtomicBool {
    pub fn create(v: bool) -> AtomicBool { AtomicBool(std::sync::atomic::AtomicBool::new(v)) }
    pub fn load(&self) -> bool { self.load_ordered(std::sync::atomic::Ordering::SeqCst) }
    pub fn store(&self, v: bool) { self.store_ordered(v, std::sync::atomic::Ordering::SeqCst) }
    pub fn load_ordered(&self, order: std::sync::atomic::Ordering) -> bool { self.0.load(order) }
    pub fn store_ordered(&self, v: bool, order: std::sync::atomic::Ordering) { self.0.store(v, order) }
    pub fn compare_exchange(&self, expected: bool, new: bool, order: std::sync::atomic::Ordering) -> bool {
        self.0.compare_exchange(expected, new, order, failure_order(order)).is_ok()
    }
}

/// A value that is either borrowed or owned, read through one reference: `p ?? fallback` over an optional read
/// parameter of a type that cannot be copied borrows the present value, or owns the fallback, which is evaluated only
/// when the parameter is null (D-2).
pub enum MaybeOwned<'a, T> {
    Borrowed(&'a T),
    Owned(T),
}
impl<'a, T> std::ops::Deref for MaybeOwned<'a, T> {
    type Target = T;
    fn deref(&self) -> &T {
        match self {
            MaybeOwned::Borrowed(v) => v,
            MaybeOwned::Owned(v) => v,
        }
    }
}
impl<'a, T: Show> Show for MaybeOwned<'a, T> {
    fn show(&self) -> String {
        (**self).show()
    }
}
/// A tuple holds a lent `??` as its `MaybeOwned`, so it owns the fallback the `??` gave and destroys it in element
/// order (7.9; D-367). A copy of the tuple copies what it owns and holds the same loan, as a copy of a loan is that
/// loan.
impl<'a, T: Clone> Clone for MaybeOwned<'a, T> {
    fn clone(&self) -> Self {
        match self {
            MaybeOwned::Borrowed(v) => MaybeOwned::Borrowed(v),
            MaybeOwned::Owned(v) => MaybeOwned::Owned(v.clone()),
        }
    }
}

/// A pattern payload whose Fortis type is a loan may hold an owned fallback in an aggregate (7.9).
/// Ending it destroys and traces only that owned value, in the caller's payload order (X-802; D-769).
pub trait LoanPayload {
    fn drop_payload(self, name: Option<&str>);
}

pub fn drop_loan_payload(value: impl LoanPayload, name: Option<&str>) {
    value.drop_payload(name);
}

fn drop_owned_payload<T>(value: T, name: Option<&str>) {
    if let Some(name) = name {
        crate::trace::record(|| format!("drop {name}"));
    }
    drop(value);
}

impl<T: ?Sized> LoanPayload for &T {
    fn drop_payload(self, _: Option<&str>) {}
}
impl<T: ?Sized> LoanPayload for &mut T {
    fn drop_payload(self, _: Option<&str>) {}
}
impl<T> LoanPayload for MaybeOwned<'_, T> {
    fn drop_payload(self, name: Option<&str>) {
        if let Self::Owned(value) = self { drop_owned_payload(value, name); }
    }
}
impl<T: LoanPayload> LoanPayload for Option<T> {
    fn drop_payload(self, name: Option<&str>) {
        if let Some(value) = self { value.drop_payload(name); }
    }
}
impl<B: ToOwned + ?Sized> LoanPayload for std::borrow::Cow<'_, B> {
    fn drop_payload(self, name: Option<&str>) {
        if let Self::Owned(value) = self { drop_owned_payload(value, name); }
    }
}

/// The present value of an optional, borrowed or owned, as a `MaybeOwned`: a borrowed `p ?? fallback` reads an
/// optional that is a loan (`xs.get(i)`) or a value (`m.get(k)`, which copies), and the fallback is evaluated only
/// in the `None` arm (5.7; D-246).
pub trait IntoMaybeOwned<'a, T> {
    fn into_maybe_owned(self) -> MaybeOwned<'a, T>;
}
impl<'a, T> IntoMaybeOwned<'a, T> for &'a T {
    fn into_maybe_owned(self) -> MaybeOwned<'a, T> {
        MaybeOwned::Borrowed(self)
    }
}
impl<'a, T> IntoMaybeOwned<'a, T> for T {
    fn into_maybe_owned(self) -> MaybeOwned<'a, T> {
        MaybeOwned::Owned(self)
    }
}

// a class's derived `Show` names every field: a Mutex has no display form of its own (it is not Displayable), so it
// shows as its type, as the VM names it; without this a class holding a Mutex does not build (D-153)
impl<T> Show for Mutex<T> {
    fn show(&self) -> String {
        "Mutex".into()
    }
}

// an atomic shows as the interpreter displays it: its current value
impl Show for AtomicInt {
    fn show(&self) -> String {
        self.load().to_string()
    }
}
impl Show for AtomicBool {
    fn show(&self) -> String {
        self.load().to_string()
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::*;
    use std::sync::atomic::Ordering;
    #[test]
    fn atomics_ordered_updates_and_failed_cas() {
        for order in [Ordering::SeqCst, Ordering::Acquire, Ordering::Release] {
            let int = AtomicInt::create(i64::MAX);
            assert_eq!(int.fetch_add_ordered(1, order), i64::MAX);
            assert_eq!(int.load_ordered(Ordering::Acquire), i64::MIN);
            assert!(!int.compare_exchange(0, 2, order));
            assert!(int.compare_exchange(i64::MIN, 2, order));
            int.store_ordered(3, Ordering::Release);
            assert_eq!(int.load(), 3);
            let boolean = AtomicBool::create(false);
            assert!(!boolean.compare_exchange(true, false, order));
            assert!(boolean.compare_exchange(false, true, order));
            assert!(boolean.load_ordered(Ordering::Acquire));
            boolean.store_ordered(false, Ordering::Release);
            assert!(!boolean.load());
        }
    }
}
