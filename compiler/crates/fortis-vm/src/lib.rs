//! The Fortis development VM (Delivery Programme 2.1, 6.1; DEL-35): executes the typed IR (fortis-mir) with tagged
//! values and reference counts, and reports a run in the form the conformance harness compares with the
//! definitional interpreter's. Safe Rust only, as the runtime and native code are: the shared request state of the
//! v0.3 host is free of data races because no backend adds `unsafe` of its own (R4, DQ7; X-933).
#![forbid(unsafe_code)]

pub mod codec;
pub mod fixed;
// the token verifiers' signatures on ring (v0.3 R19, X-926): fortis-runtime's one file, compiled here too, over its auth core
mod auth {
    pub use fortis_runtime::auth::*;
}
#[path = "../../fortis-runtime/src/auth_ring.rs"]
mod auth_ring;
pub mod config;
pub mod convert;
pub mod executor;
pub mod generation;
pub mod http;
pub mod intrinsics;
pub mod machine;
/// The mail kit's values (Platform 4.7; X-1419).
mod mail;
pub mod pyrandom;
pub mod render;
pub mod session;
pub mod sync;
pub mod testing;
pub mod value;

use std::collections::HashMap;

use fortis_mir::model::Program;

use machine::{Exit, Flow, Halt, Vm};
use value::{display, Value};

/// The failure lines a run wrote to standard error when they were reported (`Vm::stream_failures`; D-1860), so that
/// the harness, which writes a kept run's lines when it ends, writes none of them twice: one count per line, since two
/// failures may write the same line.
pub mod streamed {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Turn streaming on for this process: the `fortisc vm` harness alone, which writes a kept run's records when it
    /// ends and checks each line against `take`. A test run forwards its records itself, so it never streams them, and
    /// nothing is written twice (D-3087).
    pub fn enable() {
        ON.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a kept run's hosted handlers stream their failure lines.
    pub fn enabled() -> bool {
        ON.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn written() -> &'static Mutex<HashMap<String, usize>> {
        static W: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
        W.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// Write `line` to standard error now, through the ordered output channel, and count it.
    pub fn write(line: &str) {
        *written().lock().unwrap_or_else(|e| e.into_inner()).entry(line.to_string()).or_insert(0) += 1;
        fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, line);
    }

    /// Whether `line` was written already: true once for each time `write` wrote it.
    pub fn take(line: &str) -> bool {
        let mut w = written().lock().unwrap_or_else(|e| e.into_inner());
        match w.get_mut(line) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        }
    }
}

/// What a run observed: console lines, then `fail:<code>`, `defect:<class>` or `dynamic:<message>`, joined with `|`
/// (conformance/tools/execute_check.py), with the trace and the emitted records.
pub struct Observed {
    pub text: String,
    pub out: Vec<String>,
    pub trace: Vec<String>,
    pub reports: Vec<machine::Record>,
    /// runtime-failure JSON lines, one per report, for stderr (the harness `record:` lines stay separate)
    pub failure_lines: Vec<String>,
    pub exit_code: i32,
    /// OS threads the run started for tasks (0 for a run that launched nothing)
    pub threads: usize,
    /// the dynamic check that stopped the run (exit 2), its message as the interpreter words it: `no main`, `{1: 2} is
    /// not Hashable`. `fortis run --vm` writes it as `fortis run` does, `dynamic check failed: <message>` (X-1296;
    /// D-1958). None for a run that a dynamic check did not stop.
    pub dynamic: Option<String>,
}

/// A run's host: where its console lines and runtime records go (LR 15; X-1296, D-1959).
#[derive(Clone, Default)]
pub enum Host {
    /// Kept in the `Observed`, for the conformance harness (`fortisc vm`), which writes them after the run.
    #[default]
    Kept,
    /// Written when the program writes them, in program order, as the interpreter and native code write them:
    /// `fortis run --vm` (`fortisc vm --program`, D-59.3).
    Live(Live),
}

/// The live host's channel: each console line to standard output and each runtime record to standard error, as its
/// JSON line (`fortis_runtime::records::json_line`) or its text (`render::record_text`), through `sink`.
#[derive(Clone)]
pub struct Live {
    pub json: bool,
    /// the one ordered channel the lines go to: `fortis_runtime::output::line`, the channel native code writes to
    /// (X-813), unless a test collects them
    pub sink: std::sync::Arc<dyn Fn(fortis_runtime::output::Stream, &str) + Send + Sync>,
}

