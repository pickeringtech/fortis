//! The production native lowering (Delivery Programme 5.3; DEL-36): a validated typed-IR program (fortis-mir,
//! accepted by fortis-validate) becomes one safe Rust crate (`#![forbid(unsafe_code)]`) over the native runtime
//! (fortis-native). Classes become structs, enums enums, interfaces traits, `cleanup` an `impl Drop`; parameter
//! modes become `&T`, `&mut T` and `T`, so rustc re-checks every loan; closures stay concrete closures; every
//! `.clone()` and reference-count operation the crate contains is attributed to a source `copy` or `retain`.

pub mod codec;
pub mod config;
pub mod gen;
mod callable;
mod cancellation;
mod completed;
mod specialise;
pub mod http;
pub mod intrinsics;
pub mod pool;
pub mod types;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fortis_mir::model::*;
use fortis_types::types::{strip, NamedT, Type};

use gen::{indent, FnGen};
use types::*;

#[derive(Clone, Debug, PartialEq)]
pub struct LowerError {
    pub function: String,
    pub line: u32,
    pub message: String,
}

/// The copy and reference-count audit (DEL-36 criterion 1): every clone the crate contains, with its source.
#[derive(Clone, Debug, Default)]
pub struct Audit {
    /// (function, line, source construct): `copy` for a clone, `retain`/`upgrade` for a reference count
    pub clones: Vec<(String, u32, &'static str)>,
    pub refcounts: Vec<(String, u32, &'static str)>,
    /// Implicitly boxed closures: this must stay zero (explicit dynamic creation is separate).
    pub boxed_closures: usize,
    /// Allocations requested by an explicit dynamic function type (X-791).
    pub dynamic_closures: usize,
    /// values returned by a closure whose result is a function type, boxed because a Rust closure cannot name an
    /// `impl Fn` result (Appendix C.1); each is `alloc` in the checker's summary of that closure (C.3; D-34)
    pub boxed_results: usize,
    pub records: Vec<Vec<(String, Type)>>,
    /// (function, qualified as `Options::decl_files` names it; line; pool; reason): pool launches whose work runs on the
    /// scheduler's thread natively, which the build reports with a warning in the function's own file (`E-INT-004`; 12.5;
    /// X-1451; D-3045, D-3046, D-3098), as the checkers do where they can see it
    pub scheduled: Vec<(String, u32, &'static str, String)>,
}

impl Audit {
    pub fn clone_at(&mut self, f: &str, line: u32, why: &'static str) {
        self.clones.push((f.to_string(), line, why));
    }
    pub fn refcount_at(&mut self, f: &str, line: u32, why: &'static str) {
        self.refcounts.push((f.to_string(), line, why));
    }
}

pub struct Lowered {
    pub main_rs: String,
    pub cargo_toml: String,
    /// `src/files.bin`, the content of every file the application serves (the head's `files:`; X-1366)
    pub files: Option<std::sync::Arc<Vec<u8>>>,
    pub audit: Audit,
}

pub struct Options {
    /// the path of the fortis-native crate, for the generated crate's dependency
    pub runtime: String,
    pub crate_name: String,
    /// the file a failure names when its function is the entry module, or the path of a standalone module
    pub file: String,
    /// source name -> declaring module file, first name wins (interpreter `decl_file`)
    pub decl_files: Vec<(String, String)>,
    /// run the program's tests instead of `main`
    pub tests: bool,
}

/// The generated program with its package's version, which its traces name as `service.version` (Platform 6.6;
/// X-1412): `main` sets it before anything runs. A program that is a single file has no version and is unchanged.
pub fn with_service_version(mut lowered: Lowered, version: Option<&str>) -> Lowered {
    const MAIN: &str = "\nfn main() {\n";
    if let (Some(version), Some(at)) = (version, lowered.main_rs.rfind(MAIN)) {
        let at = at + MAIN.len();
        lowered.main_rs.insert_str(at, &format!("    rt::set_service_version({version:?});\n"));
    }
    lowered
}

/// `rt::records::set_decl_files` before the run, so a failure names the module that declares it.
fn decl_files_prelude(opts: &Options) -> String {
    if opts.decl_files.is_empty() {
        return String::new();
    }
    let pairs = opts.decl_files.iter().map(|(n, f)| format!("({n:?}, {f:?})")).collect::<Vec<_>>().join(", ");
    format!("    rt::records::set_decl_files(&[{pairs}]);\n")
}

/// A block whose every path leaves it (return, fail, a diverging expression).
pub fn terminates(b: &Block) -> bool {
    match b.stmts.last() {
        None => false,
        Some(s) => match &s.kind {
            StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Give(_) | StmtKind::Recover(_) => true,
            // a Never call is followed by `unreachable!` in the lowered code
            StmtKind::Expr(e) => matches!(e.kind, ExprKind::Fail(_)) || name_of(&e.ty) == Some("Never"),
            StmtKind::If { then, els: Some(e), .. } => terminates(then) && terminates(e),
            StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => terminates(b),
            StmtKind::Loop { body, .. } => !has_break(body),
            StmtKind::Match { arms, .. } => !arms.is_empty() && arms.iter().all(|a| matches!(&a.body, ArmBody::Block(b) if terminates(b))),
            _ => false,
        },
    }
}

fn has_break(b: &Block) -> bool {
    b.stmts.iter().any(|s| match &s.kind {
        StmtKind::Break(_) => true,
        StmtKind::If { then, els, .. } => has_break(then) || els.as_ref().map_or(false, has_break),
        StmtKind::Block(b) => has_break(b),
        StmtKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if has_break(b))),
        _ => false,
    })
}

/// Functions, types and constants reachable from the user module (its functions, tests and types).
fn reachable(prog: &Program, tests: bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut fns: BTreeSet<String> = BTreeSet::new();
    let mut tys: BTreeSet<String> = BTreeSet::new();
    // A single file lowers every production declaration; test bodies are roots only in test builds.
    // Closures are reached through their enclosing body's expressions, never independently.
    // A package lowers what
    // its entry, or with --tests its tests, reach (a package's main may use what its tests do not)
    let package = prog.functions.iter().any(|f| is_user_module(&f.module) && f.module != "main");
    let mut work: Vec<String> = if !package {
        prog.functions.iter().filter(|f| is_user_module(&f.module) && f.closure.is_none() && (tests || !f.label.starts_with("test "))).map(|f| f.name.clone()).collect()
    } else if tests {
        prog.tests.iter().map(|t| t.function.clone()).collect()
    } else {
        prog.entry.iter().cloned().collect()
    };
    if !package {
        for t in prog.types.iter().filter(|t| is_user_module(&t.module)) {
            tys.insert(t.name.clone());
            for (_, f) in &t.methods {
                work.push(f.clone());
            }
            if let Some(c) = &t.cleanup {
                work.push(c.clone());
            }
        }
    }
    fn note_ty(t: &Type, tys: &mut BTreeSet<String>) {
        match t {
            Type::Named(n) => {
                tys.insert(n.name.clone());
                n.args.iter().for_each(|a| note_ty(a, tys));
            }
            Type::Refined { base, .. } => {
                tys.insert(base.name.clone());
            }
            Type::Optional(i) => note_ty(i, tys),
            Type::Tuple(ts) => ts.iter().for_each(|a| note_ty(a, tys)),
            Type::Record(fs) => fs.iter().for_each(|(_, a)| note_ty(a, tys)),
            Type::Fn { params, ret, .. } => {
                params.iter().for_each(|a| note_ty(a, tys));
                note_ty(ret, tys);
            }
            Type::Loan { inner, .. } => note_ty(inner, tys),
            Type::Dynamic(n) => {
                tys.insert(n.name.clone());
            }
            _ => {}
        }
    }
    // an `application` head's route table reaches its endpoints, readiness checks and `auth:` rules, and the
    // authenticator's `authenticate`, which the host calls and no call of the program names (X-923)
    let (http_fns, rules) = http::roots(prog);
    work.extend(http_fns);
    for e in rules {
        visit_expr(e, &mut |x| {
            note_ty(&x.ty, &mut tys);
            match &x.kind {
                ExprKind::Call { callee: Callee::Func(g), .. } | ExprKind::FuncRef(g) => work.push(g.clone()),
                ExprKind::Construct { ty, .. } | ExprKind::Variant { ty, .. } => {
                    tys.insert(ty.clone());
                }
                _ => {}
            }
        });
    }
    // a reachable type brings its methods (dispatch through an interface may reach any) and its cleanup; their
    // bodies are walked like any reachable function's, until nothing new is reached
    loop {
        while let Some(n) = work.pop() {
            if !fns.insert(n.clone()) {
                continue;
            }
            let f = match prog.function(&n) {
                Some(f) => f,
                None => continue,
            };
            for l in &f.locals {
                note_ty(&l.ty, &mut tys);
            }
            note_ty(&f.ret, &mut tys);
            // an interface of the program's that a `where` bound names becomes a trait, with those it requires, so
            // the bound has something to name (D-82)
            for (_, i, args) in &f.bounds {
                if is_user_iface(prog, i) {
                    for x in iface_closure(prog, i) {
                        tys.insert(x);
                    }
                }
                args.iter().for_each(|a| note_ty(a, &mut tys));
            }
            // a reachable associated function brings its type, even one never used as a value (`C.make()`)
            for t in prog.types.iter().filter(|t| t.methods.iter().any(|(_, m)| *m == n)) {
                tys.insert(t.name.clone());
            }
            if let Some(b) = &f.body {
                visit_block(b, &mut |e| {
                    note_ty(&e.ty, &mut tys);
                    e.owner_args.iter().for_each(|t| note_ty(t, &mut tys));
                    match &e.kind {
                        ExprKind::Call { callee: Callee::Func(g), .. } | ExprKind::FuncRef(g) | ExprKind::Closure { func: g, .. } => work.push(g.clone()),
                        ExprKind::Construct { ty, .. } | ExprKind::Variant { ty, .. } | ExprKind::MakeFailure { ty, .. } => {
                            tys.insert(ty.clone());
                        }
                        _ => {}
                    }
                });
            }
        }
        let types_before = tys.len();
        let snapshot: Vec<String> = tys.iter().cloned().collect();
        for t in prog.types.iter().filter(|t| snapshot.contains(&t.name)) {
            for (_, f) in &t.methods {
                if !fns.contains(f) && prog.function(f).is_some() && is_user_module(&t.module) {
                    work.push(f.clone());
                }
            }
            if let Some(c) = &t.cleanup {
                if !fns.contains(c) {
                    work.push(c.clone());
                }
            }
            match &t.kind {
                TypeKind::Class { fields } => fields.iter().for_each(|fd| note_ty(&fd.ty, &mut tys)),
                TypeKind::Enum { variants } => variants.iter().for_each(|v| v.fields.iter().for_each(|(_, ft)| note_ty(ft, &mut tys))),
                // an interface's trait is written from its declaration: the types its signatures name, and the
                // interfaces of the program's that it requires (its supertraits)
                TypeKind::Interface { .. } if is_user_module(&t.module) => {
                    for s in &t.sigs {
                        s.params.iter().for_each(|(_, _, pt)| note_ty(pt, &mut tys));
                        note_ty(&s.ret, &mut tys);
                    }
                    for r in t.requires.iter().filter(|r| is_user_iface(prog, r)) {
                        tys.insert(r.clone());
                    }
                    t.iface_args.iter().for_each(|(_, a)| a.iter().for_each(|x| note_ty(x, &mut tys)));
                }
                _ => {}
            }
            t.iface_args.iter().for_each(|(_, a)| a.iter().for_each(|x| note_ty(x, &mut tys)));
        }
        // done when no new function is queued and no new type was noted
        if work.is_empty() && tys.len() == types_before {
            break;
        }
    }
    (fns, tys)
}

pub fn visit_block(b: &Block, f: &mut dyn FnMut(&Expr)) {
    visit_block_with(b, f, &mut |_| {})
}

pub fn visit_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    visit_expr_with(e, f, &mut |_| {})
}

/// `visit_block`, with `st` called on every statement too, before its expressions and blocks.
pub fn visit_block_with(b: &Block, f: &mut dyn FnMut(&Expr), st: &mut dyn FnMut(&Stmt)) {
    for d in &b.defers {
        visit_block_with(d, f, st);
    }
    for s in &b.stmts {
        st(s);
        match &s.kind {
            StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::Compound { value: e, .. } | StmtKind::Expr(e) | StmtKind::Discard(e) | StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) | StmtKind::Capture { value: e, .. } | StmtKind::Report { value: e, .. } => visit_expr_with(e, f, st),
            StmtKind::Return(Some(e)) => visit_expr_with(e, f, st),
            StmtKind::If { cond, then, els } => {
                visit_expr_with(cond, f, st);
                visit_block_with(then, f, st);
                if let Some(e) = els {
                    visit_block_with(e, f, st);
                }
            }
            // a `scope` body: a package lowers only what is reachable, and a scope's tasks reach their functions
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => visit_block_with(body, f, st),
            StmtKind::For { source, body, .. } => {
                match source {
                    ForSource::Range { lo, hi, .. } => {
                        visit_expr_with(lo, f, st);
                        visit_expr_with(hi, f, st);
                    }
                    ForSource::Items(e) => visit_expr_with(e, f, st),
                }
                visit_block_with(body, f, st);
            }
            StmtKind::Match { scrutinee, arms } => {
                visit_expr_with(scrutinee, f, st);
                for a in arms {
                    if let Some(g) = &a.guard {
                        visit_expr_with(g, f, st);
                    }
                    match &a.body {
                        ArmBody::Expr(e) => visit_expr_with(e, f, st),
                        ArmBody::Block(b) => visit_block_with(b, f, st),
                    }
                }
            }
            StmtKind::Record { fields, .. } => fields.iter().for_each(|(_, e)| visit_expr_with(e, f, st)),
            StmtKind::Expect { cond, evidence, .. } => {
                visit_expr_with(cond, f, st);
                if let Some((a, _, b)) = evidence {
                    visit_expr_with(a, f, st);
                    visit_expr_with(b, f, st);
                }
            }
            // no other kind holds an expression or a block (a `defer`'s block is among `b.defers`, visited above); every
            // kind is named, so that one added to the MIR must be placed here (D-3160)
            StmtKind::Return(None) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => {}
        }
    }
}

/// `visit_expr`, with `st` called on every statement of the blocks inside the expression.
pub fn visit_expr_with(e: &Expr, f: &mut dyn FnMut(&Expr), st: &mut dyn FnMut(&Stmt)) {
    f(e);
    match &e.kind {
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
            visit_expr_with(a, f, st);
            visit_expr_with(b, f, st);
        }
        ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Temp { value: a, .. }
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. }
        | ExprKind::Codec { arg: a, .. } => visit_expr_with(a, f, st),
        ExprKind::Call { callee, args } => {
            if let Callee::Value(v) = callee {
                visit_expr_with(v, f, st);
            }
            args.iter().for_each(|a| visit_expr_with(&a.value, f, st));
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => fields.iter().for_each(|(_, x)| visit_expr_with(x, f, st)),
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => es.iter().for_each(|x| visit_expr_with(x, f, st)),
        ExprKind::Interpolate(parts) => parts.iter().for_each(|p| {
            if let Part::Show(x) = p {
                visit_expr_with(x, f, st)
            }
        }),
        ExprKind::Catch { value, handler, .. } => {
            visit_expr_with(value, f, st);
            visit_block_with(handler, f, st);
        }
        ExprKind::If { cond, then, els } => {
            visit_expr_with(cond, f, st);
            visit_block_with(then, f, st);
            visit_block_with(els, f, st);
        }
        ExprKind::Match { scrutinee, arms } => {
            visit_expr_with(scrutinee, f, st);
            for a in arms {
                if let Some(g) = &a.guard {
                    visit_expr_with(g, f, st);
                }
                match &a.body {
                    ArmBody::Expr(x) => visit_expr_with(x, f, st),
                    ArmBody::Block(b) => visit_block_with(b, f, st),
                }
            }
        }
        ExprKind::Block(b) => visit_block_with(b, f, st),
        // no other kind holds an expression or a block. The match names every kind, with no default, so that a kind
        // added to the MIR must be placed here before the lowering builds: the pool analyses (`pool.rs`) and the
        // cancellation analysis read every expression through this walk (deep review of 11 December, P0-4; D-3160)
        ExprKind::Const(_) | ExprKind::Place(..) | ExprKind::Global(_) | ExprKind::FuncRef(_) => {}
    }
}

const BUILTIN_TYPES: &[&str] = &[
    "Void", "Never", "Bool", "Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64", "Byte", "Float", "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView",
    "Scalar", "Bytes", "BytesView", "List", "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "Outcome", "Failure", "Report", "Shared", "Weak", "Mutex", "AtomicInt", "AtomicBool",
    "Builder", "ListCursor", "Capabilities", "Console", "Clock", "Random", "Network", "Process", "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem", "Must", "Text", "Host", "Path",
    "Failures", "Future", "Task", "Scope", "Guard", "Secret", "File",
    // the HTTP kit's per-activation authorities, running server and client values are the runtime's (fortis-native
    // `http`)
    "Session", "CsrfToken", "Logger", "RequestContext", "RunningServer", "Client", "Response", "Header", "Tls",
    // the mail kit's mailer and outbox are the runtime's (fortis-native `mail`; X-1419)
    "Mailer", "Outbox",
    // a test's own issuer, a test build's runtime value (fortis-native `security_testing`; X-1417)
    "TestIssuer",
    // the jobs kit's authorities (fortis-native `jobs`; Platform 5.5, X-1410)
    "Queue", "TaskContext",
];

/// The Rust name of each function: free functions by name, methods as `Type::method`, library members prefixed.
/// The program without the tests whose reachable functions fail to lower; each becomes an unbuilt test with the
/// first problem.
fn prune_tests(prog: &Program) -> Program {
    let (fns, _) = reachable(prog, true);
    let names = rust_names(prog, &fns);
    let mut bad: HashMap<String, String> = HashMap::new();
    for n in &fns {
        let f = match prog.function(n) {
            Some(f) if f.closure.is_none() && f.body.is_some() => f,
            _ => continue,
        };
        let mut audit = Audit::default();
        let mut g = FnGen::new(prog, f, &mut audit, &names);
        if native_body(f).is_none() {
            let _ = g.fn_body(f.body.as_ref().unwrap());
        }
        if let Some(e) = g.errors.first() {
            bad.insert(n.clone(), format!("line {}: {}", e.line, e.message));
        }
    }
    let mut out = prog.clone();
    if bad.is_empty() {
        return out;
    }
    let mut kept = vec![];
    for t in &prog.tests {
        let single = Program { tests: vec![t.clone()], ..prog.clone() };
        let (reach, _) = reachable(&single, true);
        match reach.iter().find_map(|n| bad.get(n)) {
            Some(why) => out.unbuilt_tests.push((t.title.clone(), why.clone())),
            None => kept.push(t.clone()),
        }
    }
    out.tests = kept;
    out
}

/// The functions that can reach themselves through calls (direct, mutual, or through an interface method, taken
/// conservatively as a call of every method of that name).
fn recursive_functions(prog: &Program, fns: &BTreeSet<String>) -> BTreeSet<String> {
    let mut edges: HashMap<String, BTreeSet<String>> = HashMap::new();
    for n in fns {
        let f = match prog.function(n) {
            Some(f) => f,
            None => continue,
        };
        let mut out = BTreeSet::new();
        if let Some(b) = &f.body {
            callees(b, prog, &mut out);
        }
        edges.insert(n.clone(), out);
    }
    let mut rec = BTreeSet::new();
    for start in fns {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut stack: Vec<&str> = edges.get(start).map(|e| e.iter().map(|s| s.as_str()).collect()).unwrap_or_default();
        while let Some(n) = stack.pop() {
            if n == start {
                rec.insert(start.clone());
                break;
            }
            if seen.insert(n) {
                if let Some(e) = edges.get(n) {
                    stack.extend(e.iter().map(|s| s.as_str()));
                }
            }
        }
    }
    rec
}

/// The marker of an async function in a cycle of calls, followed by the cycle's least member: an await from one
/// member of a cycle to another makes a future that holds itself, which Rust refuses (E0733), so such a call boxes
/// the future it makes (LR 10.8; D-1977). A call into the cycle from outside it is not boxed.
pub const ASYNC_CYCLE: &str = "__async_cycle:";

fn mark_async_cycles(prog: &mut Program) {
    let mut edges: HashMap<String, BTreeSet<String>> = HashMap::new();
    for f in &prog.functions {
        let mut out = BTreeSet::new();
        if let Some(b) = &f.body {
            callees(b, prog, &mut out);
        }
        edges.insert(f.name.clone(), out);
    }
    let reach = |from: &str| -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<String> = edges.get(from).map(|e| e.iter().cloned().collect()).unwrap_or_default();
        while let Some(n) = stack.pop() {
            if seen.insert(n.clone()) {
                if let Some(e) = edges.get(&n) {
                    stack.extend(e.iter().cloned());
                }
            }
        }
        seen
    };
    let asyncs: Vec<String> = prog.functions.iter().filter(|f| f.body.is_some() && cancellation::function(f)).map(|f| f.name.clone()).collect();
    let reached: HashMap<&String, BTreeSet<String>> = asyncs.iter().map(|n| (n, reach(n))).collect();
    let mut marks: HashMap<String, String> = HashMap::new();
    for n in &asyncs {
        if !reached[n].contains(n) {
            continue;
        }
        let first = asyncs.iter().filter(|m| reached[n].contains(*m) && reached[*m].contains(n)).min().unwrap_or(n);
        marks.insert(n.clone(), first.clone());
    }
    for f in &mut prog.functions {
        if let Some(c) = marks.get(&f.name) {
            f.modifiers.push(format!("{ASYNC_CYCLE}{c}"));
        }
    }
}

/// The cycle of async calls a function is in (`mark_async_cycles`).
pub fn async_cycle(f: &Function) -> Option<&str> {
    f.modifiers.iter().find_map(|m| m.strip_prefix(ASYNC_CYCLE))
}

