//! The runtime of natively lowered Fortis programs (Delivery Programme 5.3; DEL-36): the typed intrinsics of the
//! core library, the display form, failures and the record stream, built on the exact semantics of fortis-runtime
//! so that native code, the VM and the interpreter agree. Generated application crates carry
//! `#![forbid(unsafe_code)]`; so does this crate's own code, except for the allocator probe of the `alloc-probe`
//! feature (SP-04-async), whose counting global allocator is the one `unsafe` impl written here and is never in a
//! production build. The join tree (task_join.rs) also relies on audited `unsafe` it does not write: the pinned
//! projections that the unchanged, checksummed pin-project-lite 0.2.17 macros expand to, through the
//! fortis-pin-project path crate (X-1145, D-1838).
#![cfg_attr(not(feature = "alloc-probe"), forbid(unsafe_code))]
#![cfg_attr(feature = "alloc-probe", deny(unsafe_code))]

pub mod codec;
pub mod collections;
pub mod fixed;
pub mod config;
pub mod convert;
pub mod hash;
pub mod failure;
pub mod host;
pub mod test_capabilities;
pub mod numeric;
pub mod pool;
#[cfg(feature = "alloc-probe")]
pub mod probe;
pub mod pyrandom;
pub mod records;
/// `fortis.regex` (16.2; X-1405): fortis-runtime's engine.
pub mod regex;
pub mod shared;
pub mod show;
pub mod snapshot;
// `OrderedMap` (6.7; X-1174), stream O
pub mod sorted_map;
pub mod stack;
pub mod task;
pub mod trace;
pub mod text;
// the token verifiers' signatures need ring, which only the HTTP runtime links (X-930, X-926)
#[cfg(feature = "http")]
pub mod tokens;
#[cfg(feature = "http")]
pub mod passwords;
// the host and the handlers' values of an `application` (v0.3 R1, R5; X-923), in the HTTP runtime alone
#[cfg(feature = "http")]
pub mod http;
// the mail kit (Platform 4.7; X-1419), whose sessions go through the HTTP runtime's sockets and TLS
#[cfg(feature = "http")]
pub mod mail;
// `fortis.security.issuers`: an issuer's key set, reached through the HTTP client (X-1417)
#[cfg(feature = "http")]
pub mod issuers;
// `fortis.security.testing`'s local issuer, in a test build alone (X-1417)
#[cfg(feature = "testing")]
pub mod security_testing;
// `fortis.security.openid`: sign-in through an OpenID Connect issuer, its flows in the data kit's SQLite (X-1418)
#[cfg(all(feature = "http", feature = "data"))]
pub mod openid;
// the jobs and schedules of an `application` head (Platform 5.5; X-1410), on the HTTP runtime's host
#[cfg(feature = "http")]
pub mod jobs;

pub use collections::{OrderedMap, OrderedSet};
pub use sorted_map::SortedMap;
pub use failure::{outcome_err, Dyn, Failure, IntoDyn, Outcome, Report};
pub use fortis_runtime::{float, Decimal, Rounding};
pub use numeric::{Duration, Timestamp};

/// The package's version, for the trace resource's `service.version` (Platform 6.6; X-1412): the generated `main` of a
/// package's program calls it first (`fortis_lower::with_service_version`).
pub fn set_service_version(version: &str) {
    fortis_runtime::tracing::set_service_version(version);
}
pub use shared::{drop_loan_payload, LoanPayload, AtomicBool, AtomicInt, Guard, IntoMaybeOwned, MaybeOwned, Mutex, Shared, WeakRef};
pub use show::Show;

/// The value of an intrinsic whose signature is infallible but whose operation can still fail on an input the
/// static layers proved impossible (an overflow): a defect if the proof was wrong.
#[inline]
pub fn value<T>(o: Outcome<T>) -> T {
    match o {
        Ok(v) => v,
        Err(f) => defect(f.code),
    }
}

/// A defect (10.8): the program stops at once with a `defect` record; no cleanup runs. Raised in blocking-pool work,
/// the process ends when the scheduler reaches that work, after the output that logically precedes it (D-1526).
#[inline]
pub fn defect(class: &str) -> ! {
    records::defect_frames();
    records::defect(class, &task::running_task());
    pool::end_work(pool::Ending::Defect);
    defect_exit()
}