impl Live {
    /// The process's standard output and standard error, through the ordered output channel.
    pub fn standard(json: bool) -> Live {
        Live { json, sink: std::sync::Arc::new(fortis_runtime::output::line) }
    }

    /// A console line the program printed.
    pub fn console(&self, line: &str) {
        (self.sink)(fortis_runtime::output::Stream::Stdout, line);
    }

    /// A runtime record the run emitted, in the VM's flat form: its JSON line or its text, as the interpreter writes
    /// it. A harness-only entry (a session's `print` or `frame`) is no record and is not written.
    pub fn record(&self, rec: &machine::Record) {
        if let Some((json, order)) = record_json(rec) {
            let line = if self.json { fortis_runtime::records::json_line(&json) } else {
                use std::io::IsTerminal;
                fortis_diag::colour::paint(render::record_text(&json, order.as_deref()), std::io::stderr().is_terminal())
            };
            (self.sink)(fortis_runtime::output::Stream::Stderr, &line);
        }
    }
}

/// The order in which a record's text form lists its named fields (LR 10.3, 13; X-1227, D-1755): a log's fields in
/// the order its statement writes them, a failure's payload in the order its error declares them (the order the VM
/// keeps it in), an observation's fields in the order its activation captured them or its `record` statement names
/// them (D-1915). The JSON record sorts its keys; every runner's text keeps this order, as the interpreter's does.
/// `rec` is the VM's flat record and `json` the record written for it; `None` for a record with no named fields.
pub fn text_order(rec: &machine::Record, json: &fortis_diag::Json) -> Option<Vec<String>> {
    let get = |key: &str| rec.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    match get("kind") {
        Some("log") => get("field_order").map(|order| order.split(',').filter(|k| !k.is_empty()).map(str::to_string).collect()),
        Some("runtime-failure") => Some(testing::payload_order(get("payload").unwrap_or(""), json)),
        Some("observation-frame" | "observation-event") => Some(testing::field_order(get("fields").unwrap_or(""), json.get("fields"))),
        _ => None,
    }
}

/// The runtime records of a run as the interpreter writes them on standard error, in emission order, each with its
/// text order (`text_order`): `record_json` of each record the run kept. Harness-only entries are left out.
pub fn records(o: &Observed) -> Vec<(fortis_diag::Json, Option<Vec<String>>)> {
    o.reports.iter().filter_map(record_json).collect()
}

/// One record the run kept in the harness's flat form as the interpreter writes it, with its text order
/// (`text_order`): a failure's record is the JSON it carries (`__json`); an observation's is the structured record it
/// keeps; a log's fields are its JSON object. A harness-only entry (a session's `print` or `frame`) is no record: None.
/// The live host writes each record through this as it happens, and `records` lists a kept run's.
pub fn record_json(rec: &machine::Record) -> Option<(fortis_diag::Json, Option<Vec<String>>)> {
    use fortis_diag::Json;
    let get = |key: &str| rec.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let plain = |rule: Option<&str>| {
        let mut fields: Vec<(&str, Json)> = rec.iter().filter(|(k, _)| !k.starts_with("__")).map(|(k, v)| {
            let n = if matches!(k.as_str(), "bound" | "dropped") { v.parse::<i64>().ok() } else { None };
            (k.as_str(), n.map(Json::Int).unwrap_or_else(|| Json::str(v)))
        }).collect();
        if let (Some(rule), None) = (rule, rec.iter().find(|(k, _)| k == "rule")) {
            fields.push(("rule", Json::str(rule)));
        }
        Json::obj(fields)
    };
    let json = match get("kind") {
        Some("runtime-failure") => get("__json").and_then(|l| Json::parse(l).ok()),
        Some("observation-frame" | "observation-event") => get("__test_json").and_then(|j| Json::parse(j).ok()),
        Some("log") => Some(log_record(rec)),
        Some("defect") => Some(plain(Some("LANG-10-06"))),
        Some("buffer-overflow") => Some(plain(Some("PROG-NFR-13"))),
        Some("audit" | "task-completion" | "task-lifecycle") => Some(plain(None)),
        _ => None,
    }?;
    let order = text_order(rec, &json);
    Some((json, order))
}