fn callees(b: &Block, prog: &Program, out: &mut BTreeSet<String>) {
    fn expr(e: &Expr, prog: &Program, out: &mut BTreeSet<String>) {
        match &e.kind {
            ExprKind::Call { callee, args } => {
                match callee {
                    Callee::Func(n) => {
                        out.insert(n.clone());
                    }
                    Callee::Virtual { method } => {
                        for t in &prog.types {
                            for (m, f) in &t.methods {
                                if m == method {
                                    out.insert(f.clone());
                                }
                            }
                        }
                    }
                    Callee::Value(v) => expr(v, prog, out),
                    Callee::Intrinsic(_) => {}
                }
                args.iter().for_each(|a| expr(&a.value, prog, out));
            }
            ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) | ExprKind::Index(a, b) => {
                expr(a, prog, out);
                expr(b, prog, out);
            }
            ExprKind::Unary(_, a) | ExprKind::Field(a, _) | ExprKind::TupleField(a, _) | ExprKind::OptField(a, _) | ExprKind::Present(a) | ExprKind::Success(a) | ExprKind::OrFail(a) | ExprKind::Fail(a) | ExprKind::Await(a) | ExprKind::Temp { value: a, .. } | ExprKind::Codec { arg: a, .. } => expr(a, prog, out),
            ExprKind::Catch { value, handler, .. } => {
                expr(value, prog, out);
                callees(handler, prog, out);
            }
            ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::Record(fields) => fields.iter().for_each(|(_, x)| expr(x, prog, out)),
            ExprKind::Tuple(es) => es.iter().for_each(|x| expr(x, prog, out)),
            ExprKind::Interpolate(parts) => parts.iter().for_each(|p| {
                if let Part::Show(x) = p {
                    expr(x, prog, out)
                }
            }),
            ExprKind::If { cond, then, els } => {
                expr(cond, prog, out);
                callees(then, prog, out);
                callees(els, prog, out);
            }
            ExprKind::Match { scrutinee, arms } => {
                expr(scrutinee, prog, out);
                for a in arms {
                    match &a.body {
                        ArmBody::Expr(e) => expr(e, prog, out),
                        ArmBody::Block(b) => callees(b, prog, out),
                    }
                }
            }
            ExprKind::Block(b) => callees(b, prog, out),
            ExprKind::Closure { func, .. } => {
                out.insert(func.clone());
            }
            _ => {}
        }
    }
    for d in &b.defers {
        callees(d, prog, out);
    }
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } => expr(init, prog, out),
            StmtKind::Assign { value, .. } | StmtKind::Compound { value, .. } | StmtKind::Expr(value) | StmtKind::Discard(value) | StmtKind::Give(value) | StmtKind::Recover(value) | StmtKind::Fail(value) | StmtKind::Capture { value, .. } | StmtKind::Report { value, .. } => expr(value, prog, out),
            StmtKind::Return(Some(e)) => expr(e, prog, out),
            StmtKind::If { cond, then, els } => {
                expr(cond, prog, out);
                callees(then, prog, out);
                if let Some(e) = els {
                    callees(e, prog, out);
                }
            }
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => callees(body, prog, out),
            StmtKind::For { source, body, .. } => {
                if let ForSource::Items(e) = source {
                    expr(e, prog, out);
                }
                callees(body, prog, out);
            }
            StmtKind::Match { scrutinee, arms } => {
                expr(scrutinee, prog, out);
                for a in arms {
                    match &a.body {
                        ArmBody::Expr(e) => expr(e, prog, out),
                        ArmBody::Block(b) => callees(b, prog, out),
                    }
                }
            }
            StmtKind::Record { fields, .. } => fields.iter().for_each(|(_, e)| expr(e, prog, out)),
            StmtKind::Expect { cond, .. } => expr(cond, prog, out),
            _ => {}
        }
    }
}

/// Library functions whose native body is hand-written Rust with the same contract as the Fortis body in
/// library/fortis (the signature is still lowered from the declaration, so callers and the audit are
/// unchanged). Each is checked against the lowered Fortis body by native_check's library differential.
fn native_body(f: &Function) -> Option<&'static str> {
    if std::env::var_os("FORTIS_NATIVE_LIBRARY_BODIES").map_or(false, |v| v == "0") {
        return None;
    }
    Some(match (f.module.as_str(), f.label.as_str()) {
        ("fortis.prelude", "method List.map") => "return self_.iter().map(|x| (f)(x)).collect();",
        ("fortis.prelude", "method List.filter") => "return self_.iter().filter(|x| (keep)(x)).cloned().collect();",
        ("fortis.prelude", "method List.countWhere") => "return self_.iter().filter(|x| (keep)(x)).count() as i64;",
        ("fortis.prelude", "method List.reversed") | ("fortis.prelude", "method ListView.reversed") => "return self_.iter().rev().cloned().collect();",
        // `other` is a view, which may be a fixed list's slots rather than a slice (X-1176)
        ("fortis.prelude", "method List.concat") => "let mut out = Vec::with_capacity(rt::collections::joined_count(self_.len(), other.len()));\nout.extend_from_slice(self_);\nout.extend(other.iter().cloned());\nreturn out;",
        ("fortis.collections", "function sorted") => "let mut out = items.to_vec();\nout.sort();\nreturn out;",
        _ => return None,
    })
}

/// The IR name of a method's declaring type. The label spells the source name (`method Money.doubled`); a type
/// that another module also declares (a user `Money` beside `fortis.money`'s) is `Money@main` in the IR, and its
/// methods and display belong to that struct (D-980).
fn method_owner(prog: &Program, f: &Function, t: &str) -> String {
    let q = format!("{t}@{}", f.module);
    if prog.type_def(&q).is_some() { q } else { t.to_string() }
}

/// A type's source name, as its display shows it: an IR name `Money@main` reads `Money` (D-980).
fn shown_name(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

fn rust_names(prog: &Program, fns: &BTreeSet<String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for n in fns {
        let f = match prog.function(n) {
            Some(f) => f,
            None => continue,
        };
        let module = ident(&f.module.replace('.', "_"));
        let base = f.label.replace('#', "__");
        let rust = if let Some(m) = base.strip_prefix("method ") {
            let (t, meth) = m.split_once('.').unwrap_or((m, ""));
            let owner = method_owner(prog, f, t);
            let t = owner.as_str();
            let user_type = prog.type_def(t).map_or(false, |d| matches!(d.kind, TypeKind::Class { .. } | TypeKind::Enum { .. })) && (!BUILTIN_TYPES.contains(&t) || types::user_type(t, prog));
            if user_type && !meth.contains("__") {
                format!("{}::{}", ident(t), ident(meth))
            } else {
                format!("{module}_{}_{}", ident(t), ident(&meth.replace("__", "_")))
            }
        } else if prog.entry.as_deref() == Some(f.name.as_str()) {
            "fortis_main".to_string()
        } else if let Some(fname) = base.strip_prefix("function ") {
            if f.module == "main" {
                if fname == "main" {
                    "fortis_main".to_string()
                } else {
                    ident(&fname.replace("__", "_body_"))
                }
            } else {
                format!("{module}_{}", ident(fname))
            }
        } else {
            format!("{module}_{}", ident(&base))
        };
        out.insert(n.clone(), rust);
    }
    out
}

fn type_params_in(t: &Type, out: &mut BTreeSet<String>) {
    match t {
        Type::TypeParam(p) => {
            out.insert(p.clone());
        }
        Type::Named(n) => n.args.iter().for_each(|a| type_params_in(a, out)),
        Type::Optional(i) | Type::Loan { inner: i, .. } => type_params_in(i, out),
        Type::Tuple(ts) => ts.iter().for_each(|a| type_params_in(a, out)),
        Type::Record(fs) => fs.iter().for_each(|(_, a)| type_params_in(a, out)),
        Type::Fn { params, ret, .. } => {
            params.iter().for_each(|a| type_params_in(a, out));
            type_params_in(ret, out);
        }
        Type::Dynamic(n) => n.args.iter().for_each(|a| type_params_in(a, out)),
        _ => {}
    }
}

/// Every type parameter's fixed bound. The standard traits are named by path, so a type or interface a program
/// declares under the same name (`Clone`) cannot capture it.
/// A function's Rust signature: generic parameters, parameters by mode, the result (wrapped for `try`).
fn signature(prog: &Program, f: &Function, rust_name: &str, in_impl: bool, frame: bool) -> String {
    signature_for(prog, f, rust_name, in_impl, frame, false)
}

/// `for_trait`: a trait declaration keeps `&self` for every read receiver (so the trait stays usable as `dyn`).
fn signature_for(prog: &Program, f: &Function, rust_name: &str, in_impl: bool, frame: bool, for_trait: bool) -> String {
    signature_with(prog, f, rust_name, in_impl, frame, for_trait, &BTreeSet::new(), false)
}

/// The one origin allowed by the checker for a result carrying loans (7.6).
fn result_origin(t: &Type) -> Option<&str> {
    match t {
        Type::Loan { origin, .. } | Type::Fn { origin, .. } if !origin.is_empty() && origin != "static" => Some(origin),
        Type::Optional(inner) => result_origin(inner),
        Type::Tuple(items) => items.iter().find_map(result_origin),
        Type::Record(fields) => fields.iter().find_map(|(_, t)| result_origin(t)),
        _ => None,
    }
}

/// `exclude`: type parameters the enclosing trait or impl declares; `boxed_async`: an async method of a trait
/// returns a boxed future whose lifetime covers its loans, so the trait stays usable as `dyn` (12.3).
fn signature_with(prog: &Program, f: &Function, rust_name: &str, in_impl: bool, frame: bool, for_trait: bool, exclude: &BTreeSet<String>, boxed_async: bool) -> String {
    let boxed = boxed_async && f.has("async");
    let mut tparams: BTreeSet<String> = BTreeSet::new();
    for p in &f.params {
        type_params_in(&f.locals[p.local as usize].ty, &mut tparams);
    }
    type_params_in(&f.ret, &mut tparams);
    // a parameter only a bound's arguments name (`where T implements Part[A]`) is the function's too
    for (_, _, args) in &f.bounds {
        args.iter().for_each(|a| type_params_in(a, &mut tparams));
    }
    // The checker permits one parameter origin, including inside aggregate results (7.6, X-754).
    // An aspect's synthetic handler chain may only re-fail. Its borrowed success type still needs a
    // declared lifetime even when no handler takes the originating parameter (D-1453).
    let origin = result_origin(&f.ret).filter(|o| f.params.iter().any(|p| p.name == *o)
        || (f.label.ends_with("#handlers") && *o != "static")).map(str::to_owned);
    let mut gens: Vec<String> = Vec::new();
    if boxed {
        gens.push("'__f".into());
    }
    if let Some(o) = &origin {
        gens.push(format!("'{}", ident(o)));
    }
    // a method of a generic class gets its class's parameters from the impl block
    let class_params: BTreeSet<String> = if in_impl {
        f.label.strip_prefix("method ").and_then(|m| m.split('.').next()).and_then(|t| prog.type_def(&method_owner(prog, f, t))).map(|d| d.type_params.iter().cloned().collect()).unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    for t in tparams.iter().filter(|t| !class_params.contains(*t) && !exclude.contains(*t) && t.as_str() != "Self") {
        // a `where T implements I` bound on an interface the program declares is a trait bound, so a method of `I`
        // called on a `T` resolves statically (D-82); an ordered bound adds `PartialOrd`
        // a `T` the body boxes into an owned `dynamic I` (`move x` where `dynamic I` is expected) outlives the call,
        // which `Box<dyn I>` states as `'static` (D-88 (b))
        // The fixed collection library's N is an inline capacity, not an element type.
        if t == "N" && f.module == "fortis.prelude" && (f.label.starts_with("method FixedList.") || f.label.starts_with("method FixedMap.")) {
            gens.push(format!("const {}: usize", ident(t)));
            continue;
        }
        let b = param_bounds(prog, &f.bounds, t);
        // a value of a generic class over `T` the body converts to `dynamic I` (`IntBox[T]()` lent as `dynamic
        // Box[T]`) needs the class's impl of `I`, which asks `T: rt::Show + 'static` (D-1488)
        let shown = shown_tparams(f).contains(t) && !b.split(" + ").any(|x| x == "rt::Show");
        let all: Vec<&str> = [b.as_str(), if shown { "rt::Show" } else { "" }, if boxed_tparams(f).contains(t) || shown { "'static" } else { "" }].into_iter().filter(|s| !s.is_empty()).collect();
        gens.push(if all.is_empty() { ident(t) } else { format!("{}: {}", ident(t), all.join(" + ")) });
    }
    // a bound on a parameter of the method's class (the class's own `where`, or the method's): a `where` clause on
    // the method, since the class's impl gives its parameters only the fixed bound
    let class_where: Vec<String> = class_params
        .iter()
        .filter_map(|p| {
            let b = param_bounds(prog, &f.bounds, p);
            if b.is_empty() {
                None
            } else {
                Some(format!("{}: {b}", ident(p)))
            }
        })
        .collect();
    let mut ps: Vec<String> = Vec::new();
    for p in &f.params {
        let t = &f.locals[p.local as usize].ty;
        if f.locals[p.local as usize].kind == LocalKind::SelfParam && in_impl {
            // a trivial (Copy) receiver is taken by value, as a Rust programmer would write it
            let by_value = !for_trait && trivial(t, prog);
            ps.push(match p.mode {
                Mode::Read if by_value => "self".into(),
                Mode::Read if boxed => "&'__f self".into(),
                Mode::Read => "&self".into(),
                Mode::Editable if boxed => "&'__f mut self".into(),
                Mode::Editable => "&mut self".into(),
                Mode::Owned => "self".into(),
            });
            continue;
        }
        let mut pt = param_ty(t, p.mode, prog);
        if origin.as_deref() == Some(p.name.as_str()) && pt.starts_with('&') {
            pt = format!("&'{} {}", ident(&p.name), &pt[1..]);
        } else if origin.as_deref() == Some(p.name.as_str()) && pt.starts_with("Option<&") {
            pt = pt.replacen("Option<&", &format!("Option<&'{} ", ident(&p.name)), 1);
        } else if boxed && pt.starts_with('&') {
            pt = format!("&'__f {}", &pt[1..]);
        }
        if p.mode == Mode::Owned {
            if let Type::Fn { origin: region, dynamic: false, .. } = strip(t) {
                if !region.is_empty() && (region == "static" || origin.as_ref() == Some(region)) {
                    pt.push_str(&format!(" + '{}", if region == "static" { region.clone() } else { ident(region) }));
                } else if boxed_callables(f).contains(&p.local) {
                    // an owned callable the body boxes into a `dynamic fn` outlives the call, as `Box<dyn Fn>` states:
                    // a class that holds it holds no loan (7.7; D-1047)
                    pt.push_str(" + 'static");
                }
            }
        }
        let mutable = matches!(p.mode, Mode::Owned) && f.locals[p.local as usize].mutable;
        ps.push(format!("{}{}: {pt}", if mutable { "mut " } else { "" }, ident(&f.locals[p.local as usize].name)));
    }
    for parameter in completed::parameters(f) {
        ps.push(format!("{}: impl Fn({}, &str) + Copy + 'static", completed::parameter(&parameter), ident(&parameter)));
    }
    if frame {
        ps.push("__frame: &mut rt::records::ObservationFrame".into());
    }
    // a function type in result position is `impl Fn…`: the closure is returned unboxed
    let ret = if matches!(strip(&f.ret), Type::Fn { .. }) {
        // a closure lent from a parameter (`fn() Int from base`) carries that parameter's lifetime
        match &origin {
            // a returned closure is owned (`impl Fn`), not the borrowed form of a read-mode parameter
            Some(o) => format!("{} + '{}", param_ty(&f.ret, Mode::Owned, prog), ident(o)),
            None => param_ty(&f.ret, Mode::Owned, prog),
        }
    } else {
        let r = result_ty(&f.ret, prog);
        // a loan of the receiver (`(alias T from self)?`) of a method lowered as a free function names the receiver's
        // lifetime: with another reference parameter, such as a callback, Rust has no single lifetime to elide to
        // (`List.find`; X-479). A method in an `impl` takes `&self`, whose lifetime elides to the result's.
        match &origin {
            Some(o) if o == "self" && !for_trait && !in_impl && (r.starts_with('&') || r.starts_with("Option<&")) => r.replacen('&', "&'self_ ", 1),
            _ => r,
        }
    };
    // an aspect's handler chain with no handler only fails again: its success type is never made, so where the woven
    // function's result is opaque (a future, a closure) the chain is generic over it, and the woven function's own
    // result fixes it (D-1552)
    let ret = if refail_only(f) && ret.contains("impl ") {
        gens.push("__Success".into());
        "__Success".to_string()
    } else { ret };
    let ret = if f.label.starts_with("test ") {
        "Result<(), TestFailure>".to_string()
    } else if f.is_try() {
        format!("rt::Outcome<{ret}>")
    } else {
        ret
    };
    let g = if gens.is_empty() { String::new() } else { format!("<{}>", gens.join(", ")) };
    let short = rust_name.rsplit("::").next().unwrap_or(rust_name);
    let w = if class_where.is_empty() { String::new() } else { format!(" where {}", class_where.join(", ")) };
    if boxed {
        return format!("fn {short}{g}({}) -> ::std::pin::Pin<::std::boxed::Box<dyn ::std::future::Future<Output = rt::task::Async<{ret}>> + '__f>>{w}", ps.join(", "));
    }
    // an async function is a Rust `async fn` state machine whose `Err` is the cancellation exit (C.1)
    if cancellation::function(f) && !f.label.starts_with("test ") {
        return format!("async fn {short}{g}({}) -> rt::task::Async<{ret}>{w}", ps.join(", "));
    }
    format!("fn {short}{g}({}) -> {ret}{w}", ps.join(", "))
}

/// An aspect's handler chain (`<label>#handlers`) that calls no handler: its body only fails again.
pub(crate) fn refail_only(f: &Function) -> bool {
    if !f.label.ends_with("#handlers") {
        return false;
    }
    let mut calls = false;
    if let Some(b) = &f.body {
        visit_block(b, &mut |e| calls |= matches!(e.kind, ExprKind::Call { .. }));
    }
    !calls
}

/// The type parameters whose values the body converts to an owned `dynamic I` (boxed), which Rust bounds `'static`.
fn boxed_tparams(f: &Function) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(b) = &f.body {
        visit_block(b, &mut |e| {
            if let ExprKind::ToDynamic { value, borrowed: false, .. } = &e.kind {
                if let Type::TypeParam(p) = strip(&value.ty) {
                    out.insert(p.clone());
                }
            }
        });
    }
    out
}

/// The type parameters named by the type arguments of a class value the body converts to a `dynamic I`, lent or
/// owned: the class's impl of `I` shows its parameters, so they need `rt::Show + 'static` (D-1488).
fn shown_tparams(f: &Function) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(b) = &f.body {
        visit_block(b, &mut |e| {
            if let ExprKind::ToDynamic { value, .. } = &e.kind {
                if let Type::Named(n) = strip(&value.ty) {
                    n.args.iter().for_each(|a| type_params_in(a, &mut out));
                }
            }
        });
    }
    out
}

/// The parameters holding a concrete callable that the body converts to an owned `dynamic fn` (boxed), which Rust
/// bounds `'static` (D-1047).
fn boxed_callables(f: &Function) -> BTreeSet<LocalId> {
    let mut out = BTreeSet::new();
    if let Some(b) = &f.body {
        visit_block(b, &mut |e| {
            if let ExprKind::ToDynamic { value, borrowed: false, .. } = &e.kind {
                if let ExprKind::Place(p, _) = &value.kind {
                    if p.proj.is_empty() && matches!(strip(&value.ty), Type::Fn { dynamic: false, .. }) {
                        out.insert(p.local);
                    }
                }
            }
        });
    }
    out
}

/// A marker type parameter for an interface's own parameter (or `Self`) in a signature written for its trait or an
/// impl of it: substituted in the written signature, so the trait and every impl pass it the same way.
fn marker(i: usize) -> String {
    // A compiler placeholder cannot share a user spelling, or be a prefix of another placeholder.
    format!("__ft_signature_{i}_end")
}

/// An interface method's signature for its trait (`subst` maps each parameter and `Self` to the Rust it stands for)
/// or for an impl (the implementing type's arguments): the written signature, and each parameter's written type.
fn iface_method_sig(prog: &Program, iface: &TypeDef, ms: &MethodSig, subst: &BTreeMap<String, String>, boxed: bool, name: &str) -> (String, Vec<String>) {
    let mut names: Vec<String> = iface.type_params.clone();
    names.push("Self".into());
    let marks: BTreeMap<String, Type> = names.iter().enumerate().map(|(i, n)| (n.clone(), Type::TypeParam(marker(i)))).collect();
    let mark = |t: &Type| subst_tparams(t, &marks);
    let mut locals = vec![LocalDecl { name: "self".into(), ty: Type::TypeParam(marker(names.len() - 1)), mutable: ms.receiver == Some(Mode::Editable), kind: LocalKind::SelfParam, boxed: false }];
    let mut params = vec![Param { local: 0, name: "self".into(), mode: ms.receiver.unwrap_or(Mode::Read), default: None }];
    for (i, (n, m, t)) in ms.params.iter().enumerate() {
        locals.push(LocalDecl { name: n.clone(), ty: mark(t), mutable: false, kind: LocalKind::Param, boxed: false });
        params.push(Param { local: (i + 1) as u32, name: n.clone(), mode: *m, default: None });
    }
    let f = Function {
        name: format!("{}::iface {}.{}", iface.module, iface.name, ms.name),
        label: format!("iface {}.{}", iface.name, ms.name),
        module: iface.module.clone(),
        body_module: None, source: vec![],
        line: 0,
        params,
        ret: mark(&ms.ret),
        modifiers: ms.modifiers.clone(),
        locals,
        body: None,
        effects: Effects::default(),
        observe: None,
        closure: None,
        bounds: ms.bounds.iter().map(|(p, i, a)| (p.clone(), i.clone(), a.iter().map(|x| mark(x)).collect())).collect(),
    };
    let exclude: BTreeSet<String> = (0..names.len()).map(marker).collect();
    let unmark = |text: String| -> String {
        let mut text = text;
        for (i, n) in names.iter().enumerate() {
            let to = subst.get(n).cloned().unwrap_or_else(|| if n == "Self" { "Self".into() } else { ident(n) });
            text = text.replace(&ident(&marker(i)), &to);
        }
        text
    };
    // a read `fn` parameter is `&impl Fn` on an inherent method; the trait takes it as `&dyn Fn`, which a `dyn`
    // value can dispatch (D-88 (e)); the impl passes it on as `&f`, which is itself `Fn`
    let dyn_fn = |s: String| s.replace("&impl Fn(", "&dyn Fn(");
    let sig = dyn_fn(unmark(signature_with(prog, &f, name, true, false, true, &exclude, boxed)));
    let ptys: Vec<String> = ms.params.iter().map(|(_, m, t)| dyn_fn(unmark(param_ty(&mark(t), *m, prog)))).collect();
    (sig, ptys)
}

/// A type with the type parameters `m` names replaced (a named type without arguments of that name too).
pub(crate) fn subst_tparams(t: &Type, m: &BTreeMap<String, Type>) -> Type {
    match t {
        Type::TypeParam(p) => m.get(p).cloned().unwrap_or_else(|| t.clone()),
        Type::Named(n) if n.args.is_empty() && m.contains_key(&n.name) => m[&n.name].clone(),
        Type::Named(n) => Type::Named(fortis_types::types::NamedT { deferred: n.deferred.clone(), failures: n.failures.clone(), name: n.name.clone(), args: n.args.iter().map(|a| subst_tparams(a, m)).collect(), package: n.package.clone(), origin: n.origin.clone() }),
        Type::Optional(i) => Type::Optional(Box::new(subst_tparams(i, m))),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(subst_tparams(inner, m)), mode: mode.clone(), origin: origin.clone() },
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| subst_tparams(x, m)).collect()),
        Type::Record(fs) => Type::Record(fs.iter().map(|(k, x)| (k.clone(), subst_tparams(x, m))).collect()),
        Type::Fn { deferred, failures, capture_origins, param_modes, params, ret, kind, modifiers, origin, dynamic, identity } => Type::Fn { deferred: deferred.clone(), failures: failures.clone(), capture_origins: capture_origins.clone(),  param_modes: param_modes.clone(), params: params.iter().map(|x| subst_tparams(x, m)).collect(), ret: Box::new(subst_tparams(ret, m)), kind: kind.clone(), modifiers: modifiers.clone(), origin: origin.clone(), dynamic: *dynamic, identity: identity.clone() },
        Type::Dynamic(n) => Type::Dynamic(fortis_types::types::NamedT { deferred: n.deferred.clone(), failures: n.failures.clone(), name: n.name.clone(), args: n.args.iter().map(|a| subst_tparams(a, m)).collect(), package: n.package.clone(), origin: n.origin.clone() }),
        other => other.clone(),
    }
}

