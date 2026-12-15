//! The run's trace (scheduler and block-exit events), when `FORTIS_TRACE` is set; the conformance harness compares it
//! with a fixture's `execute-trace` (12.3). A diagnostic facility, separate from the executor: a synchronous program
//! that records block-exit events links no executor state, and an untraced run formats and allocates nothing.

use std::cell::{Cell, RefCell};

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// 0 until `FORTIS_TRACE` is read; then 1 (off) or 2 (on)
    static TRACING: Cell<u8> = const { Cell::new(0) };
    /// The type of the value a generic drop site is destroying (`drop_generic`), until a cleanup claims it
    static PENDING: Cell<Option<&'static str>> = const { Cell::new(None) };
    /// A block exit owes its `loans-end` to the first generic drop that a cleanup claims (D-889)
    static OWED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the run is traced.
pub fn tracing() -> bool {
    TRACING.with(|t| match t.get() {
        0 => {
            let on = std::env::var_os("FORTIS_TRACE").is_some();
            t.set(if on { 2 } else { 1 });
            on
        }
        v => v == 2,
    })
}

/// Turn the trace on or off (tests; programs read `FORTIS_TRACE`).
pub fn set_tracing(on: bool) {
    TRACING.with(|t| t.set(if on { 2 } else { 1 }));
}

/// Record an event; its text is formatted only when tracing. Blocking-pool work holds its events for its scheduler,
/// which records them at the point of the logical schedule where the work runs (D-1526).
pub fn record(event: impl FnOnce() -> String) {
    if tracing() {
        if let Err(text) = crate::pool::hold_trace(event()) {
            EVENTS.with(|e| e.borrow_mut().push(text));
        }
    }
}

/// A block-exit event the lowered code records (`loans-end`, `defer`, `abandon T`, `drop T`).
#[inline]
pub fn event(text: &str) {
    record(|| text.to_string());
}

/// Destroy a value whose type is a type parameter at the drop site (D-771). The lowering cannot name its class, so
/// the class's own `Drop` announces it: the first cleanup that runs during this drop claims the pending type, and
/// announces itself only when it is that type, or a present optional of it, as the interpreter announces only the
/// instance it drops. A field's or element's cleanup is never announced (7.9). Untraced, this is `drop`.
pub fn drop_generic<T>(value: T) {
    if !tracing() {
        drop(value);
        return;
    }
    let previous = PENDING.with(|p| p.replace(Some(std::any::type_name::<T>())));
    drop(value);
    PENDING.with(|p| p.set(previous));
}

/// Destroy a `dynamic` value at the drop site (D-959): as `drop_generic`, but the class is the one behind the
/// interface, which the value names at run time, so its own cleanup announces it and a field's does not (7.9).
/// Untraced, this is `drop`.
pub fn drop_dynamic<T: ?Sized + crate::Show>(value: Box<T>) {
    if !tracing() {
        drop(value);
        return;
    }
    let name = crate::Show::value_type_name(&*value);
    let previous = PENDING.with(|p| p.replace(Some(name)));
    drop(value);
    PENDING.with(|p| p.set(previous));
}

/// In the `Drop` of a class that declares `cleanup` (`own` is its type's name): whether this drop is the value a
/// `drop_generic` site is destroying. The pending claim is taken by the first cleanup to run, so a field's or
/// element's cleanup that runs inside a value without its own cleanup claims nothing.
pub fn claim_generic(own: &'static str) -> bool {
    if !tracing() {
        return false;
    }
    let Some(pending) = PENDING.with(|p| p.take()) else { return false };
    names_value(pending, own)
}

/// In the `Drop` of a class that declares `cleanup`: record `event` (its `drop Name`) when this drop is the value a
/// `drop_generic` site is destroying (D-771). A drop the lowering can name records its own event at the drop site.
pub fn announce_generic(own: &'static str, event_text: &str) {
    if claim_generic(own) {
        if OWED.with(|o| o.replace(false)) {
            event("loans-end");
        }
        event(event_text);
    }
}

/// A block exit whose only values that may run a `cleanup` have a type parameter's type: whether its loans end
/// observably depends on the instantiation, which only the value's own cleanup knows. The exit owes the block's
/// `loans-end` to the first of its generic drops that a cleanup claims, which records it before its `drop`, as the
/// interpreter records `loans-end` before the drops of a block holding a value with `cleanup`; a `T` without
/// `cleanup` stays quiet (7.9; D-889). `settle_loans_end` ends the debt when the exit's drops are done.
pub fn owe_loans_end() {
    if tracing() {
        OWED.with(|o| o.set(true));
    }
}

/// The `loans-end` that the block's exit owes, recorded now when nothing paid it before: the drop of an optional local
/// that a closure edits, which the exit could not ask whether it holds a value (D-2304).
pub fn pay_loans_end() {
    if OWED.with(|o| o.replace(false)) {
        event("loans-end");
    }
}