/// A log record as the interpreter writes it (LR 13): the flat record's entries, its `fields` as their JSON object,
/// and its rule; the field order is the text's (`text_order`), not the record's.
pub(crate) fn log_record(rec: &machine::Record) -> fortis_diag::Json {
    use fortis_diag::Json;
    let mut fields: Vec<(&str, Json)> = rec.iter().filter(|(k, _)| k != "field_order").map(|(k, v)| {
        (k.as_str(), if k == "fields" { Json::parse(v).unwrap_or_else(|_| Json::str(v)) } else { Json::str(v) })
    }).collect();
    fields.push(("rule", Json::str("LANG-13-04")));
    Json::obj(fields)
}

/// The least stack a VM thread that runs `main`, the tests or a server's handlers gets (reserved lazily by the
/// platform).
pub(crate) const RUN_STACK: usize = 1 << 30;

/// The host stack one activation takes, beyond its body's nesting: the evaluator's frames for a call. Measured at
/// 13 to 18 KiB in a release build; this is that with room to spare.
const ACTIVATION_STACK: usize = 64 << 10;

/// The host stack each level of a body's nesting adds to its activation: the evaluator recurses once per nested
/// block, statement and expression. Measured at 3 to 4.3 KiB in a release build (a nested `if` adds two levels,
/// 5.8 KiB; a nested call one to two, 4.3 KiB); this is that with room to spare.
const LEVEL_STACK: usize = 12 << 10;

/// The stack beyond the activations: what the runtime's own code (formatting, I/O, a value's display) uses at the
/// innermost activation.
const RESERVE_STACK: usize = 64 << 20;

/// The least stack a task thread gets.
pub(crate) const TASK_STACK: usize = 256 << 20;

/// The stack a thread that runs a task of `prog` needs (LR 10.8; X-1299, D-1976): every task may have
/// `MAX_DEPTH` live activations, and the evaluator recurses over the body it runs, so an activation takes host stack
/// in proportion to its body's nesting. Each thread is sized for `MAX_DEPTH` activations of the program's deepest
/// body, so the count, not the host stack, ends a deep recursion. An unoptimised build of the VM has larger frames
/// and gets four times as much.
pub fn stack_for(prog: &Program) -> usize {
    let scale = if cfg!(debug_assertions) { 4 } else { 1 };
    let per = ACTIVATION_STACK.saturating_add(LEVEL_STACK.saturating_mul(prog.max_nesting()));
    machine::MAX_DEPTH.saturating_mul(per).saturating_mul(scale).saturating_add(RESERVE_STACK)
}

/// The threads a run adds before any launch: the program runs on one runner thread while the caller's thread waits
/// for it, so one thread runs the program, as before (the thread probe counts it in the baseline, PROG-NFR-14).
pub const RUNNER_THREADS: usize = 1;

/// Run on a thread with a stack of `bytes` (reserved lazily by the platform): `stack_for` the program it runs.
pub(crate) fn on_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("fortis-vm".into())
            .stack_size(bytes)
            .spawn_scoped(s, f)
            .unwrap_or_else(|e| panic!("the VM cannot start a thread with the {bytes}-byte stack this program's nesting needs (LR 10.8): {e}"))
            .join()
            .expect("the VM thread")
    })
}

/// Run on a thread with the least stack: a development session, whose programs change while it runs.
pub(crate) fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    on_stack(RUN_STACK, f)
}

pub fn run_main(prog: &Program, file: &str, args: &[String], decl_files: &HashMap<String, String>) -> Observed {
    run_main_with(prog, file, args, decl_files, Host::Kept)
}

/// `run_main` with its host: `Host::Live` writes each console line and record as it happens (`fortis run --vm`).
pub fn run_main_with(prog: &Program, file: &str, args: &[String], decl_files: &HashMap<String, String>, host: Host) -> Observed {
    let _drain = fortis_runtime::output::Drain;
    let _ = fortis_runtime::telemetry::mode();
    // this run's metric registry (X-908): empty at the start, its exposition written however the run ends
    fortis_runtime::metrics::registry().reset();
    let _metrics = fortis_runtime::metrics::WriteAtEnd;
    on_stack(stack_for(prog).max(RUN_STACK), || run_main_here(prog, file, args, decl_files, host))
}