fn mentions_self(t: &Type) -> bool {
    match t {
        Type::TypeParam(p) => p == "Self",
        Type::Named(n) => n.name == "Self" || n.args.iter().any(mentions_self),
        Type::Optional(i) | Type::Loan { inner: i, .. } => mentions_self(i),
        Type::Tuple(ts) => ts.iter().any(mentions_self),
        Type::Record(fs) => fs.iter().any(|(_, x)| mentions_self(x)),
        Type::Fn { params, ret, .. } => params.iter().any(mentions_self) || mentions_self(ret),
        Type::Dynamic(n) => n.args.iter().any(mentions_self),
        _ => false,
    }
}

/// A method a `dyn` value of the trait can dispatch: no `Self` but the receiver, no type parameters of its own, a
/// borrowed receiver. Any other is `where Self: Sized`, so the trait stays usable as `dyn I`.
fn dyn_dispatchable(ms: &MethodSig) -> bool {
    // a read plain `fn` parameter is `&dyn Fn` in the trait (D-88 (e)); `fn mut`, `fn once`, an owned or an async
    // callback are taken by value or are not `dyn`-compatible
    let fn_ok = |m: &Mode, t: &Type| match strip(t) {
        Type::Fn { kind, modifiers, .. } => *m == Mode::Read && kind == "fn" && !modifiers.iter().any(|x| x == "async"),
        _ => true,
    };
    ms.type_params.is_empty()
        && ms.receiver != Some(Mode::Owned)
        && !ms.params.iter().any(|(_, m, t)| mentions_self(t) || !fn_ok(m, t))
        && !mentions_self(&ms.ret)
}

fn with_where(sig: String, clause: &str) -> String {
    if sig.contains(" where ") {
        format!("{sig}, {clause}")
    } else {
        format!("{sig} where {clause}")
    }
}

/// The type arguments with which `c` implements the interface `iface`: those it lists, or, for an interface it
/// implements through another's `requires`, those that interface states with `c`'s arguments for it substituted.
fn implements_args(prog: &Program, c: &TypeDef, iface: &str, depth: usize) -> Option<Vec<Type>> {
    if depth > 16 {
        return None;
    }
    if c.implements.iter().any(|i| i == iface) {
        return Some(c.iface_args.iter().find(|(i, _)| i == iface).map(|(_, a)| a.clone()).unwrap_or_default());
    }
    for j in &c.implements {
        let jd = match prog.type_def(j) {
            Some(d) if matches!(d.kind, TypeKind::Interface { .. }) => d,
            _ => continue,
        };
        if j != iface && iface_closure(prog, j).iter().any(|x| x == iface) {
            let jargs = implements_args(prog, c, j, depth + 1).unwrap_or_default();
            let m: BTreeMap<String, Type> = jd.type_params.iter().cloned().zip(jargs).collect();
            // `iface` as `j` states it (directly, or through an interface `j` requires)
            let stated = if jd.requires.iter().any(|r| r == iface) {
                jd.iface_args.iter().find(|(i, _)| i == iface).map(|(_, a)| a.clone()).unwrap_or_default()
            } else {
                implements_args(prog, jd, iface, depth + 1).unwrap_or_default()
            };
            return Some(stated.iter().map(|a| subst_tparams(a, &m)).collect());
        }
    }
    // an interface's own requirements, for the recursion above
    if matches!(c.kind, TypeKind::Interface { .. }) && c.requires.iter().any(|r| r == iface) {
        return Some(c.iface_args.iter().find(|(i, _)| i == iface).map(|(_, a)| a.clone()).unwrap_or_default());
    }
    None
}

/// The trait items through which a checked `is Class` pattern reads the value behind a `dyn` of this trait (DQ1, X-894).
fn any_items(tn: &str) -> String {
    format!("fn {tn}__any(&self) -> &dyn ::std::any::Any;\nfn {tn}__into_any(self: ::std::boxed::Box<Self>) -> ::std::boxed::Box<dyn ::std::any::Any>;")
}

/// Their implementation for a class or enum: the value itself, as `Any`.
fn any_defs(tn: &str) -> String {
    format!("fn {tn}__any(&self) -> &dyn ::std::any::Any {{\n    self\n}}\nfn {tn}__into_any(self: ::std::boxed::Box<Self>) -> ::std::boxed::Box<dyn ::std::any::Any> {{\n    self\n}}")
}

/// The trait of an interface the program declares, from its declaration, and an impl of it for each reachable class
/// or enum that implements it (directly, or through an interface that requires it) delegating to its methods. An
/// interface without methods of its own (a bundle of requirements) is implemented by every type that meets them.
fn declared_trait(prog: &Program, t: &TypeDef, tys: &BTreeSet<String>) -> String {
    let mut out = String::new();
    let tn = ident(&t.name);
    // the interface's own parameters carry no bound (an argument may be a function or a `dynamic` value); one its
    // signatures only lend is `?Sized`, so `dyn M` can instantiate it (D-88 (c))
    let lent = unsized_params(prog, &t.name);
    let tgens: Vec<String> = t.type_params.iter().map(|p| ident(p)).collect();
    let tg = if tgens.is_empty() { String::new() } else { format!("<{}>", tgens.join(", ")) };
    let tgens_decl: Vec<String> = t.type_params.iter().map(|p| if lent.contains(p) { format!("{}: ?::std::marker::Sized", ident(p)) } else { ident(p) }).collect();
    let tg_decl = if tgens_decl.is_empty() { String::new() } else { format!("<{}>", tgens_decl.join(", ")) };
    let own: BTreeMap<String, String> = t.type_params.iter().map(|p| (p.clone(), ident(p))).collect();
    let mut supers = vec!["rt::Show".to_string()];
    for r in t.requires.iter().filter(|r| is_user_iface(prog, r) && tys.contains(*r)) {
        let args = t.iface_args.iter().find(|(i, _)| i == r).map(|(_, a)| a.clone()).unwrap_or_default();
        supers.push(trait_ref(prog, r, &args));
    }
    let methods: Vec<&MethodSig> = t.sigs.iter().filter(|m| m.receiver.is_some()).collect();
    let mut items = Vec::new();
    for ms in &methods {
        let is_async = ms.modifiers.iter().any(|m| m == "async");
        let (sig, _) = iface_method_sig(prog, t, ms, &own, false, &ident(&ms.name));
        // an async method: an `async fn` for static dispatch (no allocation), and a boxed-future twin a `dyn` value
        // dispatches (12.3)
        if is_async || !dyn_dispatchable(ms) {
            items.push(format!("{};", with_where(sig, "Self: ::std::marker::Sized")));
        } else {
            items.push(format!("{sig};"));
        }
        if is_async && dyn_dispatchable(ms) {
            let (dsig, _) = iface_method_sig(prog, t, ms, &own, true, &format!("{}__dyn", ident(&ms.name)));
            items.push(format!("{dsig};"));
        }
    }
    if !methods.is_empty() {
        // the checked `is Class` pattern reads the value behind a `dyn` (DQ1, X-894): each trait names its own pair, so a
        // trait object of an interface that requires another resolves one of them unambiguously
        items.push(any_items(&tn));
    }
    out.push_str(&format!("pub trait {tn}{tg_decl}: {} {{\n{}\n}}\n", supers.join(" + "), indent(&items.join("\n"), 1)));
    if methods.is_empty() {
        // a bundle: every type that meets its requirements has it (as the checker judges it, structurally)
        let mut gens: Vec<String> = tgens_decl.clone();
        gens.push(format!("__X: {} + ?::std::marker::Sized", supers.join(" + ")));
        out.push_str(&format!("impl<{}> {tn}{tg} for __X {{}}\n\n", gens.join(", ")));
        return out;
    }
    for c in prog.types.iter().filter(|c| tys.contains(&c.name) && matches!(c.kind, TypeKind::Class { .. } | TypeKind::Enum { .. })) {
        let args = match implements_args(prog, c, &t.name, 0) {
            Some(a) => a,
            None => continue,
        };
        // a lent `dynamic M` argument is `(dyn M + 'x)`, and the impl ranges over `'x` (D-88 (c))
        let (targs, lent_dyn) = trait_args_lt(prog, &t.name, &args, Some("'x"));
        let mut subst: BTreeMap<String, String> = t.type_params.iter().cloned().zip(targs.iter().cloned()).collect();
        subst.insert("Self".into(), "Self".into());
        // the bounds the implementing methods need on the type's parameters, those of the interfaces this one
        // requires included (their impls are this impl's supertraits)
        let mut class_bounds: Vec<(String, String, Vec<Type>)> = Vec::new();
        for x in iface_closure(prog, &t.name) {
            let xd = match prog.type_def(&x) {
                Some(d) if is_user_iface(prog, &x) => d,
                _ => continue,
            };
            for ms in xd.sigs.iter().filter(|m| m.receiver.is_some()) {
                if let Some(f) = c.methods.iter().find(|(m, _)| *m == ms.name).and_then(|(_, n)| prog.function(n)) {
                    for b in f.bounds.iter().filter(|(p, _, _)| c.type_params.contains(p)) {
                        if !class_bounds.contains(b) {
                            class_bounds.push(b.clone());
                        }
                    }
                }
            }
        }
        let mut defs = Vec::new();
        for ms in &methods {
            let f = match c.methods.iter().find(|(x, _)| *x == ms.name).and_then(|(_, n)| prog.function(n)) {
                Some(f) => f,
                None => continue,
            };
            let (sig, ptys) = iface_method_sig(prog, t, ms, &subst, false, &ident(&ms.name));
            let triv_self = trivial(&fortis_types::types::named(&c.name), prog);
            let mut call_args: Vec<String> = Vec::new();
            let mut k = 0;
            for p in &f.params {
                let l = &f.locals[p.local as usize];
                if l.kind == LocalKind::SelfParam {
                    call_args.push(if triv_self && p.mode == Mode::Read { "*self".to_string() } else { "self".to_string() });
                    continue;
                }
                // the trait passes a parameter as the interface writes it; the method may take it otherwise
                let name = ms.params.get(k).map(|(n, _, _)| ident(n)).unwrap_or_else(|| ident(&l.name));
                let tr = ptys.get(k).cloned().unwrap_or_default();
                let inh = param_ty(&l.ty, p.mode, prog);
                k += 1;
                let by_ref = |x: &str| x.starts_with('&') && !x.starts_with("&mut");
                call_args.push(if tr == inh || (tr.starts_with("&(dyn ") && inh.starts_with("&dyn ")) {
                    // the same type, or the trait's `&(dyn M + 'x)` where the method reads `&dyn M` (a subtype)
                    name
                } else if tr.starts_with("&dyn Fn(") && inh.starts_with("&impl Fn(") {
                    // a function the trait lends as `&dyn Fn` where the method takes `&impl Fn`: `&&dyn Fn` is `Fn` too
                    format!("&{name}")
                } else if by_ref(&tr) && inh.starts_with("impl ") {
                    // a function the trait lends boxed (`&Box<dyn Fn…>`) where the method takes `impl Fn…`
                    format!("&**{name}")
                } else if by_ref(&tr) && inh.starts_with("&dyn ") {
                    // a `dynamic` value the trait lends boxed where the method reads `&dyn I`
                    format!("::std::borrow::Borrow::<{}>::borrow({name})", &inh[1..])
                } else if by_ref(&tr) && !by_ref(&inh) && inh != "&str" {
                    format!("{name}.clone()")
                } else if !by_ref(&tr) && by_ref(&inh) {
                    format!("&{name}")
                } else {
                    name
                });
            }
            let call = format!("{}::{}({})", ident(&c.name), ident(&ms.name), call_args.join(", "));
            // the method's result as the interface declares it: an implementation without `async` or `try` is
            // lifted into the interface's (9.5: an implementation may do less)
            let (m_async, m_try) = (ms.modifiers.iter().any(|m| m == "async"), ms.modifiers.iter().any(|m| m == "try"));
            let (f_async, f_try) = (f.has("async"), f.is_try());
            let lift = |v: String| if m_try && !f_try { format!("Ok({v})") } else { v };
            let body = if m_async {
                if f_async {
                    if m_try && !f_try { format!("{call}.await.map(Ok)") } else { format!("{call}.await") }
                } else {
                    format!("Ok({})", lift(call.clone()))
                }
            } else if !m_try {
                // a function type the interface's parameter stands for is boxed in the trait; the method returns it
                // unboxed
                let arg_map: BTreeMap<String, Type> = t.type_params.iter().cloned().zip(args.iter().cloned()).collect();
                let boxed_ret = matches!(strip(&ms.ret), Type::TypeParam(_)) && matches!(strip(&subst_tparams(&ms.ret, &arg_map)), Type::Fn { .. }) && matches!(strip(&f.ret), Type::Fn { .. });
                if boxed_ret {
                    format!("::std::boxed::Box::new({call})")
                } else {
                    call.clone()
                }
            } else {
                lift(call.clone())
            };
            if m_async {
                // the static `async fn` and its boxed twin
                let static_sig = sig.replacen("fn ", "async fn ", if sig.starts_with("async fn ") { 0 } else { 1 });
                defs.push(format!("{static_sig} {{\n    {body}\n}}"));
                if dyn_dispatchable(ms) {
                    let (dsig, _) = iface_method_sig(prog, t, ms, &subst, true, &format!("{}__dyn", ident(&ms.name)));
                    defs.push(format!("{dsig} {{\n    ::std::boxed::Box::pin(async move {{ {body} }})\n}}"));
                }
            } else {
                defs.push(format!("{sig} {{\n    {body}\n}}"));
            }
        }
        // every declared trait requires `rt::Show`, and a generic type shows only when its parameters do, so the impl
        // asks that of them (as the type's own structural `Show` does) and of nothing else (X-515; D-396)
        let mut cps: Vec<String> = c
            .type_params
            .iter()
            .map(|p| {
                let b = param_bounds(prog, &class_bounds, p);
                // `'static` too: the value is read back through `Any` (DQ1), and a class holds no loan (7.7)
                if b.split(" + ").any(|x| x == "rt::Show") {
                    format!("{}: {b} + 'static", ident(p))
                } else if b.is_empty() {
                    format!("{}: rt::Show + 'static", ident(p))
                } else {
                    format!("{}: {b} + rt::Show + 'static", ident(p))
                }
            })
            .collect();
        // a class that holds a closure, directly or in a class field, is generic over it (`field_slots`): the impl
        // ranges over that hidden parameter too, `'static` for the same `Any`
        let hidden = callable_generics(c, prog);
        cps.extend(hidden.iter().map(|(_, b)| format!("{b} + 'static")));
        if lent_dyn {
            cps.insert(0, "'x".into());
        }
        defs.push(any_defs(&tn));
        let cg = if cps.is_empty() { String::new() } else { format!("<{}>", cps.join(", ")) };
        let cargs: Vec<String> = c.type_params.iter().map(|p| ident(p)).chain(hidden.iter().map(|(n, _)| n.clone())).collect();
        let ca = if cargs.is_empty() { String::new() } else { format!("<{}>", cargs.join(", ")) };
        let tref = if targs.is_empty() { tn.clone() } else { format!("{tn}<{}>", targs.join(", ")) };
        out.push_str(&format!("impl{cg} {tref} for {}{ca} {{\n{}\n}}\n", ident(&c.name), indent(&defs.join("\n"), 1)));
    }
    out.push('\n');
    out
}

/// The statement registering the program's observed `async` functions with the runtime, so that a task cancelled
/// before it starts writes its `not_started` frame (13; D-27); empty when there are none.
fn observed_table(prog: &Program) -> String {
    let rows: Vec<String> = prog
        .functions
        .iter()
        .filter(|f| f.has("async") && f.body.is_some())
        .filter(|f| !f.borrows_observation())
        .filter_map(|f| f.observe.as_ref().map(|s| format!("({:?}, {:?}, {})", gen::source_name(f), fortis_mir::metrics::declared(s), schema_version(prog, s))))
        .collect();
    if rows.is_empty() {
        String::new()
    } else {
        format!("    rt::records::observed(&[{}]);\n", rows.join(", "))
    }
}

/// An observation schema's `version` (1 when it declares none), carried by every record (Platform 6.1).
pub(crate) fn schema_version(prog: &Program, schema: &str) -> u32 {
    prog.types
        .iter()
        .find_map(|t| match &t.kind {
            TypeKind::Observation { version, .. } if t.name == schema => Some(*version),
            _ => None,
        })
        .unwrap_or(1)
}

/// An observation schema's bounded `String` fields and their bounds, which the frame is cut to (LANG-13-03).
fn schema_bounds(prog: &Program, schema: &str) -> Vec<(String, usize)> {
    prog.types
        .iter()
        .filter(|t| t.name == schema)
        .flat_map(|t| match &t.kind {
            TypeKind::Observation { fields, .. } => fields
                .iter()
                .filter_map(|(n, ty, _)| match ty {
                    Type::Refined { hi: Some(hi), kind, .. } if kind == "scalars" => Some((n.clone(), *hi as usize)),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        })
        .collect()
}

// ---- N4 (D-1608): closures held where Rust has no type for them
/// Where a type holds a closure that Rust cannot name without boxing it: an enum's payload, or an optional or a
/// tuple in a class field (`impl Fn…` is refused there, rustc E0562). A class's own function field is its hidden
/// parameter instead (D-988). Boxing would allocate where the checkers charge no `alloc` (Appendix C), so such a
/// type is not lowered: the place, described for the refusal.
///
/// A collection or a cell of the standard library that holds a closure in a field or a payload (`fs: List[fn(Int)
/// Int]`, `Map[String, fn() T]`, `Shared[fn() T]`, a list of classes that hold one) has no Rust type either, and is
/// refused with the field's type written over `dynamic fn` (D-2305), which LR 8.4 asks for where the functions differ.
/// Returns the place, described for the refusal, and the refusal's end: the defect and its correction.
fn unrepresented_callable(t: &TypeDef, prog: &Program) -> Option<(String, String)> {
    fn holds(ty: &Type, prog: &Program) -> bool {
        match strip(ty) {
            Type::Fn { dynamic: false, .. } => true,
            Type::Optional(i) => holds(i, prog),
            Type::Tuple(ts) => ts.iter().any(|t| holds(t, prog)),
            // a record holds its fields as a tuple does: `{ step: fn(Int) Int }` has no Rust type either (the outside
            // review's follow-up)
            Type::Record(fs) => fs.iter().any(|(_, t)| holds(t, prog)),
            _ => name_of(ty) == Some("Future") || holds_callable(ty, prog),
        }
    }
    let user = |n: &fortis_types::types::NamedT| !fortis_types::decls::is_standard(&n.package) && user_type(&n.name, prog);
    // a closure (not a future) a value holds directly, or through a class's hidden callable slot
    fn closure(ty: &Type, prog: &Program) -> bool {
        match strip(ty) {
            Type::Fn { dynamic: false, .. } => true,
            Type::Optional(i) => closure(i, prog),
            Type::Tuple(ts) => ts.iter().any(|t| closure(t, prog)),
            Type::Record(fs) => fs.iter().any(|(_, t)| closure(t, prog)),
            Type::Named(_) if holds_callable(ty, prog) => prog.type_def(name_of(ty).unwrap_or_default()).is_some_and(|d| {
                let subst: crate::callable::Subst = d.type_params.iter().cloned().zip(args_of(ty)).collect();
                callable_slots(d, prog).iter().any(|s| name_of(&subst_tparams(s, &subst)) != Some("Future"))
            }),
            // a generic class of the program made over a closure (`Box[fn(Int) Int]`) holds it in a field of type `T`
            Type::Named(n) if !fortis_types::decls::is_standard(&n.package) && user_type(&n.name, prog) => n.args.iter().any(|a| closure(a, prog)),
            _ => false,
        }
    }
    // a closure held by a standard collection or cell, at any depth: an element type Rust cannot name in a field
    fn contained(ty: &Type, prog: &Program, user: &dyn Fn(&fortis_types::types::NamedT) -> bool) -> bool {
        match strip(ty) {
            Type::Named(n) if !user(n) && n.name != "Future" => n.args.iter().enumerate().any(|(i, a)| {
                // a `VariantMap`'s function values are boxed, so entries of different closures share a type (D-1882)
                let boxed = n.name == "VariantMap" && i == 1 && matches!(strip(a), Type::Fn { dynamic: false, .. });
                !boxed && closure(a, prog) || contained(a, prog, user)
            }),
            Type::Named(n) => n.args.iter().any(|a| contained(a, prog, user)),
            Type::Optional(i) => contained(i, prog, user),
            Type::Tuple(ts) => ts.iter().any(|t| contained(t, prog, user)),
            Type::Record(fs) => fs.iter().any(|(_, t)| contained(t, prog, user)),
            _ => false,
        }
    }
    // the field's type with each closure it holds made `dynamic`: what the refusal tells the program to write
    fn dynamic_form(ty: &Type) -> Type {
        let mut t = ty.clone();
        fn go(t: &mut Type) {
            match t {
                Type::Fn { dynamic, params, ret, .. } => {
                    *dynamic = true;
                    params.iter_mut().for_each(go);
                    go(ret);
                }
                Type::Named(n) | Type::Dynamic(n) => n.args.iter_mut().for_each(go),
                Type::Refined { base, .. } => base.args.iter_mut().for_each(go),
                Type::Optional(i) | Type::Loan { inner: i, .. } => go(i),
                Type::Tuple(ts) => ts.iter_mut().for_each(go),
                Type::Record(fs) => fs.iter_mut().for_each(|(_, t)| go(t)),
                _ => {}
            }
        }
        go(&mut t);
        t
    }
    let collection = |ty: &Type| {
        let fix = if strip(ty).show() == dynamic_form(ty).show() {
            "make the closure field of the class it holds `dynamic fn`".to_string()
        } else {
            format!("declare it `{}`", dynamic_form(ty).show())
        };
        format!("native code has no type for a closure inside a collection or a cell without boxing it (D-2305); {fix}, as LR 8.4 asks where the functions differ")
    };
    const D1608: &str = "native code has no type for a closure there without boxing it (D-1608); hold the closure in a class field of its own";
    match &t.kind {
        TypeKind::Enum { variants } => variants.iter().find_map(|v| v.fields.iter().find_map(|(n, ft)| {
            if contained(ft, prog, &user) {
                Some((format!("variant `{}` has a payload `{n}` of type `{}` that holds a closure", v.name, ft.show()), collection(ft)))
            } else if holds(ft, prog) {
                Some((format!("variant `{}` has a payload `{n}` that holds a closure", v.name), D1608.to_string()))
            } else { None }
        })),
        TypeKind::Class { fields } => fields.iter().find_map(|f| {
            if contained(&f.ty, prog, &user) {
                Some((format!("field `{}` is a `{}` that holds a closure", f.name, f.ty.show()), collection(&f.ty)))
            } else if matches!(strip(&f.ty), Type::Optional(_) | Type::Tuple(_) | Type::Record(_)) && holds(&f.ty, prog) {
                let shape = match strip(&f.ty) { Type::Optional(_) => "an optional", Type::Tuple(_) => "a tuple", _ => "a record" };
                Some((format!("field `{}` is {shape} that holds a closure", f.name), D1608.to_string()))
            } else { None }
        }),
        // a newtype over a collection or a cell of closures: its representation has no Rust type (D-2305)
        TypeKind::Newtype { repr } if contained(repr, prog, &user) => {
            Some((format!("representation is a `{}` that holds a closure", repr.show()), collection(repr)))
        }
        _ => None,
    }
}

/// Refuse every reachable use of a type with an unrepresented closure, naming the function and the place; drop
/// such a type, and its own methods, when nothing else reaches it, so a declaration alone still builds (D-1608).
fn payload_callables(prog: &Program, fns: &mut BTreeSet<String>, tys: &mut BTreeSet<String>) -> Vec<LowerError> {
    let offending: Vec<(&TypeDef, (String, String))> = prog.types.iter().filter(|t| tys.contains(&t.name) && is_user_module(&t.module))
        .filter_map(|t| unrepresented_callable(t, prog).map(|why| (t, why))).collect();
    let mut errors = Vec::new();
    for (t, (why, refusal)) in offending {
        let own: BTreeSet<&String> = t.methods.iter().map(|(_, f)| f).chain(t.cleanup.iter()).collect();
        let mentions = |ty: &Type| { let mut seen = BTreeSet::new(); note_names(ty, &mut seen); seen.contains(&t.name) };
        let user = prog.functions.iter().filter(|f| fns.contains(&f.name) && !own.contains(&f.name)).find(|f| {
            let mut found = mentions(&f.ret) || f.locals.iter().any(|l| mentions(&l.ty));
            if let Some(b) = &f.body {
                visit_block(b, &mut |e| {
                    found |= mentions(&e.ty) || matches!(&e.kind, ExprKind::Construct { ty, .. } | ExprKind::Variant { ty, .. } if *ty == t.name);
                });
            }
            found
        });
        // a type whose field holds this one is a use of it too
        let held = prog.types.iter().filter(|o| o.name != t.name && tys.contains(&o.name)).any(|o| match &o.kind {
            TypeKind::Class { fields } => fields.iter().any(|f| mentions(&f.ty)),
            TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, ft)| mentions(ft))),
            _ => false,
        });
        match user {
            Some(f) => errors.push(LowerError { function: f.name.clone(), line: f.line, message: format!(
                "`{}` uses `{}`, whose {why}: {refusal}", f.label, shown_name(&t.name)) }),
            None if !held => {
                tys.remove(&t.name);
                for m in own { fns.remove(m); }
            }
            None => {}
        }
    }
    errors
}

