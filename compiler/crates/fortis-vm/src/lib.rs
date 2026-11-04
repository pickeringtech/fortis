//! The Fortis development VM (Delivery Programme 2.1, 6.1; DEL-35): executes the typed IR (fortis-mir) with tagged
//! values and reference counts, and reports a run in the form the conformance harness compares with the
//! definitional interpreter's.

pub mod codec;
pub mod convert;
pub mod executor;
pub mod generation;
pub mod intrinsics;
pub mod machine;
pub mod pyrandom;
pub mod session;
pub mod sync;
pub mod testing;
pub mod value;

use std::collections::HashMap;

use fortis_mir::model::Program;

use machine::{Exit, Flow, Halt, Vm};
use value::{display, Value};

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
}

/// The stack a VM run gets: the evaluator recurses several frames per Fortis call, and the depth bound (a
/// stack_exhaustion defect) must be reached before the thread's stack is.
const RUN_STACK: usize = 1 << 30;

/// The threads a run adds before any launch: the program runs on one runner thread while the caller's thread waits
/// for it, so one thread runs the program, as before (the thread probe counts it in the baseline, PROG-NFR-14).
pub const RUNNER_THREADS: usize = 1;

/// Run on a thread with a large reserved stack (reserved lazily by the platform).
pub(crate) fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| std::thread::Builder::new().name("fortis-vm".into()).stack_size(RUN_STACK).spawn_scoped(s, f).expect("spawn the VM thread").join().expect("the VM thread"))
}

pub fn run_main(prog: &Program, file: &str, args: &[String], decl_files: &HashMap<String, String>) -> Observed {
    let _drain = fortis_runtime::output::Drain;
    let _ = fortis_runtime::telemetry::mode();
    on_big_stack(|| run_main_here(prog, file, args, decl_files))
}

fn run_main_here(prog: &Program, file: &str, args: &[String], decl_files: &HashMap<String, String>) -> Observed {
    let mut vm = Vm::new(prog, file);
    vm.decl_files = decl_files.clone();
    let entry = match &prog.entry {
        Some(e) => e.clone(),
        None => return Observed { text: "dynamic:no main".into(), out: vec![], trace: vec![], reports: vec![], failure_lines: vec![], exit_code: 2, threads: 0 },
    };
    let fi = match vm.func_index(&entry) {
        Ok(i) => i,
        Err(_) => return Observed { text: "dynamic:no main".into(), out: vec![], trace: vec![], reports: vec![], failure_lines: vec![], exit_code: 2, threads: 0 },
    };
    // each parameter of the entry `main` is supplied by its type (4.6, X-345): the command-line arguments for
    // `List[String]`, and for a capability type that capability, all created once, before `main` runs (11.6)
    let params: Vec<(String, String)> = prog.functions[fi].params.iter().map(|p| (p.name.clone(), entry_kind(&prog.functions[fi].locals[p.local as usize].ty))).collect();
    let caps = if params.iter().any(|(_, k)| k != "List") {
        match intrinsics::call(&mut vm, "Host.capabilities", vec![]) {
            Ok(c) => Some(c),
            Err(_) => return Observed { text: "dynamic:the capabilities could not be created".into(), out: vec![], trace: vec![], reports: vec![], failure_lines: vec![], exit_code: 2, threads: 0 },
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
    let finish = |mut vm: Vm, text: String, code: i32| -> Observed {
        vm.flush_failures();
        let mut threads = 0;
        if let Some(s) = vm.sched.take() {
            threads = s.threads_started.load(std::sync::atomic::Ordering::Relaxed);
            s.shutdown();
        }
        Observed { text, out: vm.out, trace: vm.trace, reports: vm.reports, failure_lines: vm.failure_lines, exit_code: code, threads }
    };
    // a run that stops at a dynamic check is observed as the console lines it printed, then `dynamic:<message>`, as
    // the interpreter observes it and as the defect path below does (D-53, D-398)
    let halt = |vm: Vm, m: String| -> Observed {
        let mut parts = vm.out.clone();
        parts.push(format!("dynamic:{m}"));
        finish(vm, parts.join("|"), 2)
    };
    // the result of main: a failure value, a defect (no cleanup, no drain), or success
    let failure = match r {
        Ok(v) if v.is_failure() => Some(v),
        Ok(_) => None,
        Err(Exit::Flow(Flow::Fail(v))) => Some(v),
        Err(Exit::Halt(Halt::Defect(k))) => {
            vm.reports.push(vec![("kind".into(), "defect".into()), ("class".into(), k.clone()), ("task".into(), "main".into())]);
            let mut parts = vm.out.clone();
            parts.push(format!("defect:{k}"));
            return finish(vm, parts.join("|"), 101);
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
            return finish(vm, parts.join("|"), 101);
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
    finish(vm, parts.join("|"), code)
}

/// The conformance view of the same test runner used by `fortisc test` (LR 14).
pub fn run_tests(prog: &Program, file: &str, decl_files: &HashMap<String, String>) -> Observed {
    run_tests_with_options(prog, file, &testing::Options { decl_files: decl_files.clone(), ..Default::default() })
}

pub fn run_tests_with_options(prog: &Program, file: &str, opts: &testing::Options) -> Observed {
    use fortis_diag::Json;
    let _drain = fortis_runtime::output::Drain;
    let result = testing::run(prog, file, opts);
    let failure_lines = result.records.iter().filter(|r| r.get("kind").and_then(Json::as_str) == Some("runtime-failure")).map(Json::to_line).collect();
    let reports = result.records.iter().filter_map(|r| {
        if let Json::Obj(fields) = r {
            Some(fields.iter().map(|(k,v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_line()))).collect())
        } else { None }
    }).collect();
    Observed { text: format!("{} passed, {} failed", result.passed, result.failed), out: result.out,
        trace: result.trace, reports, failure_lines, exit_code: if result.failed > 0 { 1 } else { 0 }, threads: 0 }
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
