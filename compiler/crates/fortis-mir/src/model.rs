//! The typed IR (Programme 5.2, "Typed CFG IR"; PROG-ARC-01, PROG-CMP-02).
//!
//! A program is a set of functions over resolved, typed, explicit expressions and statements. Control flow stays
//! structured (blocks, `if`, `loop`, `match`) so that a backend can emit idiomatic Rust and the VM can interpret it
//! directly; `crate::cfg` derives the control-flow graph, with its cleanup edges, that the validator's dataflow
//! checks run on. Every name is resolved: a local is a `LocalId`, a callee is a qualified function name, an
//! intrinsic or a dispatch through an interface. Every operand says how it uses its place (read, move, copy, alias
//! or editable loan), every argument carries its call mode, every coercion is explicit (`Present`, `Success`), and
//! outcome propagation, observation, reports and cleanup are statements or expressions of their own.

use fortis_types::types::Type;

pub type LocalId = u32;

/// An executable source point, retained through defaults, ownership lowering and linking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePoint {
    pub module: std::sync::Arc<str>,
    pub line: u32,
    pub column: u32,
}


/// A whole program: the user's modules and every library module they reach.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub types: Vec<TypeDef>,
    pub functions: Vec<Function>,
    pub consts: Vec<ConstDef>,
    /// the qualified name of `main`, when the program has one
    pub entry: Option<String>,
    pub tests: Vec<TestDef>,
    /// tests the builder could not lower (a construct outside what the IR builds yet), each with its title and
    /// the reason; runners report them as `unbuilt`, never as passed or failed
    pub unbuilt_tests: Vec<(String, String)>,
    /// `implement` blocks not yet folded into their target's type: a block in one module for a class of another
    /// waits here until the program is assembled (`fold_impls`)
    pub impls: Vec<ImplDef>,
    /// the observation schemas the program's `application` head lists in `metrics:`, which `record` counts (X-930)
    pub metrics: Vec<String>,
    /// the route table of the program's `application` head, which the VM and native code serve (v0.3 R5; X-923); in a
    /// program whose modules declare several, the first's
    pub http: Option<HttpApp>,
    /// the route tables of the other applications, each declared by another module of the package, in the order the
    /// program is assembled: each started application serves its own (D-2401)
    pub http_others: Vec<HttpApp>,
    /// a module's own endpoints, each built where it is declared, for a head in another module of the package to
    /// route to: assembling the program puts each in the route table in place of the head's reference (D-1056)
    pub http_endpoints: Vec<HttpRoute>,
    /// a module's own jobs, likewise, for a head in another module of the package to list (X-1410)
    pub http_jobs: Vec<HttpJob>,
    /// by a module's name, the source line of each line of the text it was built from, for a module that a kit
    /// elaborated (an `application` head, the Dependency injection kit; fortis-di `origins`): what `source_line` reads
    pub origins: std::collections::BTreeMap<String, Vec<u32>>,
}

/// What the host serves for an `application` head (Platform 2.3, 4.1; v0.3 R2, R5, R10; X-923): its routes, read from
/// the head's `routes:` by declaration and from each endpoint's application of the HTTP kit's aspects, and its
/// readiness checks. The interpreter reads the same from the tree (interpreter/http_host.py); the dispatcher
/// (fortis-runtime's `dispatch`) takes the routes as they are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpApp {
    pub name: String,
    pub routes: Vec<HttpRoute>,
    /// the head's `readiness:` checks: each the qualified function, and whether it is a method of the state's type
    pub readiness: Vec<(String, bool)>,
    /// the folder the head's `files:` names (Platform 4.2; X-1366)
    pub files: Option<HttpFiles>,
    /// the head's `jobs:`, in the order listed: each job and schedule the host runs (Platform 5.5; v1.1, X-1410). Empty
    /// for a head without `jobs:`, whose host runs no job and whose `/metrics` has no job family.
    pub jobs: Vec<HttpJob>,
}