/// The futures an `if` or a `match` expression chooses between, each with its place among them, when its branches make
/// different futures (each state machine is its own Rust type): every one is lowered as its place in the nest of inline
/// choices a future returned from several `return`s has (D-1617; D-1852). By the expression's address. An expression
/// whose branches make the same future (one function, one shape) has one type and is not here.
pub(crate) fn future_items(body: &Block) -> std::collections::HashMap<usize, (usize, usize)> {
    let mut out = std::collections::HashMap::new();
    visit_block(body, &mut |e| {
        if let Some(given) = chosen_futures(e) {
            let n = given.len();
            out.extend(given.into_iter().enumerate().map(|(i, x)| (x as *const Expr as usize, (i, n))));
        }
    });
    out
}

/// The branches' values of an `if` or `match` expression that chooses between different futures; None for any other.
fn chosen_futures(e: &Expr) -> Option<Vec<&Expr>> {
    fn shape(e: &Expr) -> String {
        match &e.kind {
            ExprKind::Temp { value, .. } => shape(value),
            ExprKind::Call { callee, args } => {
                let head = match callee {
                    Callee::Func(n) => format!("f:{n}"),
                    Callee::Intrinsic(n) => format!("i:{n}"),
                    Callee::Virtual { method } => format!("m:{method}"),
                    Callee::Value(_) => "v".to_string(),
                };
                let inner: Vec<String> = args.iter().filter(|a| name_of(&a.value.ty) == Some("Future")).map(|a| shape(&a.value)).collect();
                format!("{head}({})", inner.join(","))
            }
            ExprKind::Place(p, _) => format!("p:{}:{:?}", p.local, p.proj),
            _ => format!("{:?}", std::mem::discriminant(&e.kind)),
        }
    }
    if name_of(strip(&e.ty)) != Some("Future") {
        return None;
    }
    let mut given = Vec::new();
    match &e.kind {
        ExprKind::If { then, els, .. } => {
            own_gives(then, &mut given);
            own_gives(els, &mut given);
        }
        ExprKind::Match { arms, .. } => arms.iter().for_each(|a| match &a.body {
            ArmBody::Expr(x) => given.push(x),
            ArmBody::Block(b) => own_gives(b, &mut given),
        }),
        _ => return None,
    }
    // a branch that leaves (`fail`, `return`) makes no future
    given.retain(|x| name_of(&x.ty) != Some("Never"));
    // a branch that is itself such a choice has a type of its own
    let mut shapes: Vec<String> = given.iter().map(|x| shape(x)).collect();
    shapes.sort();
    shapes.dedup();
    (shapes.len() > 1 || given.len() > 1 && given.iter().any(|x| chosen_futures(x).is_some())).then_some(given)
}

/// The values a value block gives: those of its own `give`s, at any depth of its statements, not of a block inside one
/// of its expressions.
fn own_gives<'b>(b: &'b Block, out: &mut Vec<&'b Expr>) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Give(v) => out.push(v),
            StmtKind::If { then, els, .. } => {
                own_gives(then, out);
                if let Some(e) = els {
                    own_gives(e, out);
                }
            }
            StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } | StmtKind::For { body, .. } => own_gives(body, out),
            StmtKind::Match { arms, .. } => arms.iter().for_each(|a| if let ArmBody::Block(b) = &a.body { own_gives(b, out) }),
            _ => {}
        }
    }
}

// ---- the integrator's rule for 1.1.0 (X-1156): no known shape reaches rustc. Each shape below gave E-INT-002 (rustc's
// own error); it is refused before any Rust is written, with E-INT-001 naming the function, the shape and the
// workaround its defect record gives. The checkers accept each, and the interpreter and the VM run it.
const DATA_NAMES: &[&str] = &["Database", "Db", "Tx"];

/// An intrinsic of the data kit: its opening calls (`Sqlite.open`, `Postgres.open`) and the members of its types.
fn data_intrinsic(n: &str) -> bool {
    ["Sqlite.", "Postgres.", "kit:fortis.data", "fortis.data.", "Database.", "Db.", "Tx."].iter().any(|p| n.starts_with(p))
}

/// The name of a type that a value of this type is, through a loan, an optional and an outcome.
fn value_name(t: &Type) -> Option<&str> {
    match strip(t) {
        Type::Loan { inner, .. } | Type::Optional(inner) => value_name(inner),
        Type::Named(n) if n.name == "Outcome" => n.args.first().and_then(value_name),
        Type::Named(n) => Some(n.name.as_str()),
        _ => None,
    }
}

/// Whether a type holds a future, through tuples, records, optionals and outcomes (D-1582).
fn holds_future(t: &Type) -> bool {
    match strip(t) {
        Type::Named(n) if n.name == "Future" => true,
        Type::Named(n) if n.name == "Outcome" => n.args.iter().any(holds_future),
        Type::Optional(i) | Type::Loan { inner: i, .. } => holds_future(i),
        Type::Tuple(ts) => ts.iter().any(holds_future),
        Type::Record(fs) => fs.iter().any(|(_, t)| holds_future(t)),
        _ => false,
    }
}

/// Whether a type is a scope, or holds one (an optional, a tuple, a record, a loan of one) (D-2582).
fn holds_scope(t: &Type, prog: &Program) -> bool {
    match strip(t) {
        Type::Named(n) => n.name == "Scope" && !user_type("Scope", prog),
        Type::Optional(i) | Type::Loan { inner: i, .. } => holds_scope(i, prog),
        Type::Tuple(ts) => ts.iter().any(|t| holds_scope(t, prog)),
        Type::Record(fs) => fs.iter().any(|(_, t)| holds_scope(t, prog)),
        _ => false,
    }
}

/// A place of the launching function that a future made in `e` keeps a loan of, by its local's name (D-1582): an
/// argument read, aliased or edited (not copied, not moved) by a call that makes a future, the cold future holding it;
/// and, through a local moved or read into `e`, what that local's initialiser lends. A value computed from a place
/// before the future is made (`compute(msg.byteCount())`) lends nothing.
fn future_loan(e: &Expr, f: &Function, prog: &Program, inits: &std::collections::HashMap<LocalId, Expr>, depth: u32) -> Option<String> {
    let mut found: Option<String> = None;
    visit_expr(e, &mut |x| {
        if found.is_some() {
            return;
        }
        match &x.kind {
            // an async function, an async method (a `dynamic` receiver's too) or an async function value: its cold
            // future holds its arguments; a synchronous call's future cannot hold a loan its signature does not name
            ExprKind::Call { callee, args } if match callee {
                Callee::Func(n) => prog.function(n).is_some_and(|g| g.has("async")),
                Callee::Virtual { .. } => name_of(strip(&x.ty)) == Some("Future"),
                Callee::Value(h) => matches!(strip(&h.ty), Type::Fn { modifiers, .. } if modifiers.iter().any(|m| m == "async")),
                Callee::Intrinsic(_) => false,
            } => {
                let lent = |a: &Expr| matches!(&a.kind, ExprKind::Place(_, Use::Read | Use::Alias | Use::Editable)) && !trivial(&a.ty, prog) && !loan_is_value(&a.ty, prog);
                let head = match callee { Callee::Value(h) => Some(&**h), _ => None };
                if let Some(a) = args.iter().map(|a| &a.value).chain(head).find(|a| lent(a)) {
                    if let ExprKind::Place(p, _) = &a.kind {
                        found = Some(f.locals[p.local as usize].name.clone());
                    }
                }
            }
            ExprKind::Place(p, Use::Move | Use::Read) if depth < 4 && holds_future(&x.ty) => {
                if let Some(init) = inits.get(&p.local) {
                    found = future_loan(init, f, prog, inits, depth + 1);
                }
            }
            _ => {}
        }
    });
    found
}

/// The first known shape each reachable function has, refused by name (D-2301, D-2356, D-2379, D-2582, D-1582).
fn known_refusals(prog: &Program, fns: &BTreeSet<String>) -> Vec<LowerError> {
    let mut errors = Vec::new();
    let reachable = || prog.functions.iter().filter(|f| fns.contains(&f.name));
    // D-2356: a type of the program named as a type of `fortis.data` whose values the program has (a `Database` from
    // `Sqlite.open` or `Postgres.open`, a `Db` from `connect`, a `Tx` from `transaction`): native code gives the two one
    // name. A program type named as a kit type the program never has (`class Db` beside `Sqlite.open` alone) builds.
    let mut used: BTreeSet<String> = BTreeSet::new();
    for f in reachable() {
        if let Some(body) = &f.body {
            visit_block(body, &mut |e| {
                if let ExprKind::Call { callee: Callee::Intrinsic(n), args } = &e.kind {
                    if data_intrinsic(n) {
                        let prefix = n.split('.').next().unwrap_or("");
                        let names = std::iter::once(prefix).chain(value_name(&e.ty)).chain(args.iter().filter_map(|a| value_name(&a.value.ty)));
                        used.extend(names.filter(|x| DATA_NAMES.contains(x)).map(str::to_string));
                    }
                }
            });
        }
    }
    let clashing: Vec<&str> = DATA_NAMES.iter().copied()
        .filter(|n| used.contains(*n))
        .filter(|n| prog.types.iter().any(|t| t.name == *n && is_user_module(&t.module) && matches!(t.kind, TypeKind::Class { .. } | TypeKind::Enum { .. } | TypeKind::Newtype { .. })))
        .collect();
    for f in reachable() {
        let mut why: Option<(u32, String)> = None;
        let refuse = |why: &mut Option<(u32, String)>, line: u32, m: String| { why.get_or_insert((line, m)); };
        // D-2582: a scope taken as a parameter, alone or in an optional, a tuple or a record, has no Rust type outside the
        // body that declares it
        for p in &f.params {
            if holds_scope(&f.locals[p.local as usize].ty, prog) {
                refuse(&mut why, f.line, format!("`{}` takes the scope `{}` as a parameter: native code has no type for a scope outside the body that declares it (D-2582); launch and abandon the tasks in the async function that declares the scope", f.label, p.name));
            }
        }
        // D-2301: a codec interface as a bound names no trait the runtime has, and one function cannot encode or
        // decode each instantiation by its own rule
        for (p, i, _) in &f.bounds {
            if iface_closure(prog, i).iter().any(|x| ["Encodable", "Decodable", "Codec"].iter().any(|n| is_core_iface(prog, x, n))) {
                refuse(&mut why, f.line, format!("`{}` bounds its type parameter `{p}` by `{}`, a codec interface: native code has no trait for it, and one function cannot encode or decode each instantiation by its own rule (D-2301); encode or decode the value where its type is known (`Holder[Int].toText()`) and pass the text or the bytes to the generic function", f.label, shown_name(i)));
            }
        }
        // D-1654: a map or a set whose key hashes a map or a set (`Map[Map[Int, Int], Int]`, `Set[FixedMap[…]]`, a key
        // class with a map field): the checkers call every map `Hashable`, the runtime's maps have no hash, and the
        // interpreter and the VM stop with a dynamic check where one is hashed
        let mut keyed = f.locals.iter().map(|l| &l.ty).chain(std::iter::once(&f.ret)).find_map(|t| keyed_by_map(t, prog, &mut Vec::new()));
        if keyed.is_none() {
            if let Some(body) = &f.body {
                visit_block(body, &mut |e| {
                    if keyed.is_none() {
                        keyed = keyed_by_map(&e.ty, prog, &mut Vec::new());
                    }
                });
            }
        }
        if let Some((outer, map)) = keyed {
            refuse(&mut why, f.line, format!("`{}` uses `{}`, whose key hashes a `{}`: native code has no hash for a map or a set (D-1654), and the interpreter and the VM stop with a dynamic check where one is hashed; key it by a value that identifies the entry, such as an `Int` or a `String`", f.label, outer.show(), map.show()));
        }
        // D-2379: an exclusive loan of a trivial class (or an optional one), or one of a number or a Boolean given by an
        // `if` or a `match` expression
        let ret = match &f.ret { Type::Optional(i) => &**i, t => t };
        let returned_loan = match ret { Type::Loan { inner, mode, .. } if mode == "editable" && trivial(inner, prog) => Some(&**inner), _ => None };
        if let Some(inner) = returned_loan.filter(|i| !scalar(i)) {
            refuse(&mut why, f.line, format!("`{}` returns an exclusive loan of `{}`, a trivial type, which native code passes by value (D-2379); declare the type without `trivial`, or return the value", f.label, inner.show()));
        }
        let Some(body) = &f.body else {
            if let Some((line, message)) = why { errors.push(LowerError { function: f.name.clone(), line, message }); }
            continue;
        };
        // D-2573: different functions in one collection that no binding of a declared `fn` element type holds
        if let Some((line, m)) = gen::closure_list_refusal(prog, f) {
            refuse(&mut why, line, m);
        }
        // a function native code writes as a Rust `fn`, not an `async fn` (D-2582)
        let sync = !(cancellation::function(f) && !f.label.starts_with("test "));
        let mut inits: std::collections::HashMap<LocalId, Expr> = std::collections::HashMap::new();
        visit_block_with(body, &mut |_| {}, &mut |s| {
            if let StmtKind::Let { local, init } = &s.kind {
                inits.insert(*local, init.clone());
            }
        });
        let mut returned: Option<(u32, String)> = None;
        visit_block_with(body, &mut |e| match &e.kind {
            ExprKind::Call { callee: Callee::Intrinsic(n), args } => {
                if sync && (n == "Task.abandon" || matches!(n.as_str(), "Map.add" | "OrderedMap.add") && args.get(2).is_some_and(|a| name_of(&a.value.ty) == Some("Task"))) {
                    refuse(&mut why, e.line, format!("`{}` abandons a task, which waits for it to end, in a function that is not `async` (D-2582); abandon it in the async function that declares the scope", f.label));
                }
                // a task stored in a collection by a synchronous function: the task it holds lives for the call, and a
                // collection's task names no scope (rustc's lifetime error; the outside review's follow-up)
                let stores = matches!(n.as_str(), "Map.set" | "Map.replace" | "OrderedMap.set" | "OrderedMap.replace" | "List.push" | "List.set" | "List.insert");
                if sync && stores && args.iter().skip(1).any(|a| name_of(strip(&a.value.ty)) == Some("Task")) {
                    refuse(&mut why, e.line, format!("`{}` stores a task in a collection in a function that is not `async` (D-2582); launch, keep and abandon the tasks in the async function that declares the scope", f.label));
                }
                if data_intrinsic(n) {
                    let prefix = n.split('.').next().unwrap_or("");
                    let names: Vec<&str> = std::iter::once(prefix).chain(value_name(&e.ty)).chain(args.iter().filter_map(|a| value_name(&a.value.ty))).collect();
                    if let Some(c) = clashing.iter().find(|c| names.contains(c)) {
                        refuse(&mut why, e.line, format!("`{}` uses `fortis.data`'s `{c}` beside the program's own `{c}`, which native code gives the kit's type's name (D-2356); give the program's type another name", f.label));
                    }
                }
                // D-1582: a task whose result is (or holds) a future that borrows a value of the launching function
                if matches!(n.as_str(), "Scope.launch" | "Scope.launchParallel" | "Scope.launchBlocking") && args_of(&e.ty).first().is_some_and(holds_future) {
                    // the launched work, not the scope it is launched on
                    if let Some(place) = args.iter().skip(1).find_map(|a| future_loan(&a.value, f, prog, &inits, 0)) {
                        refuse(&mut why, e.line, format!("`{}` launches a task whose result is a future that borrows `{place}`: a task's result outlives the borrow (D-1582); await the future inside the task (`return await f`) instead of returning it unpolled", f.label));
                    }
                }
            }
            // D-2650: an associated function (one without `self`) of a class that holds a closure or a future in a field:
            // the class's Rust type takes the field's type as a hidden parameter, which a call through the type has
            // nothing to infer from (rustc E0107 for a generic class, E0283 otherwise)
            ExprKind::Call { callee: Callee::Func(n), args } => {
                if let Some((owner, field)) = prog.function(n).and_then(|g| slotted_static(prog, g)) {
                    let method = prog.function(n).map_or(String::new(), |g| g.label.trim_start_matches("method ").to_string());
                    refuse(&mut why, e.line, format!("`{}` calls `{method}`, an associated function of `{}`, whose field `{field}` holds a closure of a function type: native code gives the class that closure's type as a hidden parameter, which a call through the type cannot name (D-2650); make the value with its constructor where the closure is made (`{}(…)`), or declare the field `dynamic` (`{field}: dynamic fn …`)", f.label, shown_name(&owner), shown_name(&owner)));
                }
                // D-1654 through a generic function: a type parameter bounded by `Hashable` (natively `Eq + Hash`) given a
                // value that hashes a map or a set
                if let Some(g) = prog.function(n) {
                    for (i, a) in args.iter().enumerate() {
                        let Some(p) = g.params.iter().find(|p| p.name == a.param).or_else(|| g.params.get(i)) else { continue };
                        let Type::TypeParam(tp) = strip(&g.locals[p.local as usize].ty) else { continue };
                        let hashed = g.bounds.iter().any(|(bp, iface, _)| bp == tp && iface_closure(prog, iface).iter().any(|x| is_core_iface(prog, x, "Hashable")));
                        if let Some(map) = hashed.then(|| hashed_map(&a.value.ty, prog, &mut Vec::new())).flatten() {
                            refuse(&mut why, e.line, format!("`{}` gives `{}`'s `{tp}`, which must be `Hashable`, a value that hashes a `{}`: native code has no hash for a map or a set (D-1654), and the interpreter and the VM stop with a dynamic check where one is hashed; pass a value that identifies the map, such as an `Int` or a `String`", f.label, g.label.trim_start_matches("function ").trim_start_matches("method "), map.show()));
                        }
                    }
                }
            }
            // D-360 through a function value or a `dynamic` method, whose parameters the call's type names
            ExprKind::Call { callee: Callee::Value(head), args } => {
                if let Type::Fn { params, .. } = strip(&head.ty) {
                    for (i, a) in args.iter().enumerate() {
                        if let Some(m) = params.get(i).and_then(|pt| crate::gen::aggregate_loan_refusal(&f.label, "a function value", &format!("{}", i + 1), &a.value, pt, prog)) {
                            refuse(&mut why, e.line, m);
                        }
                    }
                }
            }
            ExprKind::Call { callee: Callee::Virtual { method }, args } => {
                let receiver = args.first().map(|a| match strip(&a.value.ty) { Type::Loan { inner, .. } => (**inner).clone(), t => t.clone() });
                let sig = match receiver.as_ref().map(strip) {
                    Some(Type::Dynamic(n)) | Some(Type::Named(n)) => prog.type_def(&n.name).and_then(|d| d.sigs.iter().find(|s| &s.name == method)),
                    _ => None,
                };
                if let Some(sig) = sig {
                    for a in args.iter().skip(1) {
                        if let Some(m) = sig.params.iter().find(|(name, _, _)| *name == a.param).and_then(|(name, _, pt)| crate::gen::aggregate_loan_refusal(&f.label, &format!("the method `{method}`"), &format!("`{name}`"), &a.value, pt, prog)) {
                            refuse(&mut why, e.line, m);
                        }
                    }
                }
            }
            _ => {}
        }, &mut |s| {
            // D-2379: an exclusive loan of a number or a Boolean returned from an `if` or a `match` expression
            if let Some(inner) = returned_loan.filter(|i| scalar(i)) {
                if let StmtKind::Return(Some(v)) = &s.kind {
                    let v = match &v.kind { ExprKind::Temp { value, .. } => &**value, ExprKind::Present(value) => &**value, _ => v };
                    if matches!(v.kind, ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)) {
                        refuse(&mut returned, s.line, format!("`{}` returns an exclusive loan of `{}` from an `if` or a `match` expression (D-2379); write `return editable …` in each branch of an `if` or a `match` statement", f.label, inner.show()));
                    }
                }
            }
        });
        if let Some((line, message)) = why.or(returned) {
            errors.push(LowerError { function: f.name.clone(), line, message });
        }
    }
    errors
}

/// Every nominal type a type names.
fn note_names(t: &Type, out: &mut BTreeSet<String>) {
    match t {
        Type::Named(n) => { out.insert(n.name.clone()); n.args.iter().for_each(|a| note_names(a, out)); }
        Type::Refined { base, .. } => { out.insert(base.name.clone()); }
        Type::Optional(i) | Type::Loan { inner: i, .. } => note_names(i, out),
        Type::Tuple(ts) => ts.iter().for_each(|a| note_names(a, out)),
        Type::Record(fs) => fs.iter().for_each(|(_, a)| note_names(a, out)),
        Type::Fn { params, ret, .. } => { params.iter().for_each(|a| note_names(a, out)); note_names(ret, out); }
        Type::Dynamic(n) => { out.insert(n.name.clone()); }
        _ => {}
    }
}
// ---- end N4