/// The end of a defect, once its records are written.
pub(crate) fn defect_exit() -> ! {
    test_capabilities::release();
    host::release_dev_root();
    records::flush();
    fortis_runtime::metrics::write_file(); // the registry's exposition, however the program ends (X-908)
    fortis_runtime::output::flush();
    // the program's defect status, as on the interpreter and the VM (D-59.2)
    std::process::exit(fortis_runtime::failure::EXIT_DEFECT)
}

/// `dynamic` typed as whatever its context needs (it never returns).
#[inline]
pub fn dynamic_t<T>(message: &str) -> T {
    dynamic(message)
}

/// A dynamic check the static layers exclude (the interpreter's `dynamic:` outcome): exit 2 with the message.
#[inline]
pub fn dynamic(message: &str) -> ! {
    pool::end_work(pool::Ending::Dynamic(message.to_string()));
    test_capabilities::release();
    host::release_dev_root();
    records::flush();
    fortis_runtime::metrics::write_file();
    fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("dynamic:{message}"));
    fortis_runtime::output::flush();
    std::process::exit(2)
}

/// Run `main`: an unhandled failure is reported and the process exits 1 (10.6).
#[inline]
pub fn run_main(file: &str, main: impl FnOnce() -> Outcome<()>) -> i32 {
    let _output_drain = fortis_runtime::output::Drain;
    // its records are text on a terminal and JSON lines otherwise, as `fortis run` writes them (LR 4.6, 13; X-1365)
    fortis_runtime::records::write_as_text(std::io::IsTerminal::is_terminal(&std::io::stderr()));
    stack::init();
    records::set_file(file);
    // the telemetry adapter opens its channel before any frame completes (SP-09 design 3.1.5)
    let _ = fortis_runtime::telemetry::mode();
    let code = match main() {
        Ok(()) => 0,
        Err(f) => {
            records::report(&f, "main");
            1
        }
    };
    #[cfg(feature = "alloc-probe")]
    probe::report();
    pool::report();
    test_capabilities::release();
    host::release_dev_root();
    records::flush();
    fortis_runtime::metrics::write_file();
    code
}

/// A false `expect` inside a closure of a test: unwinds to the test runner, which fails the case (test builds
/// are built with `panic = "unwind"`; the panic hook is not run).
pub struct ExpectFailed(pub String);

pub fn expect_failed(evidence: String) -> ! {
    std::panic::resume_unwind(Box::new(ExpectFailed(evidence)))
}

/// One case of a test or property: a failure or a false `expect` fails it (14).
pub enum CaseResult {
    Pass,
    Fail(String),
    /// a test the builder could not lower: the result record stays `unbuilt`, and the summary counts it as failed
    Unbuilt(String),
}

/// `expect cond`: a false condition fails the case with its evidence.
#[inline]
pub fn expect(cond: bool, evidence: impl FnOnce() -> String) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(evidence())
    }
}

/// Run every test case, emitting one test-result record each; prints `N passed, M failed`.
/// An unbuilt test counts as a failure: a test that was not built did not pass (D-55).
pub fn run_tests(file: &str, cases: Vec<(String, String, Box<dyn FnOnce() -> CaseResult>)>) -> i32 {
    let _output_drain = fortis_runtime::output::Drain;
    stack::init();
    records::set_file(file);
    // the telemetry adapter opens its channel before any frame completes (SP-09 design 3.1.5)
    let _ = fortis_runtime::telemetry::mode();
    let (mut passed, mut failed, mut unbuilt) = (0, 0, 0);
    for (test, case, run) in cases {
        let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
            Ok(r) => r,
            Err(payload) => match payload.downcast::<ExpectFailed>() {
                Ok(e) => CaseResult::Fail(e.0),
                Err(other) => std::panic::resume_unwind(other),
            },
        };
        match result {
            CaseResult::Unbuilt(why) => {
                unbuilt += 1;
                records::test_result(&test, &case, "unbuilt", &why);
            }
            CaseResult::Pass => {
                passed += 1;
                records::test_result(&test, &case, "pass", "");
            }
            CaseResult::Fail(ev) => {
                failed += 1;
                records::test_result(&test, &case, "fail", &ev);
            }
        }
    }
    test_capabilities::release();
    host::release_dev_root();
    records::flush();
    // an unbuilt test is a failure. The summary stays `N passed, M failed`: the docset's "every test passes"
    // check matches that shape, and M counts tests that did not pass (D-55).
    let reported_failed = failed + unbuilt;
    fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, &format!("{passed} passed, {reported_failed} failed"));
    if reported_failed > 0 { 1 } else { 0 }
}

pub mod testing;

#[cfg(feature = "data")]
pub mod data;

pub use fortis_runtime::web;