/// Removes the run's development root when the run ends, however it ends (D-1298).
struct ReleaseDevRoot;

impl Drop for ReleaseDevRoot {
    fn drop(&mut self) { intrinsics::release_dev_root(); }
}

/// A run that a dynamic check stopped before `main` began: nothing written, exit 2, and why.
fn stopped_before_main(message: &str) -> Observed {
    Observed { text: format!("dynamic:{message}"), out: vec![], trace: vec![], reports: vec![], failure_lines: vec![], exit_code: 2, threads: 0, dynamic: Some(message.into()) }
}

fn run_main_here(prog: &Program, file: &str, args: &[String], decl_files: &HashMap<String, String>, host: Host) -> Observed {
    let _root = ReleaseDevRoot;
    let mut vm = Vm::new(prog, file);
    vm.decl_files = decl_files.clone();
    vm.host = host;
    let entry = match &prog.entry {
        Some(e) => e.clone(),
        None => return stopped_before_main("no main"),
    };
    let fi = match vm.func_index(&entry) {
        Ok(i) => i,
        Err(_) => return stopped_before_main("no main"),
    };
    // each parameter of the entry `main` is supplied by its type (4.6, X-345): the command-line arguments for
    // `List[String]`, and for a capability type that capability, all created once, before `main` runs (11.6)
    let params: Vec<(String, String)> = prog.functions[fi].params.iter().map(|p| (p.name.clone(), entry_kind(&prog.functions[fi].locals[p.local as usize].ty))).collect();
    let caps = if params.iter().any(|(_, k)| k != "List") {
        match intrinsics::call(&mut vm, "Host.capabilities", vec![]) {
            Ok(c) => Some(c),
            Err(_) => return stopped_before_main("the capabilities could not be created"),
        }
    } else {
        None
    };
    let mut argv_bound = Vec::new();
    for (pname, kind) in params {
        let v = if kind == "List" {
            Value::list(args.iter().map(|a| Value::str(a)).collect())
        } else {
            match &caps {
                Some(Value::Obj(o)) => o.borrow().fields.iter().find(|(f, _)| &**f == fortis_names_field(&kind)).map(|(_, v)| v.clone()).unwrap_or(Value::Void),
                _ => Value::Void,
            }
        };
        argv_bound.push((pname, v));
    }
    let r = vm.call(fi, argv_bound, &[]);
    // an async main runs as the main task (4.6)
    let r = match r {
        Ok(Value::Future(f)) => match f.work.borrow_mut().take() {
            Some(w) => vm.run_work(w),
            None => machine::dynamic("main's future was already polled"),
        },
        other => other,
    };
    let finish = |mut vm: Vm, text: String, code: i32, dynamic: Option<String>| -> Observed {
        vm.flush_failures();
        let mut threads = 0;
        if let Some(s) = vm.sched.take() {
            threads = s.threads_started.load(std::sync::atomic::Ordering::Relaxed);
            s.shutdown();
        }
        Observed { text, out: vm.out, trace: vm.trace, reports: vm.reports, failure_lines: vm.failure_lines, exit_code: code, threads, dynamic }
    };
    // a run that stops at a dynamic check is observed as the console lines it printed, then `dynamic:<message>`, as
    // the interpreter observes it and as the defect path below does (D-53, D-398); the message is kept whole
    let halt = |vm: Vm, m: String| -> Observed {
        let mut parts = vm.out.clone();
        parts.push(format!("dynamic:{m}"));
        finish(vm, parts.join("|"), 2, Some(m))
    };
    // the result of main: a failure value, a defect (no cleanup, no drain), or success
    let failure = match r {
        Ok(v) if v.is_failure() => Some(v),
        Ok(_) => None,
        Err(Exit::Flow(Flow::Fail(v))) => Some(v),
        Err(Exit::Halt(Halt::Defect(k))) => {
            let task = vm.sched.as_ref().and_then(|s| s.lock().tasks[vm.task].defect_origin.clone()).unwrap_or_else(|| "main".into());
            // emitted as every record is, so the live host writes it when it happens (X-1296)
            vm.emit(vec![("kind".into(), "defect".into()), ("class".into(), k.clone()), ("task".into(), task)]);
            let mut parts = vm.out.clone();
            parts.push(format!("defect:{k}"));
            return finish(vm, parts.join("|"), fortis_runtime::failure::EXIT_DEFECT, None);
        }
        Err(Exit::Halt(Halt::Dynamic(m))) => return halt(vm, m),
        Err(Exit::Halt(Halt::Cancel)) => return halt(vm, "the main task was cancelled".into()),
        Err(Exit::Halt(Halt::Shutdown)) => return halt(vm, "shutdown".into()),
        Err(Exit::Flow(f)) => return halt(vm, format!("{f:?} escaped main")),
    };
    // detached tasks run to completion before main's own result is reported (their supervisor observes them)
    match vm.drain_detached() {
        Ok(()) => {}
        Err(Exit::Halt(Halt::Dynamic(m))) => return halt(vm, m),
        Err(Exit::Halt(Halt::Defect(k))) => {
            let mut parts = vm.out.clone();
            parts.push(format!("defect:{k}"));
            return finish(vm, parts.join("|"), fortis_runtime::failure::EXIT_DEFECT, None);
        }
        Err(_) => return halt(vm, "a detached task could not complete".into()),
    }
    let (suffix, code) = match failure {
        Some(v) => {
            vm.emit_report(&v, "main");
            let c = match &v {
                Value::Failure(f) => f.borrow().code.to_string(),
                other => display(other),
            };
            (Some(format!("fail:{c}")), 1)
        }
        None => (None, 0),
    };
    let mut parts = vm.out.clone();
    if let Some(s) = suffix {
        parts.push(s);
    }
    finish(vm, parts.join("|"), code, None)
}