pub fn lower(prog: &Program, opts: &Options) -> Result<Lowered, Vec<LowerError>> {
    // Canonicalise only the native representation, after shared IR validation.
    // Read optional results own their tag and lend their payload (D-831).
    let mut represented = prog.clone();
    // a generic function is instantiated at a call where no adapter carries its function values (X-1323)
    specialise::prepare(&mut represented);
    fortis_mir::names::map_types(&mut represented, &mut types::optional_loan_repr);
    annotated_type_params(&mut represented);
    let cancellation_refusals = cancellation::prepare(&mut represented);
    mark_async_cycles(&mut represented);
    completed::prepare(&mut represented);
    let prog = &represented;
    // a test build reports a test that reaches a construct without a native lowering yet as `unbuilt`, as the
    // builder does, instead of refusing the whole program
    let pruned;
    let prog = if opts.tests {
        pruned = prune_tests(prog);
        &pruned
    } else {
        prog
    };
    let (mut fns, mut tys) = reachable(prog, opts.tests);
    // D-1608: a closure in an enum payload, an optional or a tuple field is refused by name, and a declaration of
    // that shape that no reachable code uses is not emitted
    let unrepresented = payload_callables(prog, &mut fns, &mut tys);
    if !unrepresented.is_empty() { return Err(unrepresented); }
    let known = known_refusals(prog, &fns);
    if !known.is_empty() { return Err(known); }
    let boxing_errors: Vec<_> = prog.functions.iter()
        .filter(|f| fns.contains(&f.name) && f.has("noalloc") && f.has(cancellation::ALLOCATES))
        .map(|f| LowerError { function: f.name.clone(), line: f.line,
            message: format!("noalloc function `{}` reaches recursive pool cancellation that requires boxing a cancellable frame", f.name) }).collect();
    if !boxing_errors.is_empty() { return Err(boxing_errors); }
    // D-1611: pool work that calls a function value the lowering cannot follow, which a value reaching
    // checkpoint() may be, is refused rather than run without observing cancellation.
    let unfollowed: Vec<_> = cancellation_refusals.into_iter().filter(|(function, _, _)| fns.contains(function))
        .map(|(function, line, message)| LowerError { function, line, message }).collect();
    if !unfollowed.is_empty() { return Err(unfollowed); }
    // X-1146: the synchronous trait ABI cannot propagate an internal cancellation exit.
    // Refuse it here, naming the implementation, rather than emitting invalid Rust or
    // running a checkpoint through the non-cancellable synchronous adapter.
    let mut interface_errors = Vec::new();
    for iface in prog.types.iter().filter(|t| tys.contains(&t.name) && matches!(t.kind, TypeKind::Interface { .. }) && !t.sigs.is_empty()) {
        for class in prog.types.iter().filter(|t| tys.contains(&t.name) && implements_args(prog, t, &iface.name, 0).is_some()) {
            for method in &iface.sigs {
                if method.modifiers.iter().any(|m| m == "async") { continue; }
                if let Some(f) = class.methods.iter().find(|(m, _)| m == &method.name).and_then(|(_, n)| prog.function(n)) {
                    if f.has(cancellation::MARKER) {
                        interface_errors.push(LowerError { function: f.name.clone(), line: f.line,
                            message: format!("synchronous interface method `{}` reaches checkpoint and requires a cancellable trait calling convention (D-1575); call the method on a concrete receiver in checkpoint-reaching pool work, rather than through the interface", f.name) });
                    }
                }
            }
        }
    }
    if !interface_errors.is_empty() { return Err(interface_errors); }
    let names = rust_names(prog, &fns);
    let mut audit = Audit::default();
    let mut errors: Vec<LowerError> = Vec::new();
    let mut out = String::new();
    out.push_str("// Generated by the Fortis production lowering (DEL-36) from the validated typed IR. Do not edit.\n");
    out.push_str("#![forbid(unsafe_code)]\n#![allow(dead_code, non_snake_case, non_camel_case_types, unused_imports, unused_variables, unused_mut, unused_parens, unreachable_code, unused_labels, unused_braces, irrefutable_let_patterns, clippy::all)]\n");
    out.push_str("use fortis_native as rt;\nuse rt::Show;\n\n");
    out.push_str("pub enum TestFailure {\n    Failure(rt::Failure),\n    Expect(::std::string::String),\n}\nimpl ::std::convert::From<rt::Failure> for TestFailure {\n    fn from(f: rt::Failure) -> Self {\n        TestFailure::Failure(f)\n    }\n}\n\n");
    // ---- types
    let codec_set = codec::codec_types(prog);
    let recursive = recursive_functions(prog, &fns);
    let mut impls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut lower_default = |e: &Expr| -> String {
        let dummy = Function { name: "main::field default".into(), label: "field default".into(), module: "main".into(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
        let mut audit = Audit::default();
        let mut g = FnGen::new(prog, &dummy, &mut audit, &names);
        g.expr(e, gen::Want::Value)
    };
    for t in &prog.types {
        if !tys.contains(&t.name) || (BUILTIN_TYPES.contains(&t.name.as_str()) && !is_user_module(&t.module)) {
            continue;
        }
        // The prelude and the standard module expose the same type (for example time.Instant).
        // Emit its declaring module's definition once, as the checker's core identity does (D-593).
        if t.module == "fortis.prelude" && prog.types.iter().any(|other| other.name == t.name && other.module != "fortis.prelude" && !is_user_module(&other.module)) {
            continue;
        }
        out.push_str(&type_decl(prog, t));
        // the canonical codec for a class or enum the program encodes or decodes (6.10)
        if codec_set.contains(&t.name) {
            if let Some(code) = codec::impl_for(prog, t, &mut lower_default) {
                out.push_str(&code);
            }
        }
    }
    // ... and for each instantiation of a generic one (D-2061)
    for t in codec::codec_instances(prog, &|n| fns.contains(n)) {
        out.push_str(&codec::instance_impl(prog, &t, &mut lower_default).unwrap_or_default());
    }
    // ---- functions
    let observed: BTreeSet<String> = prog.functions.iter().filter(|f| f.observe.is_some() && fns.contains(&f.name)).map(|f| f.name.clone()).collect();
    for n in &fns {
        let f = match prog.function(n) {
            Some(f) => f,
            None => continue,
        };
        if f.closure.is_some() || f.body.is_none() {
            continue;
        }
        let rust = match names.get(n) {
            Some(r) => r.clone(),
            None => continue,
        };
        let is_cleanup = f.label.starts_with("cleanup ");
        let in_impl = rust.contains("::") && !is_cleanup;
        let frame = observed.contains(n);
        let owns_frame = frame && !f.borrows_observation();
        let mut g = FnGen::new(prog, f, &mut audit, &names);
        let body = match native_body(f) {
            Some(b) => b.to_string(),
            None => g.fn_body(f.body.as_ref().unwrap()),
        };
        // every activation counts towards its task's depth, and the 2,001st live one is the stack_exhaustion
        // defect, as on the interpreter and the VM (LR 10.8; X-1299, D-1976). The guard's drop runs after the body's
        // calls, so unbounded recursion is never a loop the optimiser made of it. An async body's count belongs to
        // the task that polls it; a weave's parts run inside the activation they wrap
        let body = if f.is_activation() {
            let enter = if cancellation::function(f) { "enter_async" } else { "enter" };
            format!("let __depth = rt::stack::{enter}();\n{body}")
        } else {
            body
        };
        errors.extend(std::mem::take(&mut g.errors));
        if is_cleanup {
            // The label is source spelling; its declaring type may have a qualified IR name (D-592).
            let t = prog.types.iter().find(|d| d.cleanup.as_deref() == Some(f.name.as_str()))
                .map(|d| d.name.as_str()).unwrap_or_else(|| f.label.trim_start_matches("cleanup "));
            let tparams = prog.type_def(t).map(|d| d.type_params.clone()).unwrap_or_default();
            let hidden = prog.type_def(t).map(|d| callable_generics(d, prog)).unwrap_or_default();
            let tbounds = prog.type_def(t).map(|d| d.bounds.clone()).unwrap_or_default();
            let lts = prog.type_def(t).map(|d| d.lifetimes.clone()).unwrap_or_default();
            let gen_list: Vec<String> = lts.iter().map(|l| format!("'{}", ident(l))).chain(tparams.iter().map(|p| generic_param(prog, &tbounds, p))).chain(hidden.iter().map(|(_, b)| b.clone())).collect();
            let gens = if gen_list.is_empty() { String::new() } else { format!("<{}>", gen_list.join(", ")) };
            let args: Vec<String> = lts.iter().map(|l| format!("'{}", ident(l))).chain(tparams.iter().map(|p| ident(p))).chain(hidden.iter().map(|(n, _)| n.clone())).collect();
            let targs = if args.is_empty() { String::new() } else { format!("<{}>", args.join(", ")) };
            let body = indent(&format!("let __cleanup_depth = rt::records::CleanupDepth::enter(); rt::testing::cleanup_body(|| {{\n{}\n}});", indent(&body, 1)), 2);
            if completed_fields(prog, t) {
                out.push_str(&format!(
                    "impl{gens} {}{targs} {{ fn __completed_cleanup(&mut self) {{ if self.__cleanup_done {{ return; }} self.__cleanup_done = true; rt::trace::announce_generic(::std::any::type_name::<Self>(), \"drop {t}\"); let self_ = self;\n{body}\n }} }}\nimpl{gens} Drop for {}{targs} {{ fn drop(&mut self) {{ self.__completed_cleanup(); }} }}\n",
                    ident(t), ident(t)));
            } else {
                out.push_str(&format!(
                    "impl{gens} Drop for {}{targs} {{\n    fn drop(&mut self) {{\n        rt::trace::announce_generic(::std::any::type_name::<Self>(), \"drop {t}\");\n        let self_ = self;\n{body}\n    }}\n}}\n\n", ident(t)));
            }
            continue;
        }
        let sig = signature(prog, f, &rust, in_impl, frame);
        // fault injection for the backend-error tests (PROG-CMP-05): `FORTIS_FAULT=lower:NAME` makes the named
        // function's Rust ill-typed, as a lowering defect would
        let body = match std::env::var("FORTIS_FAULT").ok().and_then(|v| v.strip_prefix("lower:").map(|n| n.to_string())) {
            Some(n) if f.name.ends_with(&n) || f.label == n => format!("let __fortis_fault: () = 1u8;\n{body}"),
            _ => body,
        };
        let def = if owns_frame {
            // an observed function: the body fills a frame, emitted at every exit (13)
            let schema = f.observe.clone().unwrap();
            let inner_sig = sig.replacen("fn ", "fn __observed_", 1);
            // a method's receiver is Rust's `self` in an impl, not the body's `self_` (D-1345)
            let call_args: Vec<String> = f.params.iter().map(|p| if f.locals[p.local as usize].kind == LocalKind::SelfParam && in_impl { "self".to_string() } else { ident(&f.locals[p.local as usize].name) }).chain(std::iter::once("&mut __frame".to_string())).collect();
            let outer_sig = sig.replace(", __frame: &mut rt::records::ObservationFrame", "").replace("(__frame: &mut rt::records::ObservationFrame)", "()");
            let short = rust.rsplit("::").next().unwrap_or(&rust);
            let prefix = if in_impl { "Self::" } else { "" };
            let is_async = cancellation::function(f);
            let outcome = match (is_async, f.is_try()) {
                (false, true) => "if __r.is_ok() { \"success\" } else { \"failure\" }",
                (false, false) => "\"success\"",
                // an async activation's `Err` is its cancellation (13: the outcome class)
                (true, true) => "match &__r { Ok(Ok(_)) => \"success\", Ok(Err(_)) => \"failure\", Err(_) => \"cancelled\" }",
                (true, false) => "if __r.is_ok() { \"success\" } else { \"cancelled\" }",
            };
            let wait = if is_async { ".await" } else { "" };
            let version = schema_version(prog, &schema);
            // a frame names its schema as declared (LR 13; D-2370)
            let declared = fortis_mir::metrics::declared(&schema);
            let source_name = format!("{}.{}", f.lexical_module(), f.label.strip_prefix("function ").or_else(|| f.label.strip_prefix("method ")).unwrap_or(&f.label).split('#').next().unwrap_or(""));
            format!(
                "pub {inner_sig} {{\n{}\n}}\npub {outer_sig} {{\n    let mut __frame = rt::records::ObservationFrame::new({declared:?}, {version}, {:?}, {source_name:?}, &[{}]);\n    let __r = {prefix}__observed_{short}({}){wait};\n    __frame.finish({outcome});\n    __r\n}}\n",
                indent(&body, 1),
                gen::source_name(f),
                schema_bounds(prog, &schema).iter().map(|(n, b)| format!("({n:?}, {b})")).collect::<Vec<_>>().join(", "),
                call_args.join(", "),
            )
        } else if alloc_probe() && probed(f, &sig, in_impl) {
            // the allocator probe (SP-04-async): the function's future is counted per phase (rt::probe)
            let short = rust.rsplit("::").next().unwrap_or(&rust);
            let inner_sig = sig.replacen(&format!("fn {short}"), &format!("fn __probe_{short}"), 1);
            let outer_full = sig.replacen("async fn ", "fn ", 1);
            let (outer, wh) = match outer_full.find(" where ") {
                Some(i) => (outer_full[..i].to_string(), outer_full[i..].to_string()),
                None => (outer_full.clone(), String::new()),
            };
            let (head, ret) = outer.rsplit_once(" -> ").unwrap_or((&outer, "()"));
            let call_args: Vec<String> = f.params.iter().map(|p| ident(&f.locals[p.local as usize].name)).collect();
            format!(
                "{inner_sig} {{\n{}\n}}\npub {head} -> impl std::future::Future<Output = {ret}>{wh} {{\n    rt::probe::construct({:?}, move || __probe_{short}({}))\n}}\n",
                indent(&body, 1),
                gen::source_name(f),
                call_args.join(", ")
            )
        } else {
            format!("pub {sig} {{\n{}\n}}\n", indent(&body, 1))
        };
        // where the function came from: a backend error in it maps back to its source (PROG-CMP-05)
        let def = format!("// fortis: {} line {}\n{def}", f.name, f.line);
        if in_impl {
            let t = rust.split("::").next().unwrap().to_string();
            impls.entry(t).or_default().push(def);
        } else {
            out.push_str(&def);
            out.push('\n');
        }
    }
    for (t, defs) in &impls {
        let td = prog.types.iter().find(|x| ident(&x.name) == *t);
        let hidden = td.map(|d| callable_generics(d, prog)).unwrap_or_default();
        let tparams = td.map(|d| d.type_params.clone()).unwrap_or_default();
        let tbounds = td.map(|d| d.bounds.clone()).unwrap_or_default();
        let lts = td.map(|d| d.lifetimes.clone()).unwrap_or_default();
        let gen_list: Vec<String> = lts.iter().map(|l| format!("'{}", ident(l))).chain(tparams.iter().map(|p| generic_param(prog, &tbounds, p))).chain(hidden.iter().map(|(_, b)| b.clone())).collect();
        let gens = if gen_list.is_empty() { String::new() } else { format!("<{}>", gen_list.join(", ")) };
        let args: Vec<String> = lts.iter().map(|l| format!("'{}", ident(l))).chain(tparams.iter().map(|p| ident(p))).chain(hidden.iter().map(|(n, _)| n.clone())).collect();
        let targs = if args.is_empty() { String::new() } else { format!("<{}>", args.join(", ")) };
        out.push_str(&format!("impl{gens} {t}{targs} {{\n{}\n}}\n\n", indent(&defs.join("\n"), 1)));
    }
    // ---- interfaces: traits, and each implementing type's impl delegating to its inherent method. An interface the
    // program declares is written from its declaration (D-82): its methods whether or not a type implements it, `Self`
    // as `Self`, its parameters as the trait's, the interfaces it requires as supertraits
    for t in &prog.types {
        if let TypeKind::Interface { methods } = &t.kind {
            if !tys.contains(&t.name) {
                continue;
            }
            if is_user_module(&t.module) && (!t.sigs.is_empty() || methods.is_empty()) {
                out.push_str(&declared_trait(prog, t, &tys));
                continue;
            }
            let mut items = Vec::new();
            for (m, _) in methods {
                let imp = prog.types.iter().find_map(|c| c.methods.iter().find(|(x, _)| x == m).filter(|_| c.implements.contains(&t.name)).map(|(_, f)| f.clone()));
                if let Some(f) = imp.and_then(|n| prog.function(&n)) {
                    let sig = signature_for(prog, f, m, true, false, true);
                    items.push(format!("{sig};"));
                }
            }
            if !methods.is_empty() {
                items.push(any_items(&ident(&t.name))); // DQ1: the value behind a `dyn` of this trait, as `Any`
            }
            // every generated type shows itself, so a `dynamic` value of the interface shows its value (`rt::Show`)
            out.push_str(&format!("pub trait {}: rt::Show {{\n{}\n}}\n", ident(&t.name), indent(&items.join("\n"), 1)));
            for c in prog.types.iter().filter(|c| c.implements.contains(&t.name) && tys.contains(&c.name)) {
                let mut defs = Vec::new();
                for (m, _) in methods {
                    if let Some((_, fname)) = c.methods.iter().find(|(x, _)| x == m) {
                        if let Some(f) = prog.function(fname) {
                            let sig = signature_for(prog, f, m, true, false, true);
                            let triv_self = trivial(&fortis_types::types::named(&c.name), prog);
                            let args: Vec<String> = f.params.iter().map(|p| if f.locals[p.local as usize].kind == LocalKind::SelfParam { if triv_self && p.mode == Mode::Read { "*self".to_string() } else { "self".to_string() } } else { ident(&f.locals[p.local as usize].name) }).collect();
                            defs.push(format!("{sig} {{\n    {}::{}({})\n}}", ident(&c.name), ident(m), args.join(", ")));
                        }
                    }
                }
                if !methods.is_empty() {
                    defs.push(any_defs(&ident(&t.name)));
                }
                out.push_str(&format!("impl {} for {} {{\n{}\n}}\n", ident(&t.name), ident(&c.name), indent(&defs.join("\n"), 1)));
            }
            out.push('\n');
        }
    }
    // ---- constants
    for c in &prog.consts {
        // a route group (`Routes.of`) is read by the head when the program is checked; the route table it gives is
        // `Program.http`'s, and the group has no value when the program runs (X-923)
        if types::name_of(&c.ty) == Some("Routes") && !types::user_type("Routes", prog) {
            continue;
        }
        let mut dummy = Function { name: format!("{}::const {}", c.module, c.name), label: format!("const {}", c.name), module: c.module.clone(), body_module: None, source: vec![], line: 0, params: vec![], ret: c.ty.clone(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
        dummy.ret = c.ty.clone();
        let mut g = FnGen::new(prog, &dummy, &mut audit, &names);
        let v = g.expr_as(&c.value, &c.ty);
        errors.extend(std::mem::take(&mut g.errors));
        out.push_str(&format!("pub fn {}() -> {} {{\n    {v}\n}}\n", gen::global_fn(&c.module, &c.name), rust_ty(&c.ty, prog)));
    }
    // ---- anonymous record shapes: those built in functions and in test rows
    let mut shapes: BTreeMap<String, Vec<(String, Type)>> = BTreeMap::new();
    for r in &audit.records {
        shapes.insert(record_name(r), r.clone());
    }
    // record types written in signatures and bindings
    fn records_in(t: &Type, out: &mut BTreeMap<String, Vec<(String, Type)>>) {
        match t {
            Type::Record(fs) => {
                out.insert(record_name(fs), fs.clone());
                fs.iter().for_each(|(_, x)| records_in(x, out));
            }
            Type::Named(n) => n.args.iter().for_each(|a| records_in(a, out)),
            Type::Optional(i) | Type::Loan { inner: i, .. } => records_in(i, out),
            Type::Tuple(ts) => ts.iter().for_each(|x| records_in(x, out)),
            Type::Fn { params, ret, .. } => {
                params.iter().for_each(|x| records_in(x, out));
                records_in(ret, out);
            }
            _ => {}
        }
    }
    for n in &fns {
        if let Some(f) = prog.function(n) {
            f.locals.iter().for_each(|l| records_in(&l.ty, &mut shapes));
            records_in(&f.ret, &mut shapes);
            if let Some(b) = &f.body {
                visit_block(b, &mut |e| e.owner_args.iter().for_each(|t| records_in(t, &mut shapes)));
            }
        }
    }
    for t in &prog.tests {
        for (_, rec) in &t.cases {
            if let ExprKind::Record(fs) = &rec.kind {
                let shape: Vec<(String, Type)> = fs.iter().map(|(n, v)| (n.clone(), v.ty.clone())).collect();
                shapes.insert(record_name(&shape), shape);
            }
        }
    }
    for (n, fs) in &shapes {
        // Each canonical shape has field-type arguments, including generic parameters and
        // unboxed environments. Preserve declaration order: Rust destroys fields in this order.
        let mut sorted = fs.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let ps = (0..fs.len()).map(|i| format!("__F{i}")).collect::<Vec<_>>();
        let gens = if ps.is_empty() { String::new() } else { format!("<{}>", ps.join(", ")) };
        let bounds = if ps.is_empty() { String::new() } else { format!("<{}>", ps.iter().map(|p| format!("{p}: rt::Show")).collect::<Vec<_>>().join(", ")) };
        let fields = fs.iter().map(|(f, _)| {
            let i = sorted.iter().position(|(n, _)| n == f).unwrap();
            format!("pub {}: {}", ident(f), ps[i])
        }).collect::<Vec<_>>();
        let shows = fs.iter().map(|(f, _)| format!("format!(\"'{f}': {{}}\", rt::Show::repr(&self.{}))", ident(f))).collect::<Vec<_>>();
        out.push_str(&format!("#[derive(Clone, Copy, PartialEq)]\npub struct {n}{gens} {{ {} }}\nimpl{bounds} rt::Show for {n}{gens} {{\n    fn show(&self) -> ::std::string::String {{\n        format!(\"{{{{{{}}}}}}\", vec![{}].join(\", \"))\n    }}\n}}\n", fields.join(", "), shows.join(", ")));
    }
    // ---- the route table and handlers of an `application` head (X-923)
    match http::items(prog, &names, &mut audit) {
        Ok(code) => out.push_str(&code),
        Err(es) => errors.extend(es),
    }
    // ---- entry
    out.push_str(&entry(prog, opts, &names, stack_bytes(prog, &fns, &recursive)));
    if !errors.is_empty() {
        return Err(errors);
    }
    let files = http::served(prog);
    Ok(Lowered { main_rs: out, cargo_toml: cargo_manifest(opts, &[]), files, audit })
}

/// The generated crate's Cargo.toml, which names the runtime at `opts.runtime` with `runtime_features`: `http` for a
/// program that imports `fortis.http` (X-898; the caller decides, since imports are not in the IR), and the
/// allocator probe's feature under FORTIS_ALLOC_PROBE. With neither, the runtime is named with no feature.
pub fn cargo_manifest(opts: &Options, runtime_features: &[&str]) -> String {
    let features: Vec<String> = alloc_probe().then_some("alloc-probe").into_iter().chain(runtime_features.iter().copied()).map(|f| format!("{f:?}")).collect();
    // a test build unwinds, so a false `expect` inside a closure reaches the test runner (14); a program aborts
    let panic = if opts.tests { "unwind" } else { "abort" };
    let mut cargo_toml = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nfortis-native = {{ path = \"{}\"{} }}\n\n[profile.release]\noverflow-checks = true\npanic = \"{panic}\"\ncodegen-units = 1\n\n[workspace]\n",
        opts.crate_name,
        opts.runtime,
        if features.is_empty() { String::new() } else { format!(", features = [{}]", features.join(", ")) }
    );
    cargo_toml.push_str("\n[features]\nfortis_testing = []\n");
    if opts.tests { cargo_toml.push_str("default = [\"fortis_testing\"]\n"); }
    cargo_toml
}

/// A class, enum or interface declaration with its display form and equality.
/// The type parameters a declaration's fields or payloads never mention (Rust needs a `PhantomData` for them).
pub fn unused_params(t: &TypeDef) -> Vec<String> {
    let mut used: BTreeSet<String> = BTreeSet::new();
    match &t.kind {
        // a callable field is a hidden parameter of its own (`field_slots`): the type parameters only its bound names
        // are not used by any field (D-1100)
        TypeKind::Class { fields } => fields
            .iter()
            .filter(|f| !matches!(strip(&f.ty), Type::Fn { dynamic: false, .. }) && name_of(&f.ty) != Some("Future"))
            .for_each(|f| type_params_in(&f.ty, &mut used)),
        TypeKind::Enum { variants } => variants.iter().for_each(|v| v.fields.iter().for_each(|(_, ft)| type_params_in(ft, &mut used))),
        _ => {}
    }
    t.type_params.iter().filter(|p| !used.contains(*p)).cloned().collect()
}

/// The `PhantomData` a declaration needs, if any: its type parameters no field mentions, and its lifetimes no
/// lowered field carries (a loan of a capability is a value, so a lifetime class may hold none).
pub fn phantom_ty(prog: &Program, t: &TypeDef) -> Option<String> {
    let mut parts: Vec<String> = vec![];
    let field_tys: Vec<String> = match &t.kind {
        TypeKind::Class { fields } => fields.iter().map(|f| rust_ty(&f.ty, prog)).collect(),
        TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter().map(|(_, ft)| rust_ty(ft, prog))).collect(),
        _ => vec![],
    };
    for l in &t.lifetimes {
        let lt = format!("'{}", ident(l));
        if !field_tys.iter().any(|f| f.contains(&lt)) {
            parts.push(format!("&{lt} ()"));
        }
    }
    parts.extend(unused_params(t).iter().map(|p| ident(p)));
    if parts.is_empty() {
        None
    } else {
        Some(format!("std::marker::PhantomData<({},)>", parts.join(", ")))
    }
}

/// The locals an expression reads (a guard's, to know which bindings it needs before an arm's prelude runs; D-3).
pub(crate) fn locals_read(e: &Expr, out: &mut Vec<LocalId>) {
    visit_expr(e, &mut |x: &Expr| {
        if let ExprKind::Place(p, _) = &x.kind {
            if !out.contains(&p.local) {
                out.push(p.local);
            }
        }
    });
}

/// Whether a method is Displayable's `display(self, into: editable Builder) Void` (LR 11.1; D-83).
pub fn displayable_impl(f: &Function) -> bool {
    !f.has("async")
        && !f.is_try()
        && f.params.len() == 2
        && f.params[0].mode == Mode::Read
        && f.params[1].mode == Mode::Editable
        && name_of(&f.locals[f.params[1].local as usize].ty) == Some("Builder")
        && matches!(strip(&f.ret), Type::Named(n) if n.name == "Void")
}

/// The `Show` body of a type whose `display` is hand-written (Displayable, LR 11.1): interpolation writes what that
/// method appends to a fresh Builder (D-83).
const SHOW_BY_DISPLAY: &str = "let mut __into = rt::text::Builder::create();\n        self.display(&mut __into);\n        __into.finish()";

/// A heap collection or pointer is the indirection boundary: a `List[Tree]` is `Vec<Tree>`, which has a size, so a
/// field of that type is not boxed again. `Outcome[T]` is not here: it lowers to `Result<T, Failure>`, which stores
/// `T` inline, so a recursive field of that type is boxed (D-55).
const HEAP_BOUNDARY: &[&str] = &["List", "ListView", "Map", "OrderedMap", "Set", "Array", "FixedList", "FixedMap", "Shared", "Weak", "Mutex"];

/// `t` with each type parameter in `map` replaced (a generic wrapper's fields mention the parameter, not the argument).
pub(crate) fn subst_type(t: &Type, map: &[(String, Type)]) -> Type {
    match t {
        Type::TypeParam(p) => map.iter().find(|(n, _)| n == p).map(|(_, ty)| ty.clone()).unwrap_or_else(|| t.clone()),
        Type::Named(n) => Type::Named(NamedT { deferred: n.deferred.clone(), failures: n.failures.clone(), name: n.name.clone(), args: n.args.iter().map(|a| subst_type(a, map)).collect(), package: n.package.clone(), origin: n.origin.clone() }),
        Type::Refined { base, lo, hi, kind } => Type::Refined {
            base: NamedT { deferred: base.deferred.clone(), failures: base.failures.clone(), name: base.name.clone(), args: base.args.iter().map(|a| subst_type(a, map)).collect(), package: base.package.clone(), origin: base.origin.clone() },
            lo: *lo,
            hi: *hi,
            kind: kind.clone(),
        },
        Type::Optional(i) => Type::Optional(Box::new(subst_type(i, map))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| subst_type(x, map)).collect()),
        Type::Record(fs) => Type::Record(fs.iter().map(|(n, x)| (n.clone(), subst_type(x, map))).collect()),
        Type::Loan { inner, mode, origin } => Type::Loan { inner: Box::new(subst_type(inner, map)), mode: mode.clone(), origin: origin.clone() },
        Type::Fn { deferred, failures, capture_origins, param_modes, params, ret, kind, modifiers, origin, dynamic, identity } => Type::Fn { deferred: deferred.clone(), failures: failures.clone(),
            capture_origins: capture_origins.clone(),
            param_modes: param_modes.clone(),
            params: params.iter().map(|p| subst_type(p, map)).collect(),
            ret: Box::new(subst_type(ret, map)),
            kind: kind.clone(),
            modifiers: modifiers.clone(),
            origin: origin.clone(),
            dynamic: *dynamic,
            identity: identity.clone(),
        },
        Type::Dynamic(n) => Type::Dynamic(NamedT { deferred: n.deferred.clone(), failures: n.failures.clone(), name: n.name.clone(), args: n.args.iter().map(|a| subst_type(a, map)).collect(), package: n.package.clone(), origin: n.origin.clone() }),
        Type::Unknown(_) => t.clone(),
    }
}

/// Whether `t` reaches `target` by value: through optionals, tuples, records, classes, enums and newtypes (a
/// newtype's Rust form is its representation's, types.rs `rust_ty`), not through a heap collection. A generic
/// wrapper contributes its fields with the wrapper's type arguments substituted, so `Hold[Tree]` reaches `Tree`
/// through `value: T`. The same wrapper at two instantiations (`Hold[Hold[Tree]]`) is two steps, not one cycle:
/// `seen` records the instantiated type, not the declaration's name (D-55).
pub fn reaches_type(prog: &Program, t: &Type, target: &str, seen: &mut Vec<String>) -> bool {
    match strip(t) {
        Type::Optional(i) => reaches_type(prog, i, target, seen),
        Type::Tuple(ts) => ts.iter().any(|x| reaches_type(prog, x, target, seen)),
        Type::Record(fs) => fs.iter().any(|(_, x)| reaches_type(prog, x, target, seen)),
        Type::Named(_) | Type::Refined { .. } => {
            let n = match name_of(t) {
                Some(n) => n.to_string(),
                None => return false,
            };
            if n == target {
                return true;
            }
            // `Outcome[Tree]` is `Result<Tree, Failure>`: the success value is inline, so it reaches `Tree` (D-55)
            if n == "Outcome" {
                return args_of(t).iter().any(|a| reaches_type(prog, a, target, seen));
            }
            // `List[Tree]` does not reach `Tree`: the collection is the box (D-55)
            if HEAP_BOUNDARY.contains(&n.as_str()) {
                return false;
            }
            // the instantiated type, so `Hold[Hold[Tree]]` is not the same step as the `Hold[Tree]` it contains
            let key = strip(t).show();
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
            // clone the nested types out of the definition before recursing: the walk borrows `prog` again.
            // substitute the use's type arguments so a field `value: T` is seen as the argument.
            let nested: Vec<Type> = match prog.type_def(&n) {
                Some(d) => {
                    let map: Vec<(String, Type)> = d.type_params.iter().cloned().zip(args_of(t)).collect();
                    match &d.kind {
                        TypeKind::Class { fields } => fields.iter().map(|f| subst_type(&f.ty, &map)).collect(),
                        TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter().map(|(_, ft)| subst_type(ft, &map))).collect(),
                        TypeKind::Newtype { repr } => vec![subst_type(repr, &map)],
                        _ => vec![],
                    }
                }
                None => vec![],
            };
            let hit = nested.iter().any(|ft| reaches_type(prog, ft, target, seen));
            seen.pop();
            hit
        }
        _ => false,
    }
}

/// Cleanup classes whose fields need an owned runtime consumer use takeable slots.
/// Ordinary classes and cleanup-only resources keep their existing representation.
pub fn completed_fields(prog: &Program, name: &str) -> bool {
    fn needs(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
        if ty.is_loan() { return false; }
        match fortis_types::types::strip(ty) {
            Type::Optional(t) => needs(prog, t, seen),
            Type::Tuple(ts) => ts.iter().any(|t| needs(prog, t, seen)),
            Type::Record(fs) => fs.iter().any(|(_, t)| needs(prog, t, seen)),
            // a closure owns its captures, which may hold a failure: the consumer walks it (12.5; D-1841)
            Type::TypeParam(_) | Type::Fn { .. } => true,
            Type::Named(n) => {
                if matches!(n.name.as_str(), "Outcome" | "Failure" | "Future" | "Task") { return true; }
                if n.args.iter().any(|t| needs(prog, t, seen)) { return true; }
                if seen.contains(&n.name) { return false; }
                let Some(d) = prog.type_def(&n.name) else { return false };
                if d.implements.iter().any(|i| i == "Abandonable") { return true; }
                seen.push(n.name.clone());
                let result = match &d.kind {
                    TypeKind::Class { fields } => fields.iter().any(|f| needs(prog, &f.ty, seen)),
                    TypeKind::Enum { variants } => variants.iter().any(|v| v.fields.iter().any(|(_, t)| needs(prog, t, seen))),
                    TypeKind::Newtype { repr } => needs(prog, repr, seen),
                    _ => false,
                };
                seen.pop();
                result
            }
            _ => false,
        }
    }
    prog.type_def(name).is_some_and(|d| d.cleanup.is_some() && match &d.kind {
        TypeKind::Class { fields } => fields.iter().any(|f| needs(prog, &f.ty, &mut vec![name.into()])),
        _ => false,
    })
}

/// Whether a value of type `t` owns a `cleanup` (7.9): its own class declares one, or an owned field, enum
/// payload, newtype representation or owning container does. A generic class's fields are read with its type
/// arguments in place (`Holder[Resource]`'s `v: T` is a `Resource`; D-949). A loan does not own the borrowed value.
/// A cycle does not own a second copy. Used to drop the local with its block, before an outer `defer` (D-181).
pub fn owns_cleanup(prog: &Program, t: &Type, seen: &mut Vec<String>) -> bool {
    owns_cleanup_in(prog, t, seen, false)
}

/// Whether a value of type `t` may own a `cleanup`: it owns one (`owns_cleanup`), or a type parameter, a `dynamic`
/// value or a closure (which owns its captures) in it, at any depth of fields, payloads and containers, may
/// (`Holder[T]` in a generic function, a `List[fn(Int) Int]`).
/// Such a local is destroyed explicitly, in its block's reverse initialisation order, as the interpreter destroys
/// it (7.9; D-771, D-949).
pub fn may_own_cleanup(prog: &Program, t: &Type) -> bool {
    owns_cleanup_in(prog, t, &mut Vec::new(), true)
}

fn owns_cleanup_in(prog: &Program, t: &Type, seen: &mut Vec<String>, opaque: bool) -> bool {
    if matches!(t, Type::Loan { .. }) {
        return false;
    }
    let owns_cleanup = |prog: &Program, t: &Type, seen: &mut Vec<String>| owns_cleanup_in(prog, t, seen, opaque);
    // a tuple or record part whose type is a loan may still be a value of the aggregate's own, held as a `MaybeOwned`
    // (a `??` whose fallback was taken, 7.9; D-366): the aggregate is destroyed explicitly, in its turn, so that the
    // value it may own goes in reverse initialisation order with the block's other locals (D-370)
    let part = |x: &Type| match x {
        Type::Loan { inner, .. } => (**inner).clone(),
        other => other.clone(),
    };
    match strip(t) {
        Type::TypeParam(_) | Type::Dynamic(_) | Type::Fn { .. } => opaque,
        Type::Optional(i) => owns_cleanup(prog, i, seen),
        Type::Tuple(ts) => ts.iter().any(|x| owns_cleanup(prog, &part(x), seen)),
        Type::Record(fs) => fs.iter().any(|(_, x)| owns_cleanup(prog, &part(x), seen)),
        Type::Named(_) | Type::Refined { .. } => {
            let n = match name_of(t) {
                Some(n) => n.to_string(),
                None => return false,
            };
            // an owning container destroys the values at its owned type arguments (7.9); its name is not a user type
            // on the cycle. The library's owning containers are one list, shared with fortis-types' `has_drop` and the
            // interpreter (D-1905, D-2000); `Deque` and `SortedSet` are read through their fields below, and `Weak`,
            // `MutexGuard` and `ListCursor` own nothing.
            if let Some(owned) = fortis_types::decls::owned_arguments(&n) {
                let args = args_of(t);
                return owned.iter().filter_map(|i| args.get(*i)).any(|a| owns_cleanup(prog, a, seen));
            }
            // the same generic type with other arguments is another instantiation (`Holder[Holder[Resource]]`
            // reaches `Holder[Resource]`); one seen already, or a nesting too deep to be finite, owns no second copy
            let key = format!("{n}{:?}", args_of(t));
            if seen.iter().any(|s| s == &key) || seen.len() > 32 {
                return false;
            }
            let Some(d) = prog.type_def(&n) else { return false };
            if d.cleanup.is_some() {
                return true;
            }
            let map: Vec<(String, Type)> = d.type_params.iter().cloned().zip(args_of(t).iter().cloned()).collect();
            seen.push(key);
            let nested: Vec<Type> = match &d.kind {
                TypeKind::Class { fields } => fields.iter().map(|f| subst_type(&f.ty, &map)).collect(),
                TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter().map(|(_, ft)| subst_type(ft, &map))).collect(),
                TypeKind::Newtype { repr } => vec![subst_type(repr, &map)],
                _ => vec![],
            };
            let hit = nested.iter().any(|ft| owns_cleanup(prog, ft, seen));
            seen.pop();
            hit
        }
        _ => false,
    }
}

/// A type parameter named in a local's annotation (`let inner: T? = move value`) reaches the IR as the named type
/// `T`, while the function's parameters carry it as a type parameter. Give such a local, at any optional depth, the
/// type parameter itself, so it is a generic value: destroyed explicitly and announced by its class (7.9; D-888).
fn annotated_type_params(prog: &mut Program) {
    fn collect(t: &Type, out: &mut BTreeSet<String>) {
        match t {
            Type::TypeParam(n) => {
                out.insert(n.clone());
            }
            Type::Named(n) | Type::Dynamic(n) => n.args.iter().for_each(|a| collect(a, out)),
            Type::Optional(i) | Type::Loan { inner: i, .. } => collect(i, out),
            Type::Tuple(ts) => ts.iter().for_each(|x| collect(x, out)),
            Type::Record(fs) => fs.iter().for_each(|(_, x)| collect(x, out)),
            Type::Fn { params, ret, .. } => {
                params.iter().for_each(|x| collect(x, out));
                collect(ret, out);
            }
            Type::Refined { .. } | Type::Unknown(_) => {}
        }
    }
    fn bottom(t: &mut Type) -> &mut Type {
        match t {
            Type::Optional(i) => bottom(i),
            t => t,
        }
    }
    let defined: BTreeSet<String> = prog.types.iter().map(|d| d.name.clone()).collect();
    for func in &mut prog.functions {
        let mut params = BTreeSet::new();
        for l in &func.locals {
            collect(&l.ty, &mut params);
        }
        collect(&func.ret, &mut params);
        if params.is_empty() {
            continue;
        }
        for l in &mut func.locals {
            let b = bottom(&mut l.ty);
            if let Type::Named(n) = b {
                if n.args.is_empty() && n.package.is_empty() && n.origin.is_empty() && params.contains(&n.name) && !defined.contains(&n.name) {
                    *b = Type::TypeParam(n.name.clone());
                }
            }
            // a type parameter written inside an annotation (`let h: Holder[T]`, `Slot[T]`, `List[T]`) is the
            // function's own too: the local is then destroyed explicitly in its turn, as the inferred form is (7.9;
            // D-984)
            inner_params(&mut l.ty, &params, &defined);
        }
    }
}

/// Resolve each bare name of a type parameter inside a type's arguments, at any depth (D-984).
fn inner_params(t: &mut Type, params: &BTreeSet<String>, defined: &BTreeSet<String>) {
    let is_param = |t: &Type| matches!(t, Type::Named(n) if n.args.is_empty() && n.package.is_empty() && n.origin.is_empty() && params.contains(&n.name) && !defined.contains(&n.name));
    let mut fix = |a: &mut Type| {
        if is_param(a) {
            if let Type::Named(n) = a {
                *a = Type::TypeParam(n.name.clone());
            }
        } else {
            inner_params(a, params, defined);
        }
    };
    match t {
        Type::Named(n) | Type::Dynamic(n) => n.args.iter_mut().for_each(&mut fix),
        Type::Optional(i) | Type::Loan { inner: i, .. } => fix(i),
        Type::Tuple(ts) => ts.iter_mut().for_each(&mut fix),
        Type::Record(fs) => fs.iter_mut().for_each(|(_, x)| fix(x)),
        Type::Fn { params: ps, ret, .. } => {
            ps.iter_mut().for_each(&mut fix);
            fix(ret);
        }
        Type::TypeParam(_) | Type::Refined { .. } | Type::Unknown(_) => {}
    }
}

/// A value whose type is a type parameter or a `dynamic` interface, or an optional of one: the instantiation, or the
/// class behind the interface, may own a `cleanup`, so a local or parameter holding it is destroyed explicitly in its
/// block's reverse initialisation order, and the value's own class announces the drop at run time (D-771, D-862,
/// D-959). A container or class that holds a type parameter is destroyed explicitly too (`may_own_cleanup`).
/// A loan of one owns nothing, at any optional layer, and keeps its existing representation.
pub fn generic_value(t: &Type) -> bool {
    match t {
        Type::TypeParam(_) | Type::Dynamic(_) => true,
        Type::Optional(inner) => generic_value(inner),
        _ => false,
    }
}

/// The local's represented class declares `cleanup`. Newtypes are erased at run time, so their representation
/// supplies the trace name. Fields and containers remain indirect owners, with no second drop event (7.9).
pub fn cleanup_name<'p>(prog: &'p Program, t: &Type) -> Option<&'p str> {
    let mut ty = t;
    let mut seen = Vec::new();
    loop {
        let d = prog.type_def(name_of(ty)?)?;
        if seen.contains(&d.name.as_str()) {
            return None;
        }
        seen.push(d.name.as_str());
        if d.cleanup.is_some() {
            return Some(d.name.as_str());
        }
        match &d.kind {
            TypeKind::Newtype { repr } => ty = repr,
            _ => return None,
        }
    }
}