/// A job or a schedule the head's `jobs:` lists (Platform 5.5; v1.1, X-1410): a function or a method of the state's type
/// carrying `fortis.jobs`' `@job` or `@schedule`, with its aspect's values read as constants. Both checkers have checked it
/// (E-JOB-001, E-JOB-002, E-APP-005), so a runner takes every value as it is.
///
/// What the runner does with it (the host's part, Platform 5.5):
/// - A `job` runs when a `Queue[T]` enqueues its payload: `Queue.enqueue` writes the payload's canonical JSON wire text
///   into this job's queue at once, and the run decodes it into `payload`'s type on the program's thread, so no loan
///   crosses into a run. At most `queue` runs wait (queued, or waiting to retry); past it `enqueue` fails `job.full`.
///   At most `concurrency` runs of the job run at once, started in the order they were enqueued.
/// - A `schedule` runs at each occurrence of `every_ns` (the instants that are whole multiples of it after the Unix
///   epoch, UTC) or of `cron` (five fields, UTC; `fortis_runtime::cron` parses it and gives the next occurrence). The
///   first occurrence is the first after the server starts; one that falls due while the previous is in progress is
///   skipped (a `job` record with `outcome: skipped`), and a host behind by several runs the latest. Its
///   concurrency is 1 and it has no queue (`queue` is 0).
/// - A run that fails with attempts left (the n-th of `attempts`) runs again with the same payload after
///   `min(backoff_ns × 2^(n − 1), max_backoff_ns)`; every failure counts, `job.timeout` at `timeout_ns` included; a
///   defect is never retried.
/// - The run's arguments are its `params` in order (after `self`, the state, when `on_state`): the decoded payload, a
///   `TaskContext` minted for the run (`id`, `job` = `name`, `attempt` from 1, `log`), and for each `Queue[U]` the
///   queue of `jobs[param.job]`. The function returns `Void`; it is `async` when its IR function is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpJob {
    /// `job` or `schedule`
    pub kind: String,
    /// the qualified function, and whether it is a method of the state's type (`self` is the state, a read loan)
    pub function: String,
    pub on_state: bool,
    /// the job's module-qualified name, as records, metrics (the label `name`), spans and `TaskContext.job` give it:
    /// `shop.orders.OrderBook.sendReceipt`, or `main.OrderBook.sendReceipt` in a one-file program
    pub name: String,
    /// a `job`'s payload type, the class or enum of the program that names it (`Queue[T]` enqueues into the one job
    /// whose payload is `T`); None for a schedule
    pub payload: Option<Type>,
    /// the parameters other than `self`, in order, each with its place: `payload` (scalar `json`: decoded from the wire
    /// text), `task` (the run's `TaskContext`) or `queue` (a `Queue[U]`, with `job` the index in `HttpApp::jobs` of the
    /// job whose payload is `U`)
    pub params: Vec<HttpParam>,
    /// `retry:`: `attempts` from 1 to 100 (1: no retry), `backoff_ns` and `max_backoff_ns` positive, the first at most
    /// the second
    pub attempts: u32,
    pub backoff_ns: u64,
    pub max_backoff_ns: u64,
    /// `timeout:`, the run's deadline (Platform 4.1's rule for a route's): None for none
    pub timeout_ns: Option<u64>,
    /// `concurrency:` (1 to 64) and `queue:` (1 to 100,000) of a `job`; 1 and 0 for a schedule
    pub concurrency: u32,
    pub queue: u32,
    /// a `schedule`'s timing: exactly one of `every_ns` (whole seconds, at least one) and `cron` (the text as written)
    pub every_ns: Option<u64>,
    pub cron: Option<String>,
}

/// The key a payload is known by: its type's package and name, whatever module or alias wrote it.
fn payload_key(t: &Type) -> Option<(String, String)> {
    match fortis_types::types::strip(t) {
        Type::Named(n) => Some((n.package.clone(), n.name.clone())),
        _ => None,
    }
}

/// Sets the job of every `queue` parameter of the application's routes and jobs (X-1410): the index in `jobs` of the job
/// whose payload is the queue's type argument. The checkers have made it exactly one (E-APP-005); a queue that names
/// none keeps `None`.
pub fn assign_queues(app: &mut HttpApp) {
    let payloads: Vec<Option<(String, String)>> = app.jobs.iter().map(|j| j.payload.as_ref().and_then(payload_key)).collect();
    let index = |p: &HttpParam| match fortis_types::types::strip(&p.ty) {
        Type::Named(n) => n.args.first().and_then(payload_key).and_then(|k| payloads.iter().position(|x| x.as_ref() == Some(&k))),
        _ => None,
    };
    let fix = |params: &mut Vec<HttpParam>| {
        for p in params.iter_mut().filter(|p| p.place == "queue") {
            p.job = index(p);
        }
    };
    for r in app.routes.iter_mut() {
        fix(&mut r.params);
    }
    for j in app.jobs.iter_mut() {
        fix(&mut j.params);
    }
}

/// The head's `files:`: the folder's name, and where the entry is written. The folder itself is no part of the IR: what
/// `local` holds is neither printed nor compared.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpFiles {
    pub folder: String,
    pub line: u32,
    pub column: u32,
    pub local: LocalFiles,
}

/// Where a `files:` folder is on this machine, set when the program is assembled, and what it holds, read by the command
/// that builds, runs or tests the program (fortisc's `with_files`).
#[derive(Clone, Default)]
pub struct LocalFiles {
    /// the directory of the manifest, or of the one file, of the module that declares the head
    pub base: std::path::PathBuf,
    /// that module's file, as a record names it
    pub module: String,
    pub read: Option<std::sync::Arc<ReadFiles>>,
}

/// The files of the folder in the order of their paths, each (path, SHA-256 in hexadecimal, start, length), and their
/// content, one after another.
#[derive(Debug, Default)]
pub struct ReadFiles {
    pub files: Vec<(String, String, usize, usize)>,
    pub content: std::sync::Arc<Vec<u8>>,
}

impl PartialEq for LocalFiles {
    fn eq(&self, _: &LocalFiles) -> bool {
        true
    }
}

impl std::fmt::Debug for LocalFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalFiles")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpRoute {
    pub timeout_ns: Option<u64>,
    pub rate: Option<(u32, u64)>,
    pub page: bool,
    pub body_bytes: Option<usize>,
    /// `limits: { fileBytes }`, an upload form's largest file (Platform 4.2, Uploads; X-1408)
    pub file_bytes: Option<usize>,
    pub method: String,
    pub template: String,
    /// `handler`, or the kit's `health`, `ready` or `metrics`; `elsewhere` while the handler is another module's,
    /// until the program is assembled (D-1056)
    pub kind: String,
    /// a handler's qualified function, and whether it is a method of the state's type (`self` is the state)
    pub function: String,
    pub on_state: bool,
    pub segments: Vec<HttpSegment>,
    pub params: Vec<HttpParam>,
    /// `status:`, `responses:` (an envelope's variants) and `failures:` (by the failure's code)
    pub status: u16,
    pub responses: Vec<(String, u16)>,
    pub fallback: Option<String>,
    pub failures: Vec<(String, u16)>,
    /// the `auth:` rule, a constant expression
    pub auth: Option<Expr>,
    /// `scopes:`, the scopes the request's credential must all hold, the literal's texts in order; empty without
    /// `scopes:` or with `null` (Platform 4.1; X-1417)
    pub scopes: Vec<String>,
}

