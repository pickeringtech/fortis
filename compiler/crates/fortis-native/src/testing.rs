//! Native test adapter. Generation, reduction and replay live in fortis-runtime.
#![forbid(unsafe_code)]
use crate::CaseResult;
pub use fortis_runtime::testing::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
thread_local! { static TRIAL: RefCell<Option<(u64, BTreeSet<String>)>> = const { RefCell::new(None) }; }
// The running case has ended: its budget ran out (X-871).
thread_local! { static ENDED: Cell<bool> = const { Cell::new(false) }; }
// Above zero while a program's `equals` or `compare` runs that an operator or the library reached implicitly (X-871).
thread_local! { static UNSTEPPED: Cell<u32> = const { Cell::new(0) }; }
// The steps left to the outermost implicit call running, and to the cleanups of the running case once it has ended;
// a case whose region ran out has its remaining cleanups abandoned (X-873).
thread_local! { static IMPLICIT_LEFT: Cell<u64> = const { Cell::new(0) }; }
thread_local! { static CLEANUP_LEFT: Cell<u64> = const { Cell::new(0) }; }
thread_local! { static ABANDONED: Cell<bool> = const { Cell::new(false) }; }
/// While alive, the program's code takes no step: a program's own `equals` or `compare` reached implicitly, through
/// an operator or a library operation (a `Set` or `Map` lookup, a sort, a list's equality), and everything it runs.
/// How often the library calls it is the library's business, so the count would otherwise depend on the runner
/// (14.3, X-871). A call written `a.equals(b)` takes its step. The steps inside the outermost such call count against
/// a ceiling of their own, the same on every runner since one call runs the same code (X-873).
pub struct Unstepped(());
impl Unstepped {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        UNSTEPPED.with(|u| {
            if u.get() == 0 {
                IMPLICIT_LEFT.with(|l| l.set(steps::ceiling()));
            }
            u.set(u.get() + 1)
        });
        Unstepped(())
    }
}
impl Drop for Unstepped {
    fn drop(&mut self) {
        let outermost = UNSTEPPED.with(|u| {
            u.set(u.get().saturating_sub(1));
            u.get() == 0
        });
        if outermost && TRIAL.with(|t| t.borrow().is_some()) {
            steps::region(steps::ceiling().saturating_sub(IMPLICIT_LEFT.with(Cell::get)));
        }
    }
}
// The type whose `equals` or `compare` a call written on a type parameter is about to reach (D-993).
thread_local! { static WRITTEN: Cell<Option<&'static str>> = const { Cell::new(None) }; }
impl Unstepped {
    /// The program's `equals` or `compare` of `T`: an implicit call takes no step (X-871), but the call written
    /// `a.equals(b)` or `a.compare(b)` on a type parameter, which reaches it through `PartialEq` or `PartialOrd`, takes
    /// its steps as every written call does (14.3; D-993). Only the call written reaches it so: the mark names the type,
    /// and an implementation the call reaches first, a derived one comparing fields, leaves it for nothing else.
    pub fn of<T: ?Sized>() -> Option<Self> {
        let name = std::any::type_name::<T>();
        if WRITTEN.with(|w| w.get() == Some(name)) {
            WRITTEN.with(|w| w.set(None));
            None
        } else {
            Some(Self::new())
        }
    }
}
/// While alive, the next `equals` or `compare` of `T` that the program wrote is the call written on a type parameter
/// (D-993); dropped, the mark goes, whether that call reached it or not.
pub struct Written(Option<&'static str>);
impl Written {
    pub fn of<T: ?Sized>() -> Self {
        Written(WRITTEN.with(|w| w.replace(Some(std::any::type_name::<T>()))))
    }
}
impl Drop for Written {
    fn drop(&mut self) {
        let saved = self.0;
        WRITTEN.with(|w| w.set(saved));
    }
}
/// Whether a test case is running on this thread: its budget, coverage and expectations belong to this thread, so
/// blocking work it launches runs here, on the logical schedule (D-1526).
pub fn in_case() -> bool {
    TRIAL.with(|t| t.borrow().is_some())
}
struct BudgetEnded;
/// The case's remaining cleanups were abandoned (X-873): its verdict stays what it was when it ended.
struct CleanupAbandoned;
/// A block of the program ran: its line is covered.
pub fn tick(line: u32) {
    TRIAL.with(|t| {
        if let Some((_, cov)) = t.borrow_mut().as_mut() {
            cov.insert(line.to_string());
        }
    });
}
enum Charge {
    Go,
    Hang,
    Abandon,
}
/// Charge one step to the region it is in (14.3, X-870, X-871, X-873): inside an implicit `equals` or `compare`, that
/// call's ceiling; once the case has ended (its budget ran out, or an expectation failed and it is returning or
/// unwinding), the allowance of its cleanups; otherwise the case's budget. An implicit call that runs out in a live
/// case is a hang; a region that runs out once the case has ended abandons the case's remaining cleanups.
fn charge() -> Charge {
    if TRIAL.with(|t| t.borrow().is_none()) {
        return Charge::Go;
    }
    if ABANDONED.with(Cell::get) {
        return Charge::Abandon;
    }
    let ended = std::thread::panicking() || ENDED.with(Cell::get);
    let region = if UNSTEPPED.with(Cell::get) > 0 { Some(&IMPLICIT_LEFT) } else if ended { Some(&CLEANUP_LEFT) } else { None };
    if let Some(region) = region {
        let out = region.with(|l| {
            let n = l.get();
            if n > 0 {
                l.set(n - 1);
            }
            n == 0
        });
        return match (out, ended) {
            (false, _) => Charge::Go,
            (true, false) => {
                ENDED.with(|e| e.set(true));
                Charge::Hang
            }
            (true, true) => {
                ABANDONED.with(|a| a.set(true));
                Charge::Abandon
            }
        };
    }
    let out = TRIAL.with(|t| match t.borrow_mut().as_mut() {
        Some((0, _)) => true,
        Some((fuel, _)) => {
            *fuel -= 1;
            false
        }
        None => false,
    });
    if out {
        ENDED.with(|e| e.set(true));
        Charge::Hang
    } else {
        Charge::Go
    }
}
/// One step of the case's budget (LR 14.3, X-870): a call of a function, method, closure or cleanup written in the
/// program, or one pass of a loop written in it; a case that runs out is a possible hang. Once the case has ended (its
/// budget ran out, or it is unwinding from a failed expectation) its budget is disarmed: the cleanups its unwinding
/// runs take no step of it (X-871), only of their own allowance (X-873). When that runs out in code a cleanup calls,
/// the code is left by unwinding; while the thread is already unwinding, that nested unwinding ends at the cleanup's
/// `cleanup_body` (X-874). A cleanup's own body is left by `cleanup_step`'s early return.
pub fn step() {
    match charge() {
        Charge::Go => {}
        Charge::Hang => std::panic::resume_unwind(Box::new(BudgetEnded)),
        Charge::Abandon => std::panic::resume_unwind(Box::new(CleanupAbandoned)),
    }
}
/// The body of a cleanup (X-873, X-874, X-878). While the thread unwinds from the case's ending (a failed `expect`
/// inside a closure, or a budget that ran out), a nested unwinding out of code the body calls ends here, whatever
/// ended it: a closure's failed `expect`, an abandonment, a budget or a clock that ran out. The cleanup is over and
/// the case's own unwinding goes on, keeping the verdict it ended with (the first failure stands), as on the
/// interpreter and the VM. Resuming the nested unwinding out of `Drop` while the thread already unwinds would abort
/// the whole test binary, so it is never resumed; a never-ending function a cleanup calls cannot hang the run either.
/// Outside an unwinding the body runs as written, and anything that ends it unwinds to the test runner.
pub fn cleanup_body<T>(body: impl FnOnce() -> T) {
    if !std::thread::panicking() {
        body();
        return;
    }
    // every payload a test raises (`ExpectFailed`, `BudgetEnded`, `ClockOverflow`, `CleanupAbandoned`) and any other
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
}
/// A step in a cleanup's own body (its call, a pass of its loops): true when the case's remaining cleanups are
/// abandoned, and the generated cleanup then returns at once, never unwinding inside `Drop` (X-873).
pub fn cleanup_step() -> bool {
    match charge() {
        Charge::Go => false,
        Charge::Hang => std::panic::resume_unwind(Box::new(BudgetEnded)),
        Charge::Abandon => true,
    }
}
/// A failed expectation ends the running case, after its evidence is shown: the cleanups its return runs take no
/// step (X-871). The evidence is kept, so a cleanup abandoned while the case returns, or one whose closure then fails,
/// leaves the failure standing (X-873, X-878). A case that has already ended keeps the ending it had.
pub fn end_case(evidence: &str) {
    if TRIAL.with(|t| t.borrow().is_some()) && !ENDED.with(Cell::get) && !std::thread::panicking() {
        ENDED.with(|e| e.set(true));
        FAILED.with(|f| *f.borrow_mut() = Some(evidence.to_string()));
    }
}
thread_local! { static FAILED: RefCell<Option<String>> = const { RefCell::new(None) }; }
pub enum Test {
    Example(String, String, Box<dyn FnOnce() -> CaseResult>),
    Capabilities(String, String, Vec<&'static str>, Box<dyn FnOnce(&crate::test_capabilities::Supplied) -> CaseResult>),
    Property(String, Json, Box<dyn Fn(&Json) -> CaseResult>),
}
fn evidence(text: &str) -> Json { expectation_evidence(text) }

fn execute(quiet: bool, run: impl FnOnce() -> CaseResult) -> (String, Json, BTreeSet<String>) {
    // each activation's metric registry starts empty, so a server the test starts counts its requests alone
    // (LR 14's fresh state; D-1060, X-947)
    fortis_runtime::metrics::registry().reset();
    let budget = steps::budget();
    TRIAL.with(|s| *s.borrow_mut() = Some((budget, BTreeSet::new())));
    ENDED.with(|e| e.set(false));
    ABANDONED.with(|a| a.set(false));
    CLEANUP_LEFT.with(|l| l.set(steps::ceiling()));
    FAILED.with(|f| *f.borrow_mut() = None);
    crate::records::quiet(quiet);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
    steps::region(steps::ceiling().saturating_sub(CLEANUP_LEFT.with(Cell::get)));
    crate::records::quiet(false);
    let (remaining, coverage) = TRIAL.with(|s| s.borrow_mut().take().unwrap());
    ENDED.with(|e| e.set(false));
    ABANDONED.with(|a| a.set(false));
    let failed = FAILED.with(|f| f.borrow_mut().take());
    steps::spend(budget, remaining);
    let (status, ev) = match result {
        // the case ended with a failed expectation: a failure after it (a cleanup's closure, an abandonment) does not
        // replace it, the first failure stands (X-873, X-878)
        _ if failed.is_some() => ("fail", evidence(failed.as_deref().unwrap_or(""))),
        Ok(CaseResult::Pass) => ("pass", Json::obj([] as [(&str, Json); 0])),
        Ok(CaseResult::Fail(e)) => ("fail", evidence(&e)),
        Ok(CaseResult::Unbuilt(e)) => ("error", evidence(&e)),
        Err(payload) => match payload.downcast::<crate::ExpectFailed>() {
            Ok(e) => ("fail", evidence(&e.0)),
            Err(payload) if payload.is::<BudgetEnded>() || payload.is::<CleanupAbandoned>() => (
                "error",
                Json::obj([
                    ("actual", Json::str("hang: execution budget exhausted")),
                    (
                        "expected",
                        Json::str("the case completes within its budget"),
                    ),
                    ("line", Json::Int(0)),
                ]),
            ),
            Err(other) if other.is::<crate::test_capabilities::ClockOverflow>() => (
                "error", Json::obj([("actual", Json::str("defect numeric.overflow")), ("expected", Json::str("no defect")), ("line", Json::Int(0))])
            ),
            Err(other) => std::panic::resume_unwind(other),
        },
    };
    (status.into(), ev, coverage)
}
fn emit(j: &Json) {
    if let Json::Obj(m) = j {
        // each value as every runtime record writes it (X-1295): a test's name and evidence are the program's text
        crate::records::emit(m.iter().map(|(k, v)| (k.as_str(), fortis_runtime::records::json_line(v))).collect());
    }
}
pub fn run(file: &str, tests: Vec<Test>) -> i32 {
    let _output_drain = fortis_runtime::output::Drain;
    crate::stack::init();
    crate::records::set_file(file);
    let _ = fortis_runtime::telemetry::mode();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let o = match Options::parse(
        &args,
        format!(
            "fortis test {}",
            shell_quote(&std::env::var("FORTIS_TEST_SOURCE").unwrap_or_else(|_| file.to_string()))
        ),
        "native",
    ) {
        Ok(o) => o,
        Err(e) => {
            emit(&error("runner", "options", &e));
            return 1;
        }
    };
    crate::snapshot::set_up(file, o.update_snapshots);
    let replay = o.replay.as_ref().map(|path| read_replay(path));
    let replay_error = replay.as_ref().and_then(|r| r.as_ref().err());
    let replay_title = replay.as_ref().and_then(|r| r.as_ref().ok())
        .and_then(|j| j.get("test").and_then(Json::as_str).map(str::to_string));
    let (mut passed, mut failed) = (0, 0);
    for t in tests {
        let records = match t {
            Test::Example(title, case, f) => {
                if o.replay.is_some() || !o.selected(&title, &case) {
                    continue;
                }
                let (s, ev, _) = execute(false, f);
                vec![result(&title, &case, &s, ev)]
            }
            Test::Capabilities(title, case, kinds, f) => {
                if o.replay.is_some() || !o.selected(&title, &case) { continue; }
                let seed = o.seed.unwrap_or_else(|| fnv(&title));
                match crate::test_capabilities::Supplied::new(&kinds, seed) {
                    Ok(supplied) => {
                        let (s, ev, _) = execute(false, || f(&supplied));
                        let mut record = result(&title, &case, &s, ev);
                        supplied.evidence(&mut record, &s);
                        vec![record]
                    },
                    Err(e) => vec![error(&title, &case, &format!("cannot supply test capabilities: {e}"))],
                }
            }
            Test::Property(title, d, f) => {
                if o.test.as_ref().map_or(false, |n| *n != title)
                    || o.replay.is_some() && replay_title.as_ref() != Some(&title)
                {
                    continue;
                }
                property(&title, &d, &o, |v, quiet| execute(quiet, || f(v)))
            }
        };
        for r in records {
            if r.get("kind").and_then(Json::as_str) == Some("test-result") {
                if r.get("status").and_then(Json::as_str) == Some("pass") {
                    passed += 1;
                } else {
                    failed += 1;
                }
            }
            emit(&r);
        }
    }
    if passed + failed == 0 && (o.test.is_some() || o.case.is_some() || o.replay.is_some()) {
        failed += 1;
        emit(&error(
            "runner",
            "selection",
            selection_reason(replay_error.map(String::as_str)),
        ));
    }
    crate::host::release_dev_root();
    crate::records::flush();
    steps::report();
    emit(&Json::obj([
        ("kind", Json::str("test-summary")),
        ("passed", Json::Int(passed)),
        ("failed", Json::Int(failed)),
        ("rule", Json::str("PROG-TST-01")),
    ]));
    fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, &format!("{passed} passed, {failed} failed"));
    if failed > 0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_evidence_and_budget() {
        assert_eq!(
            evidence("expect:12:actual=3 expected=4").get("line"),
            Some(&Json::Int(12))
        );
        // a case may take CASE_STEPS steps (X-870): the next one ends it; a covered block spends none
        let (status, _, cov) = execute(false, || {
            for _ in 0..CASE_STEPS {
                step();
            }
            tick(1);
            CaseResult::Pass
        });
        assert_eq!((status.as_str(), cov.len()), ("pass", 1));
        let (status, ev, _) = execute(false, || {
            for _ in 0..=CASE_STEPS {
                step();
            }
            CaseResult::Pass
        });
        assert_eq!(status, "error");
        assert!(ev.get("actual").unwrap().as_str().unwrap().contains("hang"));
    }

    /// A value whose cleanup calls a function that never ends, as a lowered cleanup does (X-874).
    struct CallsForever;
    impl Drop for CallsForever {
        fn drop(&mut self) {
            cleanup_body(|| {
                if cleanup_step() {
                    return;
                }
                loop {
                    step();
                }
            });
        }
    }

    #[test]
    fn a_cleanup_calling_forever_while_the_case_unwinds_is_abandoned() {
        // a failed `expect` inside a closure unwinds: the case keeps its failure, and the run goes on (X-874)
        let (status, ev, _) = execute(false, || {
            let _g = CallsForever;
            end_case("expect:7:actual=false expected=true");
            crate::expect_failed("expect:7:actual=false expected=true".into())
        });
        assert_eq!((status.as_str(), ev.get("line")), ("fail", Some(&Json::Int(7))));
        // a case that ran out of budget unwinds too: it reads as a hang (D-992)
        let (status, ev, _) = execute(false, || {
            let _g = CallsForever;
            loop {
                step();
            }
        });
        assert_eq!(status, "error");
        assert!(ev.get("actual").unwrap().as_str().unwrap().contains("hang"));
        // and the next case runs with a fresh allowance
        let (status, _, _) = execute(false, || CaseResult::Pass);
        assert_eq!(status, "pass");
    }

    /// A value whose cleanup calls a closure of the test that fails its `expect`, as a lowered cleanup does: the
    /// cleanup depth is a guard, as the generated `Drop` holds it (X-878).
    struct CallsFailing(&'static str);
    impl Drop for CallsFailing {
        fn drop(&mut self) {
            let _depth = crate::records::CleanupDepth::enter();
            let ev = self.0;
            cleanup_body(|| {
                if cleanup_step() {
                    return;
                }
                crate::expect_failed(ev.into())
            });
        }
    }

    #[test]
    fn a_cleanup_closure_failing_after_the_case_ended_keeps_the_first_failure() {
        // two values whose closures fail in a passing case: the first failure stands, nothing aborts
        let (status, ev, _) = execute(false, || {
            let _a = CallsFailing("expect:1:actual=1 expected=== 2");
            let _b = CallsFailing("expect:3:actual=3 expected=== 4");
            CaseResult::Pass
        });
        assert_eq!((status.as_str(), ev.get("line")), ("fail", Some(&Json::Int(3))));
        // a closure's failure unwinds first: the cleanup's later failure ends there
        let (status, ev, _) = execute(false, || {
            let _h = CallsFailing("expect:5:actual=5 expected=== 6");
            crate::expect_failed("expect:2:actual=2 expected=== 0".into())
        });
        assert_eq!((status.as_str(), ev.get("line")), ("fail", Some(&Json::Int(2))));
        // a top-level `expect` failed and the case returns: the cleanup's failure does not replace it
        let (status, ev, _) = execute(false, || {
            let _h = CallsFailing("expect:5:actual=5 expected=== 6");
            end_case("expect:1:actual=1 expected=== 2");
            CaseResult::Fail("expect:1:actual=1 expected=== 2".into())
        });
        assert_eq!((status.as_str(), ev.get("line")), ("fail", Some(&Json::Int(1))));
        // the budget ran out: the case stays a hang
        let (status, ev, _) = execute(false, || {
            let _h = CallsFailing("expect:7:actual=7 expected=== 8");
            loop {
                step();
            }
        });
        assert_eq!(status, "error");
        assert!(ev.get("actual").unwrap().as_str().unwrap().contains("hang"));
        // and the cleanup depth is back to zero: a later `report` is the program's, not a cleanup's
        assert_eq!(crate::records::cleanup_depth(), 0);
    }
}