pub fn declares_cleanup(prog: &Program, t: &Type) -> bool {
    cleanup_name(prog, t).is_some()
}

/// A class that contains itself by value (through optionals, tuples and other classes, not through a heap
/// collection): Rust needs a box to give it a size. Such a class lowers to a boxed newtype that dereferences to its
/// fields (`pub struct Node(pub Box<Node_>)`), so field reads and writes are unchanged and only construction wraps.
pub fn recursive_class(prog: &Program, name: &str) -> bool {
    match prog.type_def(name) {
        Some(d) if d.type_params.is_empty() && d.lifetimes.is_empty() => match &d.kind {
            TypeKind::Class { fields } => fields.iter().any(|f| reaches_type(prog, &f.ty, name, &mut vec![name.to_string()])),
            _ => false,
        },
        _ => false,
    }
}

/// An enum that contains itself by value (through optionals, tuples, records, classes, newtypes and other
/// enums, including a generic enum and a generic wrapper): Rust needs a box to give it a size (D-55). Every
/// variant field that reaches the enum lowers as `Box<T>`: construction wraps, a name binding dereferences in
/// the arm's prelude, and a nested pattern selects through a guard fragment over the dereferenced box and
/// extracts its bindings in the prelude (Rust patterns do not look inside a box). A generic class is not boxed
/// this way: its newtype form does not carry the class's type arguments.
pub fn recursive_enum(prog: &Program, name: &str) -> bool {
    match prog.type_def(name).map(|d| &d.kind) {
        Some(TypeKind::Enum { variants }) => variants.iter().any(|v| v.fields.iter().any(|(_, ft)| reaches_type(prog, ft, name, &mut vec![name.to_string()]))),
        _ => false,
    }
}

/// Whether a variant field of the enum `name` lowers as `Box<T>` (see `recursive_enum`).
pub fn boxes_field(prog: &Program, name: &str, ft: &Type) -> bool {
    recursive_enum(prog, name) && reaches_type(prog, ft, name, &mut vec![name.to_string()])
}

/// The structural `Show` of a field or payload of type `ty`, read as `place`, when the type holds a function: a
/// closure has no `Show` of its own, so a function shows as `<fn>`, as a native function pointer does; an optional
/// one as `null` when absent, and a list of them element by element. A class or enum that holds a function is not
/// Displayable (LR 3.6), so only a `Show` that must build reaches this text: an enclosing class's or enum's, or a
/// `dynamic` box's (D-994, D-995, D-1047). None for a type that holds no function.
fn shown_functions(ty: &Type, place: &str) -> Option<String> {
    fn holds(t: &Type) -> bool {
        match strip(t) {
            Type::Fn { .. } => true,
            Type::Optional(i) => holds(i),
            Type::Tuple(ts) => ts.iter().any(holds),
            Type::Record(fs) => fs.iter().any(|(_, x)| holds(x)),
            Type::Named(n) => n.args.iter().any(holds),
            _ => false,
        }
    }
    let is_fn = |t: &Type| matches!(strip(t), Type::Fn { .. });
    match strip(ty) {
        t if is_fn(t) => Some("\"<fn>\"".into()),
        Type::Optional(i) if is_fn(i) => Some(format!("(if {place}.is_some() {{ \"<fn>\" }} else {{ \"null\" }})")),
        Type::Named(n) if n.name == "List" && n.args.len() == 1 && is_fn(&n.args[0]) => {
            Some(format!("format!(\"[{{}}]\", {place}.iter().map(|_| \"<fn>\").collect::<Vec<_>>().join(\", \"))"))
        }
        t if holds(t) => Some("\"<fn>\"".into()),
        _ => None,
    }
}