impl HttpRoute {
    /// The function a host calls for a request: the handler, or, when a parameter is coerced, the handler's body past
    /// its coercions (`<handler>#coerced`, build/coerce.rs), whose coercions the host has run first, once each, and
    /// answered 422 for (Language Reference 8.5; Platform 4.1; X-1413).
    pub fn entry(&self) -> String {
        if self.params.iter().any(|p| p.coercion.is_some()) {
            format!("{}#coerced", self.function)
        } else {
            self.function.clone()
        }
    }
}

/// A coerced handler parameter's coercion (Language Reference 8.5; Platform 4.1; X-1413): the host decodes the
/// parameter's `ty`, the accepted type, gives the value to `function`, and passes its result, of the type `body`, to
/// the route's entry (`HttpRoute::entry`). Its failure answers 422 naming the parameter, unless `failures:` maps it.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpCoercion {
    /// the coercion as its declaration is named: its module, then its name (`orders.orderRequest`, `main.Text.lower`)
    pub name: String,
    /// the function that coerces one decoded value: `<handler>#coerce <param>`, over the accepted type
    pub function: String,
    /// the type the handler's body sees
    pub body: Type,
    /// the codes its failures carry, sorted, and whether it may fail with a code no declared error gives (an `as`
    /// conversion's `refinement.out_of_range`, a library failure)
    pub codes: Vec<String>,
    pub open: bool,
}

/// A segment of a route template: literal text, or a parameter with its path-type domain (Platform 4.1).
#[derive(Clone, Debug, PartialEq)]
pub enum HttpSegment {
    Literal(String),
    Param(String, HttpDomain),
}

#[derive(Clone, Debug, PartialEq)]
pub enum HttpDomain {
    Int(Option<i128>, Option<i128>),
    Bool,
    Enum(Vec<String>),
    Str(Option<i128>, Option<i128>),
}

/// A handler parameter (Platform 4.1's one-place rule), other than `self`, or a job's (`HttpJob::params`).
#[derive(Clone, Debug, PartialEq)]
pub struct HttpParam {
    pub name: String,
    /// `context`, `who`, `path`, `query` or `body`; `queue` for a `Queue[T]`, which the host mints for each request and
    /// run (Platform 5.5); a job's own are also `payload` and `task`
    pub place: String,
    /// for place `queue`, the index in `HttpApp::jobs` of the job whose payload is `T` (X-1410); None otherwise
    pub job: Option<usize>,
    /// the JSON form of a path segment's or query value's text: `int`, `bool`, `text` or `json`
    pub scalar: String,
    pub optional: bool,
    /// the handler's one body-bound parameter of a class type takes the whole body (X-904)
    pub whole: bool,
    pub lenient: bool,
    /// the type a value is decoded to; a context parameter's is `RequestContext` or `Logger`; a coerced parameter's is
    /// its accepted type, the coercion's parameter type
    pub ty: Type,
    /// the parameter's coercion, when it is coerced (LR 8.5)
    pub coercion: Option<HttpCoercion>,
}

/// An `implement I for T { … }` block (9.5): in Language 1.0 its target is a class or enum the program declares
/// (X-180), so it is exactly the target listing `I` in `implements` with these methods.
#[derive(Clone, Debug, PartialEq)]
pub struct ImplDef {
    pub iface: String,
    /// the interface's type arguments (`implement Part[Int] for Box`)
    pub args: Vec<Type>,
    pub target: String,
    /// method name to the qualified function implementing it
    pub methods: Vec<(String, String)>,
}

/// Fold every `implement` block whose target type the program holds into that type: its interface joins the type's
/// `implements` and its methods the type's methods, so dispatch, the validator and native lowering see one type.
pub fn fold_impls(prog: &mut Program) {
    let pending = std::mem::take(&mut prog.impls);
    for imp in pending {
        match prog.types.iter_mut().find(|t| t.name == imp.target) {
            Some(t) => {
                if !t.implements.contains(&imp.iface) {
                    t.implements.push(imp.iface.clone());
                }
                if !imp.args.is_empty() && !t.iface_args.iter().any(|(i, _)| *i == imp.iface) {
                    t.iface_args.push((imp.iface.clone(), imp.args.clone()));
                }
                for (m, f) in imp.methods {
                    if !t.methods.iter().any(|(x, _)| *x == m) {
                        t.methods.push((m, f));
                    }
                }
            }
            None => prog.impls.push(imp),
        }
    }
}

/// A module of the user's program (a single file's `main`, or a module of a package other than `fortis`).
pub fn is_user_module(m: &str) -> bool {
    !m.starts_with("fortis.") && m != "fortis"
}

impl Program {
    /// The line of `module`'s source that line `line` of the text it was built from comes from: an elaborated module's
    /// lines through its origins, every other line as it is. Every line a runtime record shows (a failure's origin, an
    /// `expect`'s evidence) is read through it, as every check record's line is through fortis-di's `remap`, so a module
    /// with an `application` head is not five lines off (D-1735). conformance/tools/elaboration.py's `source_line`.
    pub fn source_line(&self, module: &str, line: u32) -> u32 {
        match self.origins.get(module) {
            Some(origins) if line >= 1 => origins.get(line as usize - 1).copied().unwrap_or(line),
            _ => line,
        }
    }