/// The conformance view of the same test runner used by `fortisc test` (LR 14).
pub fn run_tests(prog: &Program, file: &str, decl_files: &HashMap<String, String>) -> Observed {
    run_tests_with_options(prog, file, &testing::Options { decl_files: decl_files.clone(), ..Default::default() })
}

pub fn run_tests_with_options(prog: &Program, file: &str, opts: &testing::Options) -> Observed {
    use fortis_diag::Json;
    let _drain = fortis_runtime::output::Drain;
    let result = testing::run(prog, file, opts);
    let failure_lines = result.records.iter().filter(|r| r.get("kind").and_then(Json::as_str) == Some("runtime-failure")).map(fortis_runtime::records::json_line).collect();
    let reports = result.records.iter().filter_map(|r| {
        if let Json::Obj(fields) = r {
            Some(fields.iter().map(|(k,v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_line()))).collect())
        } else { None }
    }).collect();
    Observed { text: format!("{} passed, {} failed", result.passed, result.failed), out: result.out,
        trace: result.trace, reports, failure_lines, exit_code: if result.failed > 0 { 1 } else { 0 }, threads: 0, dynamic: None }
}

/// The type name an entry `main` parameter is supplied by (4.6): `List` (the arguments) or a capability type.
fn entry_kind(t: &fortis_types::types::Type) -> String {
    match fortis_types::types::strip(t) {
        fortis_types::types::Type::Named(n) => n.name.clone(),
        _ => String::new(),
    }
}

/// The field of `Capabilities` that holds a capability type (fortis.host), as fortis-names' reading module names it.
fn fortis_names_field(ty: &str) -> &'static str {
    match ty {
        "FileSystem" => "fileSystem",
        "Network" => "network",
        "Clock" => "clock",
        "Random" => "random",
        "Environment" => "environment",
        "Process" => "process",
        "Supervisor" => "supervisor",
        "Console" => "console",
        "SecretAccess" => "secretAccess",
        _ => "rawSql",
    }
}

pub mod coverage;
pub mod mutants;
mod test_capabilities;
/// `fortis.security.issuers` and `fortis.security.testing` on the VM (X-1417).
mod issuers;
/// `fortis.security.openid` on the VM: sign-in through an OpenID Connect issuer (X-1418).
mod openid;

#[cfg(feature = "data")]
pub mod data;

mod web;