fn type_decl(prog: &Program, t: &TypeDef) -> String {
    let lts: Vec<String> = t.lifetimes.iter().map(|l| format!("'{}", ident(l))).collect();
    let _phantom = unused_params(t);
    let hidden = callable_generics(t, prog);
    let tps: Vec<String> = t.type_params.iter().map(|p| ident(p)).chain(hidden.iter().map(|(n, _)| n.clone())).collect();
    let all: Vec<String> = lts.iter().cloned().chain(tps.iter().cloned()).collect();
    let gens = if all.is_empty() { String::new() } else { format!("<{}>", all.join(", ")) };
    let bounded: Vec<String> = lts.iter().cloned().chain(t.type_params.iter().map(|p| generic_param(prog, &t.bounds, p))).chain(hidden.iter().map(|(_, b)| b.clone())).collect();
    let gens_b = if bounded.is_empty() { String::new() } else { format!("<{}>", bounded.join(", ")) };
    // Structural `Show` only displays: `T: rt::Show`. A recursive enum is not `Clone`, and a generic wrapper around
    // it still has to show (D-55). A hand-written `display` lives on the inherent impl, which keeps `BOUND`, so that
    // `Show` uses the same bounds or it cannot call the method.
    // A hidden callable parameter keeps its `Fn` bound, as the declaration does, and shows nothing of itself: its field
    // shows as `<fn>` (D-994, D-995). Beside one, the declaration bounds the type parameters, and so does the impl.
    let show_bounded: Vec<String> = if hidden.is_empty() {
        lts.iter().cloned().chain(tps.iter().map(|p| format!("{p}: rt::Show"))).collect()
    } else {
        let with_show = |p: &String| if p.contains(':') { format!("{p} + rt::Show") } else { format!("{p}: rt::Show") };
        lts.iter().cloned().chain(t.type_params.iter().map(|p| with_show(&generic_param(prog, &t.bounds, p)))).chain(hidden.iter().map(|(_, b)| b.clone())).collect()
    };
    let show_gens = if show_bounded.is_empty() { String::new() } else { format!("<{}>", show_bounded.join(", ")) };
    // a hand-written `display` that implements Displayable (its contract's signature), not any method of that name
    let has_display = t.methods.iter().any(|(m, f)| m == "display" && prog.function(f).map_or(false, displayable_impl));
    let show_impl_gens = if has_display { &gens_b } else { &show_gens };
    let has_equals = t.methods.iter().any(|(m, _)| m == "equals");
    // a hand-written `compare` (`Comparable`) orders the type: `<` and a generic body's comparisons call it (D-82)
    let compare_fn = t.methods.iter().find(|(m, _)| m == "compare").and_then(|(_, f)| prog.function(f));
    let ordered_by = |eq: bool| -> String {
        let f = match compare_fn {
            Some(f) if eq => f,
            _ => return String::new(),
        };
        let ord = rust_ty(&f.ret, prog);
        let triv = trivial(&fortis_types::types::named(&t.name), prog);
        let (a, b) = if triv { ("*self", "*o") } else { ("self", "o") };
        let (less, equal, greater) = (ident("Less"), ident("Equal"), ident("Greater"));
        format!(
            "impl{gens_b} ::std::cmp::PartialOrd for {}{gens} {{\n    fn partial_cmp(&self, o: &Self) -> Option<::std::cmp::Ordering> {{\n        #[cfg(feature = \"fortis_testing\")] let _unstepped = rt::testing::Unstepped::of::<Self>();\n        Some(match {}::compare({a}, {b}) {{ {ord}::{less} => ::std::cmp::Ordering::Less, {ord}::{equal} => ::std::cmp::Ordering::Equal, {ord}::{greater} => ::std::cmp::Ordering::Greater }})\n    }}\n}}\n",
            ident(&t.name),
            ident(&t.name)
        )
    };
    // Core declarations such as time.Instant have built-in Hashable without a written derive (D-593).
    let derives_hash = t.derives.iter().any(|x| x == "Hashable") || (!is_user_module(&t.module) && fortis_types::decls::builtin_implements(&t.name, "Hashable"));
    // a field that holds a closure, directly or in a class (`field_slots`), is no more `Clone` than the closure
    let loans = |ty: &Type| matches!(ty, Type::Loan { .. }) || matches!(strip(ty), Type::Fn { .. }) || holds_callable(ty, prog);
    let mut declaration = match &t.kind {
        TypeKind::Class { fields } => {
            // `Clone` wherever `copy` may be asked for, at the declaration's arguments too (6.11; X-1381)
            let copyable = (t.copyable || t.copyable_at_arguments) && !fields.iter().any(|f| loans(&f.ty) || holds_server(prog, &f.ty, &mut vec![t.name.clone()]));
            // Recursive key wrappers need the same field-wise Clone derive as generic keys (D-594).
            let generic_clone = (!t.type_params.is_empty() || recursive_class(prog, &t.name)) && fields.iter().all(|f| clone_capable(prog, &f.ty, &mut vec![t.name.clone()]));
            let mut derives = vec![];
            if copyable || t.trivial || generic_clone {
                derives.push("Clone");
            }
            if t.trivial && !fields.iter().any(|f| loans(&f.ty)) {
                derives.push("Copy");
            }
            let eq = !has_equals && fields.iter().all(|f| has_eq(prog, &f.ty, &mut Vec::new()));
            if eq {
                derives.push("PartialEq");
            }
            // a derived `Comparable` orders the class by its fields in declaration order (X-516; D-54.1): Rust's
            // derive matches, when every field orders and no hand-written `compare` lowers instead (`ordered_by`)
            let der_cmp = t.derives.iter().any(|x| x == "Comparable");
            if der_cmp && compare_fn.is_none() && fields.iter().all(|f| has_ord(prog, &f.ty, &mut Vec::new())) {
                derives.push("PartialOrd");
            }
            // a derived `Hashable` that writes neither `equals` nor `hash` hashes by its fields; `Eq` marks the
            // derived equality total, so the type is a `Map` key or `Set` element (X-516)
            let has_hash_fn = t.methods.iter().any(|(m, _)| m == "hash");
            let hashable = derives_hash || t.implements.iter().any(|x| x == "Hashable");
            let derived_hash = derives_hash && !has_equals && !has_hash_fn && eq && fields.iter().all(|f| has_hash(prog, &f.ty, &mut Vec::new()));
            if derived_hash {
                derives.push("Eq");
                derives.push("Hash");
            }
            // a callable field is its hidden parameter; a field of a class that holds closures passes it the holder's
            // own parameters for them (`field_slots`, D-988)
            let mut next = 0;
            let mut fs: Vec<String> = fields.iter().zip(field_slots(t, prog)).map(|(f, (_, slots))| {
                let hidden: Vec<String> = (next..next + slots.len()).map(|i| format!("__Callable{i}")).collect();
                next += slots.len();
                let ty = if slots.is_empty() {
                    rust_ty(&f.ty, prog)
                } else if matches!(strip(&f.ty), Type::Fn { .. }) {
                    hidden[0].clone()
                } else {
                    slotted_ty(&f.ty, &hidden, prog)
                };
                let ty = if completed_fields(prog, &t.name) { format!("rt::task::CompletedField<{ty}>") } else { ty };
                format!("pub {}: {ty}", ident(&f.name))
            }).collect();
            if completed_fields(prog, &t.name) { fs.push("pub __cleanup_done: bool".into()); }
            if let Some(pt) = phantom_ty(prog, t) {
                fs.push(format!("pub __phantom: {pt}"));
            }
            let show = if t.name == "PasswordHash" && t.module == "fortis.security" {
                format!("self.{}.clone()", ident("value"))
            } else if has_display {
                SHOW_BY_DISPLAY.to_string()
            } else if fields.is_empty() {
                format!("{:?}.to_string()", format!("{}()", shown_name(&t.name)))
            } else {
                // a field that holds a function shows it as `<fn>` (`shown_functions`; D-994, D-995, D-1047)
                let parts: Vec<String> = fields.iter().map(|f| {
                    let shown = shown_functions(&f.ty, &format!("self.{}", ident(&f.name))).unwrap_or_else(|| format!("rt::Show::show(&self.{})", ident(&f.name)));
                    format!("format!(\"{}: {{}}\", {shown})", f.name)
                }).collect();
                format!("format!(\"{}({{}})\", vec![{}].join(\", \"))", shown_name(&t.name), parts.join(", "))
            };
            let mut s = String::new();
            if recursive_class(prog, &t.name) {
                // the boxed newtype of a class that contains itself (see `recursive_class`)
                let n = ident(&t.name);
                let d = if derives.is_empty() { String::new() } else { format!("#[derive({})]\n", derives.iter().filter(|x| **x != "Copy").cloned().collect::<Vec<_>>().join(", ")) };
                s.push_str(&format!("{d}pub struct {n}_ {{\n{}\n}}\n", indent(&fs.join(",\n"), 1)));
                s.push_str(&format!("{d}pub struct {n}(pub Box<{n}_>);\n"));
                s.push_str(&format!("impl std::ops::Deref for {n} {{\n    type Target = {n}_;\n    fn deref(&self) -> &{n}_ {{\n        &self.0\n    }}\n}}\n"));
                s.push_str(&format!("impl std::ops::DerefMut for {n} {{\n    fn deref_mut(&mut self) -> &mut {n}_ {{\n        &mut self.0\n    }}\n}}\n"));
            } else {
                if !derives.is_empty() {
                    s.push_str(&format!("#[derive({})]\n", derives.join(", ")));
                }
                let declaration_generics = if hidden.is_empty() { &gens } else { &gens_b };
                s.push_str(&format!("pub struct {}{declaration_generics} {{\n{}\n}}\n", ident(&t.name), indent(&fs.join(",\n"), 1)));
            }
            s.push_str(&format!("impl{show_impl_gens} rt::Show for {}{gens} {{\n    fn show(&self) -> ::std::string::String {{\n        {show}\n    }}\n}}\n", ident(&t.name)));
            if has_equals {
                if let Some((_, f)) = t.methods.iter().find(|(m, _)| m == "equals") {
                    let _ = f;
                    // a trivial class's methods take it by value
                    let (a, b) = if t.trivial && !fields.iter().any(|f| loans(&f.ty)) { ("*self", "*o") } else { ("self", "o") };
                    s.push_str(&format!("impl{gens_b} ::std::cmp::PartialEq for {}{gens} {{\n    fn eq(&self, o: &Self) -> bool {{\n        #[cfg(feature = \"fortis_testing\")] let _unstepped = rt::testing::Unstepped::of::<Self>();\n        {}::equals({a}, {b})\n    }}\n}}\n", ident(&t.name), ident(&t.name)));
                }
            }
            s.push_str(&ordered_by(has_equals || eq));
            // a class that is `Hashable` and writes its own `equals` or `hash`: every value hashes alike (`Hasher`
            // has no members in Language 1.0, so a hand-written `hash` writes nothing) and the containers decide by
            // `equals` (X-516; D-84). `Eq` needs the `PartialEq` the hand-written `equals` or the derivation gives.
            if hashable && !derived_hash && (has_equals || has_hash_fn) && (has_equals || eq) {
                s.push_str(&format!("impl{gens_b} ::std::hash::Hash for {}{gens} {{\n    fn hash<__H: ::std::hash::Hasher>(&self, _state: &mut __H) {{}}\n}}\n", ident(&t.name)));
                s.push_str(&format!("impl{gens_b} Eq for {}{gens} {{}}\n", ident(&t.name)));
            }
            s.push('\n');
            s
        }
        TypeKind::Enum { variants } => {
            let mut vs: Vec<String> = variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        ident(&v.name)
                    } else {
                        // a field of a recursive enum that reaches it is boxed (see `boxes_field`)
                        format!("{} {{ {} }}", ident(&v.name), v.fields.iter().map(|(n, ft)| { let rt = rust_ty(ft, prog); if boxes_field(prog, &t.name, ft) { format!("{}: Box<{rt}>", ident(n)) } else { format!("{}: {rt}", ident(n)) } }).collect::<Vec<_>>().join(", "))
                    }
                })
                .collect();
            if let Some(pt) = phantom_ty(prog, t) {
                vs.push(format!("#[doc(hidden)]\n__Phantom({pt}, std::convert::Infallible)"));
            }
            // a hand-written `display` is the enum's display form (D-83)
            let arms_override: Option<String> = if has_display { Some(SHOW_BY_DISPLAY.to_string()) } else { None };
            // inside `impl<T> Show for Chain<T>`, `Chain::End` is missing its type arguments (E0107). `Self` names them.
            let vp = if t.type_params.is_empty() { ident(&t.name) } else { "Self".to_string() };
            let mut arms: Vec<String> = variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        format!("{vp}::{} => {:?}.to_string(),", ident(&v.name), v.name)
                    } else {
                        let binds: Vec<String> = v.fields.iter().map(|(n, _)| ident(n)).collect();
                        let parts: Vec<String> = v.fields.iter().map(|(n, ft)| {
                            let arg = if boxes_field(prog, &t.name, ft) { format!("&**{}", ident(n)) } else { ident(n) };
                            let shown = shown_functions(ft, &arg).unwrap_or_else(|| format!("rt::Show::show({arg})"));
                            format!("format!(\"{n}: {{}}\", {shown})")
                        }).collect();
                        format!("{vp}::{} {{ {} }} => format!(\"{}({{}})\", vec![{}].join(\", \")),", ident(&v.name), binds.join(", "), v.name, parts.join(", "))
                    }
                })
                .collect();
            if phantom_ty(prog, t).is_some() {
                arms.push(format!("{vp}::__Phantom(..) => unreachable!()",));
            }
            let triv = trivial(&fortis_types::types::named(&t.name), prog) && phantom_ty(prog, t).is_none();
            let payload_free = variants.iter().all(|v| v.fields.is_empty());
            // a derived `Comparable` orders the enum by variant order, then its payload's fields (X-516; D-54.1):
            // Rust's derive matches, when every payload orders and no hand-written `compare` lowers instead. A
            // payload-free enum always orders by its variant order.
            let der_cmp = t.derives.iter().any(|x| x == "Comparable");
            let der_ord = der_cmp && compare_fn.is_none() && variants.iter().all(|v| v.fields.iter().all(|(_, ft)| has_ord(prog, ft, &mut vec![t.name.clone()])));
            let ord = if compare_fn.is_none() && (payload_free || der_ord) { ", PartialOrd" } else { "" };
            // `PartialEq` only when every payload has it (a payload of a class that cannot derive it, a Shared, a
            // dynamic value), as for classes; a hand-written `equals` is the type's equality instead (D-82)
            let eq = !has_equals && variants.iter().all(|v| v.fields.iter().all(|(_, ft)| has_eq(prog, ft, &mut vec![t.name.clone()])));
            // a derived `Hashable` that writes neither `equals` nor `hash` hashes by its payload (X-516)
            let has_hash_fn = t.methods.iter().any(|(m, _)| m == "hash");
            let hashable = derives_hash || t.implements.iter().any(|x| x == "Hashable");
            let derived_hash = derives_hash && !has_equals && !has_hash_fn && eq && variants.iter().all(|v| v.fields.iter().all(|(_, ft)| has_hash(prog, ft, &mut vec![t.name.clone()])));
            let eh = if derived_hash { ", Eq, Hash" } else { "" };
            let pe = format!("{}{}{}", if eq { ", PartialEq" } else { "" }, if eq || has_equals { ord } else { "" }, eh);
            let generic_clone = !t.type_params.is_empty() && variants.iter().all(|v| v.fields.iter().all(|(_, ft)| clone_capable(prog, ft, &mut vec![t.name.clone()])));
            let copyable = (t.copyable || t.copyable_at_arguments) && !variants.iter().any(|v| v.fields.iter().any(|(_, ft)| holds_server(prog, ft, &mut vec![t.name.clone()])));
            let derives = if triv { format!("Clone, Copy{pe}") } else if copyable || generic_clone { format!("Clone{pe}") } else { pe.trim_start_matches(", ").to_string() };
            let derive_attr = if derives.is_empty() { String::new() } else { format!("#[derive({derives})]\n") };
            // a hand-written `equals` is the enum's equality (D-82)
            let equality = if has_equals {
                let triv = trivial(&fortis_types::types::named(&t.name), prog);
                let (a, b) = if triv { ("*self", "*o") } else { ("self", "o") };
                format!("impl{gens_b} ::std::cmp::PartialEq for {}{gens} {{\n    fn eq(&self, o: &Self) -> bool {{\n        #[cfg(feature = \"fortis_testing\")] let _unstepped = rt::testing::Unstepped::of::<Self>();\n        {}::equals({a}, {b})\n    }}\n}}\n", ident(&t.name), ident(&t.name))
            } else {
                String::new()
            };
            // an enum that is `Hashable` and writes its own `equals` or `hash` hashes nothing, so equal values hash
            // alike and the containers decide by `equals` (X-516; D-84)
            let hash_impl = if hashable && !derived_hash && (has_equals || has_hash_fn) && (has_equals || eq) {
                format!("impl{gens_b} ::std::hash::Hash for {}{gens} {{\n    fn hash<__H: ::std::hash::Hasher>(&self, _state: &mut __H) {{}}\n}}\nimpl{gens_b} Eq for {}{gens} {{}}\n", ident(&t.name), ident(&t.name))
            } else {
                String::new()
            };
            let body = match &arms_override {
                Some(b) => b.clone(),
                None => format!("match self {{\n{}\n        }}", indent(&arms.join("\n"), 3)),
            };
            format!(
                "{derive_attr}pub enum {}{gens} {{\n{}\n}}\nimpl{show_impl_gens} rt::Show for {}{gens} {{\n    fn show(&self) -> ::std::string::String {{\n        {body}\n    }}\n}}\n{equality}{hash_impl}{}\n",
                ident(&t.name),
                indent(&vs.join(",\n"), 1),
                ident(&t.name),
                ordered_by(has_equals || eq)
            )
        }
        _ => String::new(),
    };
    // Connection is a nominal marker. A user-declared implementation has no SQLite handle;
    // retain the checked program and fail its operations explicitly at the runtime boundary.
    if matches!(t.kind, TypeKind::Class { .. } | TypeKind::Enum { .. })
        && t.implements.iter().flat_map(|i| iface_closure(prog, i)).any(|i| is_core_iface(prog, &i, "Connection")) {
        declaration.push_str(&format!("impl{gens_b} rt::data::Connection for {}{gens} {{}}\n", ident(&t.name)));
    }
    declaration
}

/// `main`: the program's entry, or its test runner.
/// Whether the allocator probe build is requested (`FORTIS_ALLOC_PROBE=1`, SP-04-async).
fn alloc_probe() -> bool {
    std::env::var_os("FORTIS_ALLOC_PROBE").map_or(false, |v| v == "1")
}

/// A function the probe wraps: a free `noalloc` async function whose parameters are all owned (the wrapper's
/// future then borrows nothing).
fn probed(f: &Function, sig: &str, in_impl: bool) -> bool {
    let params = sig.split_once('(').and_then(|(_, rest)| rest.rsplit_once(") ->")).map_or("", |(p, _)| p);
    // a lambda is lowered as a closure at its use, not as a function the probe could wrap
    f.closure.is_none() && f.has("noalloc") && f.has("async") && !in_impl && f.observe.is_none() && !params.contains('&') && !params.contains("impl ")
}

/// The stack the program's thread gets (LR 10.8; X-1299, D-1976), sized at build time: `CALL_DEPTH` activations of
/// the largest frame a function that can recur builds (one in a cycle of the call graph, a closure, an async
/// function or a weave's part), and every other function's frame once, since it appears at most once in a chain of
/// calls; with room for the runtime's own code. A frame is judged from its body's size: a release build's frame was
/// measured at about 15 bytes a node (8.6 KiB for a body of a hundred strings), so `NODE_BYTES` has room to spare,
/// and twice that covers what the optimiser inlines into it. No activation gets less than `ACTIVATION_ROOM`.
pub fn stack_bytes(prog: &Program, fns: &BTreeSet<String>, recursive: &BTreeSet<String>) -> usize {
    const RESERVE: usize = 16 << 20;
    const ACTIVATION_ROOM: usize = 256 << 10;
    const NODE_BYTES: usize = 64;
    let mut once = 0usize;
    let mut room = ACTIVATION_ROOM;
    for f in prog.functions.iter().filter(|f| f.body.is_some() && (fns.contains(&f.name) || f.closure.is_some())) {
        let frame = NODE_BYTES.saturating_mul(f.size());
        if recursive.contains(&f.name) || f.closure.is_some() || f.has("async") || !f.is_activation() {
            room = room.max(frame.saturating_mul(2));
        } else {
            once = once.saturating_add(frame);
        }
    }
    fortis_mir::depth::CALL_DEPTH.saturating_mul(room).saturating_add(once).saturating_add(RESERVE)
}