    /// A function's label as a runtime record shows it (`lambda@L:C`, an aspect hook's `before@L`): the line it names
    /// moved to `module`'s source through `source_line`, so a failure's origin names one place (D-3015).
    /// conformance/tools/elaboration.py's `label_lines`.
    pub fn source_label(&self, module: &str, label: &str) -> String {
        if !self.origins.contains_key(module) {
            return label.to_string();
        }
        let chars: Vec<char> = label.chars().collect();
        let mut out = String::with_capacity(label.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '@' {
                let n = chars[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                let next = chars.get(i + 1 + n);
                if n > 0 && matches!(next, None | Some(':') | Some(' ')) {
                    if let Ok(line) = chars[i + 1..i + 1 + n].iter().collect::<String>().parse::<u32>() {
                        out.push('@');
                        out.push_str(&self.source_line(module, line).to_string());
                        i += 1 + n;
                        continue;
                    }
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    }

    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions.iter().find(|f| f.name == name)
    }
    /// Core intrinsic failures use the core code namespace; user errors retain their resolved declaration key.
    pub fn failure_identity<'a>(&self, name: &'a str) -> &'a str {
        if self.type_def(name).is_some_and(|d| is_user_module(&d.module)) { name } else { "" }
    }
    pub fn type_def(&self, name: &str) -> Option<&TypeDef> {
        self.types.iter().find(|t| t.name == name)
    }

    /// Whether `function` (a qualified name) is the `run` or `start` the Runtime host kit generates for one of the
    /// program's `application` heads: a wrapper the program did not write, transparent to a failure's origin (D-1310,
    /// D-57.3).
    pub fn is_lifecycle_wrapper(&self, function: &str) -> bool {
        self.applications().any(|app| self.starts(app, function))
    }

    /// Every application the program declares, `http` first (D-2401).
    pub fn applications(&self) -> impl Iterator<Item = &HttpApp> {
        self.http.iter().chain(self.http_others.iter())
    }

    pub fn applications_mut(&mut self) -> impl Iterator<Item = &mut HttpApp> {
        self.http.iter_mut().chain(self.http_others.iter_mut())
    }

    /// Whether `function` is the `run` or `start` of the class `app`'s head elaborates to.
    fn starts(&self, app: &HttpApp, function: &str) -> bool {
        self.type_def(&app.name).is_some_and(|ty| ty.methods.iter().any(|(method, f)| matches!(method.as_str(), "start" | "run") && f == function))
    }

    /// The application, and its place in `applications`, that a call of the Runtime host kit's `serve` or `start` made in
    /// `caller` (a qualified name) serves, given the state's type: the one whose `run` or `start` makes the call, since
    /// `main` starts an application by calling one (Platform 2.3; D-2401); for a call the program makes itself, the one
    /// whose head's `state:` is the state's type, as the interpreter chooses (interpreter/http_host.py); else the first.
    pub fn application_for(&self, caller: &str, state: Option<&str>) -> Option<(usize, &HttpApp)> {
        let apps: Vec<&HttpApp> = self.applications().collect();
        let held = |app: &HttpApp| {
            let run = self.type_def(&app.name)?.methods.iter().find(|(m, _)| m == "run")?.1.clone();
            let f = self.function(&run)?;
            let p = f.params.iter().find(|p| p.name == "state")?;
            fortis_types::types::base_name(&f.locals[p.local as usize].ty).map(str::to_string)
        };
        let by_caller = apps.iter().position(|a| self.starts(a, caller));
        let by_state = || state.and_then(|s| apps.iter().position(|a| held(a).as_deref() == Some(s)));
        let i = by_caller.or_else(by_state).unwrap_or(0);
        apps.get(i).map(|a| (i, *a))
    }
}

/// A nominal type the program declares (class, enum, newtype, error, interface, observation schema).
#[derive(Clone, Debug, PartialEq)]
pub struct TypeDef {
    pub name: String,
    pub module: String,
    pub type_params: Vec<String>,
    /// the `where` bounds on its type parameters that name an interface: (parameter, interface, the interface's type
    /// arguments); the native lowering gives each parameter exactly these as Rust bounds (6.10, X-515)
    pub bounds: Vec<(String, String, Vec<Type>)>,
    pub kind: TypeKind,
    /// a trivial type lowers to a `Copy` value (Appendix C.1)
    pub trivial: bool,
    /// v1.0's judgement of the declaration, its fields read without type arguments (D-548): the lowering chooses
    /// between copying and moving by it (a field taken out of a temporary, the `??` fallback), so no accepted program
    /// changes what it does (X-1381)
    pub copyable: bool,
    /// `copy p` is permitted (6.11) at type arguments that are copyable: for a generic declaration, an instantiation
    /// is copyable when this holds and its fields are, with its arguments put in (X-1381, D-2556); the validator and
    /// the native `Clone` derivation read it
    pub copyable_at_arguments: bool,
    pub implements: Vec<String>,
    /// the interfaces it derives (`class K derive Equatable, Hashable`): the native lowering generates their traits
    /// (`PartialOrd` for `Comparable`, `Eq` and `Hash` for `Hashable`) from the declaration order (6.10, X-516)
    pub derives: Vec<String>,
    /// the mixins whose methods it receives (9.6)
    pub mixins: Vec<String>,
    /// its lifetime parameters (`[lifetime r]`, 7.6): at most one
    pub lifetimes: Vec<String>,
    /// the function implementing `cleanup(editable self)`, run at destruction (9.4)
    pub cleanup: Option<String>,
    /// method name to the qualified function implementing it, for dispatch through an interface or type parameter
    pub methods: Vec<(String, String)>,
    /// the type arguments of each parameterized interface it implements (or, for an interface, requires):
    /// `Box implements Part[Int]` is `("Part", [Int])`; an interface without parameters has no entry
    pub iface_args: Vec<(String, Vec<Type>)>,
    /// for an interface: the interfaces it requires (9.5) and its methods' declared signatures, from which a
    /// backend that needs them (native traits, D-82) builds the interface whether or not a type implements it
    pub requires: Vec<String>,
    pub sigs: Vec<MethodSig>,
}

/// An interface method's declared signature; `Self` is `Type::TypeParam("Self")` and the interface's own type
/// parameters are `Type::TypeParam` too.
#[derive(Clone, Debug, PartialEq)]
pub struct MethodSig {
    pub name: String,
    /// the receiver's mode; `None` for an associated function
    pub receiver: Option<Mode>,
    pub params: Vec<(String, Mode, Type)>,
    pub ret: Type,
    pub modifiers: Vec<String>,
    pub type_params: Vec<String>,
    /// the method's own `where` bounds: (type parameter, interface, its type arguments)
    pub bounds: Vec<(String, String, Vec<Type>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeKind {
    Class { fields: Vec<FieldDef> },
    Enum { variants: Vec<VariantDef> },
    Newtype { repr: Type },
    Error { code: String, payload: Vec<FieldDef>, message: String },
    /// each method with the modifiers its signature declares (an implementation may not exceed them)
    Interface { methods: Vec<(String, Vec<String>)> },
    /// methods it provides (with bodies) and methods it requires of the class
    Mixin { provides: Vec<String>, requires: Vec<String> },
    /// the schema's fields and its `version` (1 when the declaration has none), which every record carries (Platform 6.1)
    Observation { fields: Vec<(String, Type, String)>, version: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub ty: Type,
    pub exported: bool,
    /// the value of an omitted field (a constant expression, 9.2)
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<(String, Type)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstDef {
    pub name: String,
    pub module: String,
    pub ty: Type,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestDef {
    pub name: String,
    /// the title without quotes
    pub title: String,
    /// `test` or `property`
    pub kind: String,
    pub function: String,
    /// a table test's rows: each row's name and record, bound to the function's last parameter
    pub cases: Vec<(String, Expr)>,
    /// Test capability parameter names and resolved core type names (X-817).
    pub capabilities: Vec<(String, String)>,
    /// a property's parameters and the types its generators draw from (14)
    pub generators: Vec<(String, Type)>,
    /// Checked, versioned wire domain of the property parameters (LR 14).
    pub domain: fortis_diag::Json,
}

/// How a parameter receives its argument (7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// a read loan (the default)
    Read,
    /// an exclusive loan
    Editable,
    /// ownership transferred to the callee
    Owned,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Read => "read",
            Mode::Editable => "editable",
            Mode::Owned => "owned",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// Original declaration identity for coverage, including a contributed mixin method.
    pub source: Vec<SourcePoint>,
    /// qualified: `<module>::<label>`, e.g. `main::function total`, `fortis.prelude::method List.map`
    pub name: String,
    /// the checker's label: `function f`, `method T.m`, `lambda@12:5`, `cleanup T`, `test "name"`
    pub label: String,
    pub module: String,
    /// The lexical module of a contributed body, when it differs from the applying module that owns its symbol.
    /// Private names and constructors are available according to this module (9.6, X-476).
    pub body_module: Option<String>,
    pub line: u32,
    /// the parameters, in order; each is a local (`self` first for a method with a receiver)
    pub params: Vec<Param>,
    pub ret: Type,
    /// `pure`, `noalloc`, `async`, `try`, `recovers`, `trusted`, and contract names, as declared
    pub modifiers: Vec<String>,
    pub locals: Vec<LocalDecl>,
    /// None for a trusted function: an intrinsic implements it
    pub body: Option<Block>,
    /// the closed effect summary the checker computed (11.1)
    pub effects: Effects,
    /// The observation schema. The synthetic #body borrows its outer activation's frame;
    /// every other observed function owns and emits its frame (11.8, 13).
    pub observe: Option<String>,
    /// a lambda's kind and environment: its captures are locals initialised from the closure value
    pub closure: Option<ClosureDef>,
    /// the `where` bounds on its type parameters that name an interface: (parameter, interface, the
    /// interface's type arguments); a method's include its class's bounds
    pub bounds: Vec<(String, String, Vec<Type>)>,
}

impl Function {
    /// The weave's source body fills its caller's frame; it is not another activation (X-1074).
    pub fn borrows_observation(&self) -> bool {
        self.observe.is_some() && self.label.ends_with("#body")
    }

    pub fn lexical_module(&self) -> &str {
        self.body_module.as_deref().unwrap_or(&self.module)
    }

    /// Whether this body was written in the program rather than the standard library: only such code spends a
    /// test case's budget, so the count is the same on every runner (14.3, X-870).
    pub fn written_in_program(&self) -> bool {
        is_user_module(self.lexical_module())
    }

    /// Whether a call of this function spends a step of a test case's budget (X-870): a function, method, closure
    /// or cleanup written in the program; the test's own body is not a call.
    pub fn call_is_step(&self) -> bool {
        self.written_in_program() && !self.label.starts_with("test ")
    }

    pub fn is_try(&self) -> bool {
        self.modifiers.iter().any(|m| m == "try")
    }
    pub fn has(&self, m: &str) -> bool {
        self.modifiers.iter().any(|x| x == m)
    }
    pub fn local(&self, id: LocalId) -> &LocalDecl {
        &self.locals[id as usize]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub local: LocalId,
    pub name: String,
    pub mode: Mode,
    /// the value of an omitted argument (a constant expression)
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// (effect, provenance): provenance is `proved` or `trusted`
    pub effects: Vec<(String, String)>,
    pub footprint: Vec<String>,
    pub authorities: Vec<String>,
}

impl Effects {
    pub fn has(&self, e: &str) -> bool {
        self.effects.iter().any(|(x, _)| x == e)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClosureDef {
    /// `fn`, `fn mut` or `fn once` (8.2)
    pub kind: String,
    pub captures: Vec<CaptureDef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CaptureDef {
    /// the local of the lambda function that holds the capture
    pub local: LocalId,
    pub name: String,
    pub mode: CaptureMode,
}

/// How a lambda captures a place (8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureMode {
    /// a bare name: a trivial value, copied
    Value,
    Copy,
    Move,
    Alias,
    Editable,
    /// no capture list: the body sees the enclosing locals it names, by reference
    Implicit,
}

impl CaptureMode {
    pub fn word(self) -> &'static str {
        match self {
            CaptureMode::Value => "value",
            CaptureMode::Copy => "copy",
            CaptureMode::Move => "move",
            CaptureMode::Alias => "alias",
            CaptureMode::Editable => "editable",
            CaptureMode::Implicit => "implicit",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalDecl {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    pub kind: LocalKind,
    /// a lambda without a capture list refers to it, so it lives in a shared cell
    pub boxed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalKind {
    Param,
    SelfParam,
    Let,
    /// a binding introduced by a pattern, a `catch`, a `report ... as` or a `for`
    Binding,
    /// a lambda's capture
    Capture,
    /// a value the builder introduced to fix evaluation order
    Temp,
}

/// A lexical block: its statements run in order; at its exit the locals it declared are destroyed in reverse
/// declaration order unless moved (7.9), after its deferred blocks (12.1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// the locals this block declares, in declaration order
    pub locals: Vec<LocalId>,
    pub line: u32,
    /// the deferred blocks registered in this block, run LIFO at every exit of it
    pub defers: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub source: Vec<SourcePoint>,
    pub line: u32,
    pub kind: StmtKind,
    /// the statement's temporaries (5.7, 7.9), in creation order: destroyed at the end of the statement, in
    /// reverse order, unless a defect terminates the task at once (10.8); a temporary's local belongs to no
    /// block, so no block exit destroys it again
    pub temps: Vec<LocalId>,
}

impl Stmt {
    pub fn new(line: u32, kind: StmtKind) -> Stmt {
        Stmt { source: vec![], line, kind, temps: vec![] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecOp {
    ToText,
    ToBytes,
    FromText,
    FromBytes,
    /// the JSON wire format of `fortis.codec.json` (Platform 4.5; X-903): `v.toJson()`, `T.fromJson(s)`
    ToJson,
    FromJson,
}

impl CodecOp {
    pub fn name(self) -> &'static str {
        match self {
            CodecOp::ToText => "toText",
            CodecOp::ToBytes => "toBytes",
            CodecOp::FromText => "fromText",
            CodecOp::FromBytes => "fromBytes",
            CodecOp::ToJson => "toJson",
            CodecOp::FromJson => "fromJson",
        }
    }
    pub fn of(name: &str) -> Option<CodecOp> {
        Some(match name {
            "toText" => CodecOp::ToText,
            "toBytes" => CodecOp::ToBytes,
            "fromText" => CodecOp::FromText,
            "fromBytes" => CodecOp::FromBytes,
            "toJson" => CodecOp::ToJson,
            "fromJson" => CodecOp::FromJson,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// introduce a local of the enclosing block, initialised by `init`
    Let { local: LocalId, init: Expr },
    /// destructure a value with an irrefutable pattern (`let P = move p`)
    LetPattern { pattern: Pattern, init: Expr },
    /// store into a place; `drop_old` destroys the previous value first (7.9)
    Assign { place: Place, value: Expr, drop_old: bool },
    /// `place op= value` on a numeric place
    Compound { place: Place, op: BinOp, value: Expr },
    Expr(Expr),
    /// `discard e`: evaluate and drop (5.5)
    Discard(Expr),
    If { cond: Expr, then: Block, els: Option<Block> },
    /// `loop`, and `while` (whose condition is the first statement: `if !cond { break }`)
    Loop { label: Option<String>, body: Block },
    /// `for binding in source`: the source's items in order (6.6), the binding a fresh local per iteration
    For { label: Option<String>, binding: Option<LocalId>, source: ForSource, body: Block },
    Break(Option<String>),
    Continue(Option<String>),
    /// return from the function (the success value of a `try` function)
    Return(Option<Expr>),
    /// the value of the enclosing block expression (`give e`)
    Give(Expr),
    /// the value of the enclosing `catch` (`recover e`)
    Recover(Expr),
    /// propagate a failure out of the `try` function
    Fail(Expr),
    Block(Block),
    Match { scrutinee: Expr, arms: Vec<Arm> },
    /// `capture field = e` into the activation's observation frame (13)
    Capture { field: String, value: Expr },
    /// `record Schema(field: e, ...)`: an observation event (13)
    Record { schema: String, fields: Vec<(String, Expr)> },
    /// `report e [as name]`: emit the failure's report and consume it (10.4)
    Report { value: Expr, bind: Option<LocalId> },
    /// `expect cond` in a test; the operands of a comparison are its evidence (14)
    /// `expect cond`, `expect cond fails [E]` (`failure`), or `expect text matches snapshot "name"` (`snapshot`, with
    /// `cond` the value's text as a String; 14, X-859)
    Expect { cond: Expr, evidence: Option<(Expr, String, Expr)>, column: u32, failure: Option<String>, failure_identity: String, snapshot: Option<String> },
    /// `defer { ... }` reached: registers the enclosing block's deferred block `defers[i]`, run at the block's exit
    /// in reverse registration order (5.1, 12.4); a defer control never reached is never run
    Defer(usize),
    /// `scope name { body }`: `local` holds the scope; at `body`'s exit its unjoined tasks are cancelled and joined
    /// before the body's deferred blocks run (12.5)
    Scope { local: LocalId, body: Block },
    /// destroy the value at `place` and leave it moved: the fields a `...move` spread's target lacks, dropped at
    /// the spread in the source's declaration order (9.2, D-250)
    Drop(Place),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForSource {
    /// `lo .. hi` (inclusive) or `lo ..< hi`
    Range { lo: Expr, hi: Expr, inclusive: bool },
    /// a List, Array, Set or Map value (its items, or its (key, value) pairs, in first-insertion order)
    Items(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arm {
    /// Original match arm, shared by lowered or-pattern alternatives.
    pub coverage_site: Option<(u32, u32)>,
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    /// the locals the pattern binds
    pub locals: Vec<LocalId>,
    pub body: ArmBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArmBody {
    Expr(Expr),
    Block(Block),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Wildcard,
    Bind(LocalId),
    Literal(Const),
    Null,
    Present(Box<Pattern>),
    Success(Box<Pattern>),
    Failure(Box<Pattern>),
    /// an enum variant, with its fields by name
    Variant { ty: String, variant: String, fields: Vec<(String, Pattern)> },
    /// a class destructured under move
    Class { ty: String, fields: Vec<(String, Pattern)> },
    /// `is Type(fields) [as name]`: a failure of the error type (or a value of the class)
    Is { ty: String, fields: Vec<(String, Pattern)>, bind: Option<LocalId> },
    Tuple(Vec<Pattern>),
    Record(Vec<(String, Pattern)>),
    /// `otherwise [ (name) ]`
    Otherwise(Option<LocalId>),
    /// a range pattern (9.8, X-517): an integer value inside the folded, inclusive bounds; None leaves that end open
    Range { lo: Option<i128>, hi: Option<i128> },
}

/// A place: a local (or `self`) and a path of projections.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub local: LocalId,
    pub proj: Vec<Proj>,
}

impl Place {
    pub fn local(local: LocalId) -> Place {
        Place { local, proj: vec![] }
    }
    pub fn field(mut self, f: &str) -> Place {
        self.proj.push(Proj::Field(f.to_string()));
        self
    }
    pub fn tuple(mut self, i: u32) -> Place {
        self.proj.push(Proj::Tuple(i));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Proj {
    Field(String),
    /// `.0` of a tuple
    Tuple(u32),
    /// `[n]` with a literal index (a place form)
    Index(u32),
    /// `[i]` with an index a local holds, read where the place is (a marked place's variable index; LR 7.2, D-2545)
    IndexLocal(LocalId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub source: Vec<SourcePoint>,
    /// Written associated-owner arguments, retained even when value arguments cannot infer them.
    pub owner_args: Vec<Type>,
    /// Source token of an implied test propagation, retained for failure evidence (X-754).
    pub test_fail_site: Option<(u32, u32)>,
    /// Explicit source branch (line, column, kind); absent on generated control flow.
    pub coverage_site: Option<(u32, u32, u8)>,
    pub kind: ExprKind,
    pub ty: Type,
    pub line: u32,
}

/// How an operand uses its place (7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Use {
    /// a read: a trivial value is copied, any other value is read through an implicit read loan
    Read,
    Move,
    /// `copy p`: an explicit deep copy (6.11)
    Copy,
    Alias,
    Editable,
}

impl Use {
    pub fn word(self) -> &'static str {
        match self {
            Use::Read => "read",
            Use::Move => "move",
            Use::Copy => "copy",
            Use::Alias => "alias",
            Use::Editable => "editable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Const {
    Void,
    Bool(bool),
    /// an integer of the expression's type
    Int(i128),
    /// an IEEE 754 binary64, by its bits
    Float(u64),
    /// a binary32, by its bits
    Float32(u32),
    /// canonical decimal text, e.g. `12.50`
    Decimal(String),
    /// nanoseconds
    Duration(i64),
    Str(String),
    Bytes(Vec<u8>),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        use BinOp::*;
        match self {
            Add => "+",
            Sub => "-",
            Mul => "*",
            Div => "/",
            Rem => "%",
            Shl => "<<",
            Shr => ">>",
            BitAnd => "&",
            BitOr => "|",
            BitXor => "^",
            Eq => "==",
            Ne => "!=",
            Lt => "<",
            Le => "<=",
            Gt => ">",
            Ge => ">=",
        }
    }
    pub fn from_symbol(s: &str) -> Option<BinOp> {
        use BinOp::*;
        Some(match s {
            "+" => Add,
            "-" => Sub,
            "*" => Mul,
            "/" => Div,
            "%" => Rem,
            "<<" => Shl,
            ">>" => Shr,
            "&" => BitAnd,
            "|" => BitOr,
            "^" => BitXor,
            "==" => Eq,
            "!=" => Ne,
            "<" => Lt,
            "<=" => Le,
            ">" => Gt,
            ">=" => Ge,
            _ => return None,
        })
    }
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    Neg,
    Not,
}

/// The function a call reaches.
#[derive(Clone, Debug, PartialEq)]
pub enum Callee {
    /// a function, method or associated function with a body, by qualified name
    Func(String),
    /// an intrinsic of the runtime (a trusted library member): `List.push`, `Int.add`, `Console.print`
    Intrinsic(String),
    /// a method reached through an interface or a type parameter: dispatched on the receiver's type
    Virtual { method: String },
    /// a closure or function value
    Value(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// the parameter it binds
    pub param: String,
    pub mode: Mode,
    pub value: Expr,
}

/// One part of an interpolated string.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Lit(String),
    /// the value's display form (6.10)
    Show(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Const(Const),
    /// a place used as `Use` says
    Place(Place, Use),
    /// a module constant, by qualified name
    Global(String),
    /// a function as a value
    FuncRef(String),
    /// the canonical codec (6.10): `v.toText()`/`v.toBytes()` encode by the value; `T.fromText(s)`/`T.fromBytes(b)`
    /// decode by `target` (refinements and nominal types validated), yielding the value or a codec failure
    Codec { op: CodecOp, target: Type, arg: Box<Expr> },
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    /// `&&`, `||`: the right operand only when needed
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Call { callee: Callee, args: Vec<Arg> },
    /// a class value: every field given, in declaration order
    Construct { ty: String, fields: Vec<(String, Expr)> },
    Variant { ty: String, variant: String, fields: Vec<(String, Expr)> },
    /// a failure of an error type (its payload by field)
    MakeFailure { ty: String, fields: Vec<(String, Expr)> },
    Tuple(Vec<Expr>),
    Record(Vec<(String, Expr)>),
    /// a lambda: its function and the places captured, in the function's capture order
    Closure { func: String, captures: Vec<Expr> },
    Interpolate(Vec<Part>),
    /// a field of a value that is not a place (a call result, a payload)
    Field(Box<Expr>, String),
    /// `.0` of a tuple value
    TupleField(Box<Expr>, u32),
    /// `xs[i]` with a computed index: a defect when out of range
    Index(Box<Expr>, Box<Expr>),
    /// `a?.f`: null when `a` is null
    OptField(Box<Expr>, String),
    /// a value of `T` where `T?` is expected
    Present(Box<Expr>),
    /// the success value of an outcome where `Outcome[T]` is expected (a `try` function's result)
    Success(Box<Expr>),
    /// `a ?? b`
    Coalesce(Box<Expr>, Box<Expr>),
    /// `e or fail`: a failure propagates out of the `try` function, else the success value
    OrFail(Box<Expr>),
    /// `e or recover r`
    OrRecover(Box<Expr>, Box<Expr>),
    /// `e catch name { ... }`: the block ends in `recover`, `return` or `fail`
    Catch { value: Box<Expr>, bind: LocalId, handler: Block },
    If { cond: Box<Expr>, then: Block, els: Block },
    Match { scrutinee: Box<Expr>, arms: Vec<Arm> },
    /// a block that ends in `give`
    Block(Block),
    /// `fail e` in expression position: type Never
    Fail(Box<Expr>),
    /// `T.validate(x)` against a refinement: the value, or a `refinement.out_of_range` failure
    Validate { value: Box<Expr>, lo: Option<i128>, hi: Option<i128>, length: bool },
    /// a newtype from its representation
    Wrap { ty: String, value: Box<Expr> },
    /// `await e`
    Await(Box<Expr>),
    /// a value of a class as `dynamic I` (Appendix C.1): owned (boxed, allocating) or borrowed (`alias dynamic I`)
    ToDynamic { iface: String, value: Box<Expr>, borrowed: bool },
    /// a statement temporary (7.9): `value` evaluated and held in `local`, which the statement's `temps` destroys
    /// at its end; the value itself flows on, read through
    Temp { local: LocalId, value: Box<Expr> },
}

impl Expr {
    pub fn new(kind: ExprKind, ty: Type, line: u32) -> Expr {
        Expr { source: vec![], kind, ty, line, owner_args: vec![], test_fail_site: None, coverage_site: None }
    }
    pub fn void(line: u32) -> Expr {
        Expr::new(ExprKind::Const(Const::Void), fortis_types::types::void(), line)
    }
}

impl Block {
    /// Whether every path through the block leaves it (return, fail, break, continue, give, recover, a Never call),
    /// so control never reaches its end.
    pub fn terminates(&self) -> bool {
        self.stmts.last().map_or(false, |s| s.terminates())
    }
}

impl Stmt {
    pub fn terminates(&self) -> bool {
        match &self.kind {
            StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Recover(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Give(_) => true,
            StmtKind::Expr(e) | StmtKind::Discard(e) => matches!(e.kind, ExprKind::Fail(_)) || matches!(&e.ty, fortis_types::types::Type::Named(n) if n.name == "Never"),
            StmtKind::If { then, els: Some(e), .. } => then.terminates() && e.terminates(),
            StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => b.terminates(),
            StmtKind::Match { arms, .. } => {
                !arms.is_empty()
                    && arms.iter().all(|a| match &a.body {
                        ArmBody::Block(b) => b.terminates(),
                        ArmBody::Expr(e) => matches!(e.kind, ExprKind::Fail(_)),
                    })
            }
            StmtKind::Loop { body, .. } => !body.breaks_out(),
            _ => false,
        }
    }
}

impl Block {
    /// Whether a `break` occurs anywhere in the block (a loop with one may end).
    pub fn breaks_out(&self) -> bool {
        fn st(s: &Stmt) -> bool {
            match &s.kind {
                StmtKind::Break(_) => true,
                StmtKind::If { then, els, .. } => then.breaks_out() || els.as_ref().map_or(false, |e| e.breaks_out()),
                StmtKind::Loop { body, .. } | StmtKind::For { body, .. } => body.breaks_out(),
                StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => b.breaks_out(),
                StmtKind::Match { arms, .. } => arms.iter().any(|a| matches!(&a.body, ArmBody::Block(b) if b.breaks_out())),
                _ => false,
            }
        }
        self.stmts.iter().any(st)
    }
}