/// The end of a block exit that owed its `loans-end` (D-889).
pub fn settle_loans_end() {
    OWED.with(|o| o.set(false));
}

/// Whether the type named `pending` is `own` or an optional (at any depth) of it.
fn names_value(pending: &str, own: &str) -> bool {
    // the optional's name as the toolchain spells it, read from the type itself rather than assumed
    let unit = std::any::type_name::<Option<()>>();
    let (open, close) = match unit.strip_suffix("()>") {
        Some(open) => (open, ">"),
        None => return pending == own,
    };
    let mut name = pending;
    loop {
        if name == own {
            return true;
        }
        match name.strip_prefix(open).and_then(|rest| rest.strip_suffix(close)) {
            Some(inner) => name = inner,
            None => return false,
        }
    }
}

/// The events so far (the trace is emptied).
pub fn take() -> Vec<String> {
    EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

/// The run's trace as one JSON record on standard error (`executor-trace`), when tracing and not empty.
pub fn flush() {
    if !tracing() {
        return;
    }
    let events = take();
    if events.is_empty() {
        return;
    }
    let quoted: Vec<String> = events.iter().map(|e| format!("\"{}\"", e.replace('\\', "\\\\").replace('"', "\\\""))).collect();
    fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("{{\"events\":[{}],\"kind\":\"executor-trace\"}}", quoted.join(",")));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Announced(u8);
    impl Drop for Announced {
        fn drop(&mut self) {
            announce_generic(std::any::type_name::<Self>(), "drop Announced");
        }
    }
    struct Plain {
        _inner: Announced,
    }

    fn traced(f: impl FnOnce()) -> Vec<String> {
        set_tracing(true);
        let _ = take();
        f();
        let events = take();
        set_tracing(false);
        events
    }

    #[test]
    fn a_generic_drop_announces_the_value_itself_or_a_present_optional_of_it() {
        assert_eq!(traced(|| drop_generic(Announced(1))), ["drop Announced"]);
        assert_eq!(traced(|| drop_generic(Some(Announced(1)))), ["drop Announced"]);
        assert_eq!(traced(|| drop_generic(Some(Some(Announced(1))))), ["drop Announced"]);
        assert!(traced(|| drop_generic(None::<Announced>)).is_empty());
    }

    #[test]
    fn a_field_element_or_concrete_drop_is_never_announced_as_generic() {
        assert!(traced(|| drop_generic(Plain { _inner: Announced(1) })).is_empty());
        assert!(traced(|| drop_generic(vec![Announced(1), Announced(2)])).is_empty());
        assert!(traced(|| drop_generic((Announced(1), 2u8))).is_empty());
        assert!(traced(|| drop(Announced(1))).is_empty());
        // the claim does not outlive its drop: a later concrete drop announces nothing
        assert!(traced(|| { drop_generic(Plain { _inner: Announced(1) }); drop(Announced(2)); }).is_empty());
    }

    #[test]
    fn untraced_generic_drops_record_nothing() {
        set_tracing(false);
        drop_generic(Announced(1));
        assert!(take().is_empty());
    }

    #[test]
    fn an_owed_loans_end_is_recorded_by_the_first_claimed_generic_drop_only() {
        // D-889: a value with cleanup records the block's `loans-end` before its `drop`
        assert_eq!(traced(|| { owe_loans_end(); drop_generic(Some(Announced(1))); settle_loans_end(); }), ["loans-end", "drop Announced"]);
        // a value without cleanup stays quiet, and the debt goes to the next claimed drop of the same exit
        assert!(traced(|| { owe_loans_end(); drop_generic(Plain { _inner: Announced(1) }); settle_loans_end(); }).is_empty());
        assert_eq!(
            traced(|| { owe_loans_end(); drop_generic(5u8); drop_generic(Announced(1)); drop_generic(Announced(2)); settle_loans_end(); }),
            ["loans-end", "drop Announced", "drop Announced"]
        );
        // a settled debt does not reach a later exit's drop, and an absent value settles nothing
        assert_eq!(traced(|| { owe_loans_end(); drop_generic(None::<Announced>); settle_loans_end(); drop_generic(Announced(1)); }), ["drop Announced"]);
    }

    #[test]
    fn untraced_runs_owe_nothing() {
        set_tracing(false);
        owe_loans_end();
        drop_generic(Announced(1));
        settle_loans_end();
        assert!(take().is_empty());
    }

    #[test]
    fn optional_names_peel_only_whole_layers() {
        let own = std::any::type_name::<Announced>();
        assert!(names_value(std::any::type_name::<Option<Announced>>(), own));
        assert!(!names_value(std::any::type_name::<Vec<Announced>>(), own));
        assert!(!names_value(std::any::type_name::<Option<Plain>>(), own));
    }
}