fn entry(prog: &Program, opts: &Options, names: &HashMap<String, String>, stack: usize) -> String {
    if opts.tests {
        let mut cases = Vec::new();
        for (ti, t) in prog.tests.iter().enumerate() {
            let rust = match names.get(&t.function) {
                Some(r) => r.clone(),
                None => continue,
            };
            let f = prog.function(&t.function).unwrap();
            let run = |call: String| format!("::std::boxed::Box::new(move || match {call} {{ Ok(()) => rt::CaseResult::Pass, Err(TestFailure::Expect(ev)) => rt::CaseResult::Fail(ev), Err(TestFailure::Failure(f)) => rt::CaseResult::Fail(format!(\"actual=failure {{}} expected=success\", f.code)) }})");
            if t.kind == "property" {
                let domains = t.domain.get("fields").unwrap().as_arr().unwrap();
                let args = f.params.iter().zip(domains).map(|(p, d)| {
                    let local = &f.locals[p.local as usize];
                    property_value(&local.ty, &d.as_arr().unwrap()[1], &format!("__input.get({:?}).unwrap()", local.name), prog)
                }).collect::<Vec<_>>().join(", ");
                let call = format!("{rust}({args})");
                cases.push(format!("__cases.push(rt::testing::Test::Property({:?}.into(), rt::testing::Json::parse({:?}).unwrap(), Box::new(move |__input| match {call} {{ Ok(()) => rt::CaseResult::Pass, Err(TestFailure::Expect(ev)) => rt::CaseResult::Fail(ev), Err(TestFailure::Failure(f)) => rt::CaseResult::Fail(format!(\"actual=failure {{}} expected=success\", f.code)) }})));", t.title, t.domain.to_line()));
            } else if !t.capabilities.is_empty() {
                let kinds = t.capabilities.iter().map(|(_, kind)| format!("{kind:?}")).collect::<Vec<_>>().join(", ");
                let supplied = t.capabilities.iter().map(|(_, kind)| format!("__caps.{}()", if kind == "FileSystem" { "file_system" } else { capability_field(kind) })).collect::<Vec<_>>().join(", ");
                let case = |name: &str, row: &str| {
                    let args = if row.is_empty() { supplied.clone() } else { format!("{supplied}, {row}") };
                    let runner = run(format!("{rust}({args})")).replacen("move ||", "move |__caps|", 1);
                    format!("__cases.push(rt::testing::Test::Capabilities({:?}.into(), {name:?}.into(), vec![{kinds}], {runner}));", t.title)
                };
                if t.cases.is_empty() { cases.push(case("", "")); }
                else {
                    for (ci, (cname, rec)) in t.cases.iter().enumerate() {
                        let mut audit = Audit::default();
                        let dummy = Function { name: format!("main::test case {ti}.{ci}"), label: "test case".into(), module: "main".into(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
                        let mut g = FnGen::new(prog, &dummy, &mut audit, names);
                        let value = g.expr(rec, gen::Want::Value);
                        cases.push(format!("{{ let __row = {value}; {} }}", case(cname, "__row")));
                    }
                }
            } else if t.cases.is_empty() {
                cases.push(format!("__cases.push(rt::testing::Test::Example({:?}.to_string(), String::new(), {}));", t.title, run(format!("{rust}()"))));
            } else {
                for (ci, (cname, rec)) in t.cases.iter().enumerate() {
                    let mut audit = Audit::default();
                    let dummy = Function { name: format!("main::test case {ti}.{ci}"), label: "test case".into(), module: "main".into(), body_module: None, source: vec![], line: 0, params: vec![], ret: fortis_types::types::void(), modifiers: vec![], locals: vec![], body: None, effects: Effects::default(), observe: None, closure: None, bounds: vec![] };
                    let mut g = FnGen::new(prog, &dummy, &mut audit, names);
                    let v = g.expr(rec, gen::Want::Value);
                    cases.push(format!("{{ let __row = {v}; __cases.push(rt::testing::Test::Example({:?}.to_string(), {:?}.to_string(), {})); }}", t.title, cname, run(format!("{rust}(__row)"))));
                }
            }
        }
        for (title, why) in &prog.unbuilt_tests {
            cases.push(format!("__cases.push(rt::testing::Test::Example({title:?}.to_string(), String::new(), ::std::boxed::Box::new(|| rt::CaseResult::Unbuilt({why:?}.to_string()))));"));
        }
        let head = format!("{}{}", decl_files_prelude(opts), observed_table(prog));
        return format!(
            "fn main() {{\n    rt::stack::run({stack}, || {{\n{}    let mut __cases: Vec<rt::testing::Test> = Vec::new();\n{}\n    std::process::exit(rt::testing::run({:?}, __cases));\n    }});\n}}\n",
            head,
            indent(&cases.join("\n"), 1),
            opts.file
        );
    }
    let main = match prog.entry.as_ref().and_then(|e| prog.function(e)) {
        Some(m) => m,
        None => return "fn main() {}\n".into(),
    };
    // each parameter of the entry `main` is supplied by its type (4.6, X-345): the command-line arguments for
    // `List[String]`, and for a capability type that capability, all created once, before `main` runs (11.6)
    let kinds: Vec<String> = main.params.iter().map(|p| name_of(&main.locals[p.local as usize].ty).unwrap_or("").to_string()).collect();
    let caps = if kinds.iter().any(|k| k != "List") { "let __caps = rt::host::capabilities(); " } else { "" };
    let passed: Vec<String> = kinds.iter().map(|k| if k == "List" { "&__args".to_string() } else { format!("__caps.{}", capability_field(k)) }).collect();
    let call = format!("{{ {caps}fortis_main({}) }}", passed.join(", "));
    // an async main is the main task's future, run by the controlled scheduler (main is never cancelled)
    let call = if cancellation::function(main) { format!("rt::task::block_on({call}).unwrap_or_else(|_| rt::dynamic(\"the main task was cancelled\"))") } else { call };
    let body = if main.is_try() { format!("{call}") } else { format!("{{ {call}; Ok(()) }}") };
    // the allocator probe also drops one never-polled future of each probed function whose parameters have
    // defaults (the drop-before-completion phase, as for a task cancelled before it starts)
    let mut early = String::new();
    if alloc_probe() {
        for f in &prog.functions {
            let Some(rust) = names.get(&f.name) else { continue };
            if rust.contains("::") {
                continue;
            }
            let sig = signature(prog, f, rust, false, false);
            let scalar = f.params.iter().all(|p| matches!(param_ty(&f.locals[p.local as usize].ty, p.mode, prog).as_str(), "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "bool" | "f64" | "f32"));
            if probed(f, &sig, false) && scalar {
                let args = vec!["Default::default()"; f.params.len()].join(", ");
                early.push_str(&format!("    drop({rust}({args}));\n"));
            }
        }
    }
    let observed = format!("{}{}", decl_files_prelude(opts), observed_table(prog));
    format!(
        "fn main() {{\n    rt::stack::run({stack}, || {{\n{observed}{early}    let __args: ::std::vec::Vec<::std::string::String> = std::env::args().skip(1).collect();\n    let code = rt::run_main({:?}, || {body});\n    std::process::exit(code);\n    }});\n}}\n",
        opts.file
    )
}

/// Decode the checked wire domain into native values. Empty recursive alternatives are unreachable.
fn property_value(t: &Type, d: &fortis_diag::Json, value: &str, prog: &Program) -> String {
    use fortis_diag::Json;
    if d.get("kind").and_then(Json::as_str) == Some("empty") { return "rt::dynamic(\"uninhabited property input\")".into(); }
    let get = |key: &str| format!("({value}).get({key:?}).unwrap()");
    let field_domain = |key: &str, name: &str| -> &Json { &d.get(key).unwrap().as_arr().unwrap().iter().find(|p| p.as_arr().unwrap()[0].as_str() == Some(name)).unwrap().as_arr().unwrap()[1] };
    match t {
        Type::Optional(inner) => return format!("if *({value}) == rt::testing::Json::Null {{ None }} else {{ Some({}) }}", property_value(inner, d.get("item").unwrap(), value, prog)),
        Type::Tuple(ts) => return format!("({})", ts.iter().enumerate().map(|(i,t)| property_value(t, &d.get("items").unwrap().as_arr().unwrap()[i], &format!("&{}.as_arr().unwrap()[{i}]", get("tuple")), prog)).collect::<Vec<_>>().join(", ") + if ts.len() == 1 {","} else {""}),
        Type::Record(fs) => return format!("{} {{ {} }}", types::record_name(fs), fs.iter().map(|(n,t)| format!("{}: {}", ident(n), property_value(t, field_domain("fields", n), &get(n), prog))).collect::<Vec<_>>().join(", ")),
        _ => {}
    }
    let n = match t {Type::Named(n) | Type::Refined {base: n, ..} => n, _ => return "rt::dynamic(\"unsupported property input\")".into()};
    let number = format!("rt::testing::integer({value}).unwrap()");
    if fortis_types::types::int_bounds(t).is_some() { return format!("{number} as {}", rust_ty(t, prog)); }
    if n.package.is_empty() {
        match n.name.as_str() {
            "Bool" => return format!("({value}).as_bool().unwrap()"), "Void" => return "()".into(),
            "Float" | "Float32" => return format!("{}.as_str().unwrap().parse::<{}>().unwrap()", get("float"), rust_ty(t, prog)),
            "Decimal" => return format!("rt::Decimal::from_int({number}).unwrap()"),
            "Duration" => return format!("rt::Duration({number} as i64)"), "Timestamp" => return format!("rt::Timestamp({number} as i64)"),
            "Scalar" => return format!("char::from_u32({number} as u32).unwrap()"),
            "String" => return format!("({value}).as_str().unwrap().to_string()"),
            "Bytes" => return format!("{{ let h = {}.as_str().unwrap(); (0..h.len()/2).map(|i| u8::from_str_radix(&h[2*i..2*i+2],16).unwrap()).collect::<Vec<_>>() }}", get("bytes")),
            "List" | "Array" | "Set" => {
                let each = property_value(&n.args[0], d.get("item").unwrap(), "__v", prog);
                if n.name == "Set" { return format!("{{ let mut s = rt::OrderedSet::new(); for __v in ({value}).as_arr().unwrap() {{ s.add({each}); }} s }}"); }
                return format!("({value}).as_arr().unwrap().iter().map(|__v| {each}).collect::<Vec<_>>()");
            }
            "Map" | "OrderedMap" => {
                let k = property_value(&n.args[0], d.get("key").unwrap(), "&__pair.as_arr().unwrap()[0]", prog);
                let v = property_value(&n.args[1], d.get("value").unwrap(), "&__pair.as_arr().unwrap()[1]", prog);
                // an `OrderedMap` is built by `set` in generation order, so it is in key order (X-1174)
                let map = if n.name == "OrderedMap" { "rt::SortedMap" } else { "rt::OrderedMap" };
                return format!("{{ let mut m = {map}::new(); for __pair in ({value}).as_arr().unwrap() {{ m.set({k}, {v}); }} m }}");
            }
            _ => {}
        }
    }
    let Some(def) = prog.type_def(&n.name) else { return "rt::dynamic(\"unsupported property representation\")".into(); };
    let sub: Vec<_> = def.type_params.iter().cloned().zip(n.args.iter().cloned()).collect();
    match &def.kind {
        TypeKind::Newtype {repr} => property_value(&subst_type(repr, &sub), d.get("value").unwrap(), value, prog),
        TypeKind::Class {fields} => {
            let mut values = fields.iter().map(|f| format!("{}: {}", ident(&f.name), property_value(&subst_type(&f.ty, &sub), field_domain("fields", &f.name), &get(&f.name), prog))).collect::<Vec<_>>();
            if phantom_ty(prog, def).is_some() { values.push("__phantom: std::marker::PhantomData".into()); }
            if recursive_class(prog, &n.name) { format!("{}(Box::new({}_ {{ {} }}))", ident(&n.name), ident(&n.name), values.join(", ")) }
            else { format!("{} {{ {} }}", ident(&n.name), values.join(", ")) }
        }
        TypeKind::Enum {variants} => {
            let arms = variants.iter().map(|v| {
                let dom = field_domain("variants", &v.name);
                if dom.get("kind").and_then(Json::as_str) == Some("empty") || !fortis_runtime_domain_inhabited(dom) { return format!("{:?} => rt::dynamic(\"uninhabited property variant\")", v.name); }
                let fs = dom.get("fields").unwrap().as_arr().unwrap();
                let args = v.fields.iter().map(|(name, ty)| {
                    let dt = &fs.iter().find(|p| p.as_arr().unwrap()[0].as_str() == Some(name)).unwrap().as_arr().unwrap()[1];
                    let x = property_value(&subst_type(ty, &sub), dt, &format!("{}.get({name:?}).unwrap()", get("fields")), prog);
                    format!("{}: {}", ident(name), if boxes_field(prog, &n.name, ty) {format!("Box::new({x})")} else {x})
                }).collect::<Vec<_>>();
                format!("{:?} => {}::{}{}", v.name, ident(&n.name), ident(&v.name), if args.is_empty() {String::new()} else {format!(" {{ {} }}", args.join(", "))})
            }).collect::<Vec<_>>();
            format!("match {}.as_str().unwrap() {{ {}, _ => rt::dynamic(\"invalid property variant\") }}", get("variant"), arms.join(", "))
        }
        _ => "rt::dynamic(\"unsupported property representation\")".into(),
    }
}
fn fortis_runtime_domain_inhabited(d: &fortis_diag::Json) -> bool { fortis_types::testing::inhabited(d) }

/// A generic type's field can be cloned once the type's parameters can (`Clone` is in every parameter's fixed
/// bound): a generic class or enum then derives `Clone`, which Rust bounds on its parameters, so it can instantiate a
/// generic function (D-82). Loans, closures, `dynamic` values and the runtime's handles cannot.
fn clone_capable(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    if matches!(ty, Type::Loan { .. }) || matches!(strip(ty), Type::Fn { .. } | Type::Dynamic(_)) {
        return false;
    }
    match strip(ty) {
        Type::TypeParam(_) => true,
        Type::Optional(inner) => clone_capable(prog, inner, seen),
        Type::Tuple(ts) => ts.iter().all(|x| clone_capable(prog, x, seen)),
        Type::Record(fs) => fs.iter().all(|(_, x)| clone_capable(prog, x, seen)),
        t => {
            let n = name_of(t).unwrap_or("");
            if seen.iter().any(|x| x == n) {
                return true;
            }
            if holds_server(prog, t, &mut Vec::new()) {
                return false;
            }
            let args_ok = args_of(t).iter().all(|a| clone_capable(prog, a, seen));
            // the core types whose native forms are `Clone` (the runtime's handles, `Shared` among them, are not)
            const CLONE_CORE: &[&str] = &[
                "Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte", "Bool", "Float", "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView",
                "Scalar", "Bytes", "BytesView", "Void", "Never", "List", "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "VariantMap",
            ];
            if CLONE_CORE.contains(&n) {
                return args_ok;
            }
            match prog.type_def(n) {
                // a library class (`Deque`, `SortedSet`) as a program's: copyable at its arguments, which must be (X-1381)
                Some(d) if !is_user_module(&d.module) => (d.copyable || d.copyable_at_arguments || d.trivial) && args_ok,
                Some(d) if d.copyable || d.copyable_at_arguments || d.trivial => args_ok,
                Some(d) if !d.type_params.is_empty() => {
                    seen.push(n.to_string());
                    let ok = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().all(|f| clone_capable(prog, &f.ty, seen)),
                        TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| clone_capable(prog, ft, seen))),
                        _ => false,
                    };
                    seen.pop();
                    ok && args_ok
                }
                Some(_) => false,
                None => false,
            }
        }
    }
}

/// Whether a value of the type holds a `RunningServer`, at any depth. The kit declares that class with no field, so it
/// counts as copyable, and the host's running server is one that no copy can be made of: what holds it derives no
/// `Clone` (D-2347).
fn holds_server(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    match strip(ty) {
        Type::Optional(inner) => holds_server(prog, inner, seen),
        Type::Tuple(ts) => ts.iter().any(|x| holds_server(prog, x, seen)),
        Type::Record(fs) => fs.iter().any(|(_, x)| holds_server(prog, x, seen)),
        t => {
            let n = name_of(t).unwrap_or("");
            if n == "RunningServer" && !types::user_type(n, prog) {
                return true;
            }
            if args_of(t).iter().any(|a| holds_server(prog, a, seen)) {
                return true;
            }
            if seen.iter().any(|x| x == n) {
                return false;
            }
            seen.push(n.to_string());
            match prog.type_def(n).map(|d| &d.kind) {
                Some(TypeKind::Class { fields }) => fields.iter().any(|f| holds_server(prog, &f.ty, seen)),
                Some(TypeKind::Enum { variants }) => variants.iter().any(|v| v.fields.iter().any(|(_, ft)| holds_server(prog, ft, seen))),
                _ => false,
            }
        }
    }
}

/// The runtime's types with no equality: shared, task and text-building state, every authority and what one opens (no
/// source program compares them). A class or an enum that holds one derives none (D-2347). A type that the program
/// declares under one of these names is its own.
const UNEQUAL: &[&str] = &[
    "Shared", "Weak", "Mutex", "Failure", "Builder", "Task", "Future", "AtomicInt", "AtomicBool", "Capabilities", "Console", "Clock", "Random", "Network", "Process",
    "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem", "File", "RunningServer", "Tls", "TestIssuer", "Queue", "TaskContext",
];

/// The owner and the field of an associated function (a method without `self`) of a class whose field takes a hidden
/// callable parameter (a closure or a future of a concrete type, `field_slots`), or None (D-2650).
fn slotted_static(prog: &Program, g: &Function) -> Option<(String, String)> {
    let m = g.label.strip_prefix("method ")?;
    if g.params.iter().any(|p| g.locals[p.local as usize].kind == LocalKind::SelfParam) {
        return None;
    }
    let owner = method_owner(prog, g, m.split('.').next()?);
    let d = prog.type_def(&owner).filter(|d| matches!(d.kind, TypeKind::Class { .. }) && is_user_module(&d.module))?;
    let field = field_slots(d, prog).into_iter().find(|(_, slots)| !slots.is_empty())?.0;
    Some((owner, field))
}

/// The runtime's collections with no `Hash` (`OrderedMap`, `OrderedSet`, `SortedMap`, `FixedMap`), by their Fortis
/// names (D-1654).
const UNHASHED: &[&str] = &["Map", "Set", "OrderedMap", "FixedMap"];

/// The map or set a key of type `t` hashes, through optionals, tuples, records, the standard lists, and the fields,
/// payloads and representation of a program type that hashes by its parts (D-1654): native code has no hash for it,
/// where the checkers call every map and set `Hashable`. A type that writes its own `hash` or `equals` hashes nothing.
fn hashed_map(t: &Type, prog: &Program, seen: &mut Vec<String>) -> Option<Type> {
    match strip(t) {
        Type::Optional(i) => hashed_map(i, prog, seen),
        Type::Tuple(ts) => ts.iter().find_map(|x| hashed_map(x, prog, seen)),
        Type::Record(fs) => fs.iter().find_map(|(_, x)| hashed_map(x, prog, seen)),
        s => {
            let n = name_of(s)?;
            if !types::user_type(n, prog) {
                if UNHASHED.contains(&n) {
                    return Some(s.clone());
                }
                return args_of(s).iter().find_map(|a| hashed_map(a, prog, seen));
            }
            let d = prog.type_def(n)?;
            if seen.iter().any(|x| x == n) || d.methods.iter().any(|(m, _)| m == "hash" || m == "equals") {
                return None;
            }
            seen.push(n.to_string());
            let subst: BTreeMap<String, Type> = d.type_params.iter().cloned().zip(args_of(s)).collect();
            let found = match &d.kind {
                TypeKind::Class { fields } => fields.iter().find_map(|f| hashed_map(&subst_tparams(&f.ty, &subst), prog, seen)),
                TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter()).find_map(|(_, ft)| hashed_map(&subst_tparams(ft, &subst), prog, seen)),
                TypeKind::Newtype { repr } => hashed_map(repr, prog, seen),
                _ => None,
            };
            seen.pop();
            found
        }
    }
}

/// A map or a set whose key or member hashes a map or a set (D-1654), anywhere in `t`: in its arguments, its parts, and
/// the fields, payloads and representation of the program types it names. Returns the keyed type and the map hashed.
fn keyed_by_map(t: &Type, prog: &Program, seen: &mut Vec<String>) -> Option<(Type, Type)> {
    let s = strip(t);
    match s {
        Type::Optional(i) => return keyed_by_map(i, prog, seen),
        Type::Tuple(ts) => return ts.iter().find_map(|x| keyed_by_map(x, prog, seen)),
        Type::Record(fs) => return fs.iter().find_map(|(_, x)| keyed_by_map(x, prog, seen)),
        Type::Fn { params, ret, .. } => return params.iter().chain(std::iter::once(&**ret)).find_map(|x| keyed_by_map(x, prog, seen)),
        _ => {}
    }
    let n = name_of(s)?;
    let args = args_of(s);
    if !types::user_type(n, prog) {
        if matches!(n, "Map" | "Set") {
            if let Some(m) = args.first().and_then(|k| hashed_map(k, prog, &mut Vec::new())) {
                return Some((s.clone(), m));
            }
        }
        return args.iter().find_map(|a| keyed_by_map(a, prog, seen));
    }
    if seen.iter().any(|x| x == n) {
        return None;
    }
    if let Some(found) = args.iter().find_map(|a| keyed_by_map(a, prog, seen)) {
        return Some(found);
    }
    let d = prog.type_def(n)?;
    seen.push(n.to_string());
    let found = match &d.kind {
        TypeKind::Class { fields } => fields.iter().find_map(|f| keyed_by_map(&f.ty, prog, seen)),
        TypeKind::Enum { variants } => variants.iter().flat_map(|v| v.fields.iter()).find_map(|(_, ft)| keyed_by_map(ft, prog, seen)),
        TypeKind::Newtype { repr } => keyed_by_map(repr, prog, seen),
        _ => None,
    };
    seen.pop();
    found
}

/// Whether a value of `ty` has `PartialEq` in the generated crate: a class derives it only when every field has it,
/// so the decision follows field types into other classes (a class holding a class that cannot derive it cannot
/// either); a class with its own `equals` implements it by hand.
fn has_eq(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    if matches!(ty, Type::Loan { .. }) || matches!(strip(ty), Type::Fn { .. } | Type::Dynamic(_)) {
        return false;
    }
    match strip(ty) {
        Type::Optional(inner) => has_eq(prog, inner, seen),
        // a record or a tuple is lowered generic over its field types, and its derived `PartialEq` holds only when
        // every field has one: a field holding a class that cannot derive it leaves the record without (D-931)
        Type::Record(fs) => fs.iter().all(|(_, x)| has_eq(prog, x, seen)),
        Type::Tuple(ts) => ts.iter().all(|x| has_eq(prog, x, seen)),
        t => {
            let n = name_of(t).unwrap_or("");
            if UNEQUAL.contains(&n) && !types::user_type(n, prog) {
                return false;
            }
            if seen.iter().any(|x| x == n) {
                return true;
            }
            let args_ok = args_of(t).iter().all(|a| has_eq(prog, a, seen));
            match prog.type_def(n) {
                Some(d) => match &d.kind {
                    TypeKind::Class { fields } if !d.methods.iter().any(|(m, _)| m == "equals") => {
                        seen.push(n.to_string());
                        let ok = fields.iter().all(|f| has_eq(prog, &f.ty, seen));
                        seen.pop();
                        ok && args_ok
                    }
                    _ => args_ok,
                },
                None => args_ok,
            }
        }
    }
}

/// Whether a type's native form is `PartialOrd`, so a class or enum that derives `Comparable` can derive it too and
/// order by declaration order (X-516; D-54.1): a core `Comparable` type, or a program type that is `Comparable`.
fn has_ord(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    if matches!(ty, Type::Loan { .. }) || matches!(strip(ty), Type::Fn { .. } | Type::Dynamic(_)) {
        return false;
    }
    match strip(ty) {
        Type::Optional(_) => false,
        t => {
            let n = name_of(t).unwrap_or("");
            if seen.iter().any(|x| x == n) {
                return true;
            }
            let args_ok = args_of(t).iter().all(|a| has_ord(prog, a, seen));
            if fortis_types::decls::builtin_implements(n, "Comparable") {
                return args_ok;
            }
            match prog.type_def(n) {
                Some(d) => {
                    let cmp = d.derives.iter().any(|x| x == "Comparable") || d.implements.iter().any(|x| x == "Comparable") || d.methods.iter().any(|(m, _)| m == "compare");
                    if !cmp {
                        return false;
                    }
                    seen.push(n.to_string());
                    let ok = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().all(|f| has_ord(prog, &f.ty, seen)),
                        TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| has_ord(prog, ft, seen))),
                        _ => false,
                    };
                    seen.pop();
                    ok && args_ok
                }
                None => false,
            }
        }
    }
}

/// Whether a type's native form is `Hash`, so a class or enum that derives `Hashable` can derive it too (X-516). A
/// type that writes its own `hash` hashes nothing, so it is `Hash` whatever its fields are.
fn has_hash(prog: &Program, ty: &Type, seen: &mut Vec<String>) -> bool {
    if matches!(ty, Type::Loan { .. }) || matches!(strip(ty), Type::Fn { .. } | Type::Dynamic(_)) {
        return false;
    }
    match strip(ty) {
        // Rust derive supplies conditional Eq/Hash bounds on the class or enum parameter (D-594).
        Type::TypeParam(_) => true,
        Type::Optional(inner) => has_hash(prog, inner, seen),
        t => {
            let n = name_of(t).unwrap_or("");
            if UNEQUAL.contains(&n) && !types::user_type(n, prog) {
                return false;
            }
            // the runtime's maps and sets have no `Hash`, though the checkers call them `Hashable` (D-1654): a class
            // that holds one derives no `Hash`, and a key that holds one is refused by name (`known_refusals`)
            if UNHASHED.contains(&n) && !types::user_type(n, prog) {
                return false;
            }
            if seen.iter().any(|x| x == n) {
                return true;
            }
            let args_ok = args_of(t).iter().all(|a| has_hash(prog, a, seen));
            if fortis_types::decls::builtin_implements(n, "Hashable") {
                return args_ok;
            }
            match prog.type_def(n) {
                Some(d) => {
                    let hand = d.methods.iter().any(|(m, _)| m == "hash" || m == "equals");
                    let hashable = hand || d.derives.iter().any(|x| x == "Hashable") || d.implements.iter().any(|x| x == "Hashable");
                    if !hashable {
                        return false;
                    }
                    if hand {
                        return args_ok;               // a hand-written hash writes nothing: its fields need not hash
                    }
                    seen.push(n.to_string());
                    let ok = match &d.kind {
                        TypeKind::Class { fields } => fields.iter().all(|f| has_hash(prog, &f.ty, seen)),
                        TypeKind::Enum { variants } => variants.iter().all(|v| v.fields.iter().all(|(_, ft)| has_hash(prog, ft, seen))),
                        _ => false,
                    };
                    seen.pop();
                    ok && args_ok
                }
                None => false,
            }
        }
    }
}
fn capability_field(ty: &str) -> &'static str {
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

#[cfg(test)]
mod closure_tests;

mod web;
// the mail kit's intrinsics (Platform 4.7; X-1419)
mod mail;
/// `fortis.security.issuers` and `fortis.security.testing` natively (X-1417).
mod security;
