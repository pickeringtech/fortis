//! The VM's side of the HTTP host (Platform 2.3, 4.1; v0.3 R1, R5, R10, R11, R13; X-923): the route table of the
//! program's `application` head (fortis-mir's `HttpApp`) as the dispatcher's routes, the VM's `Handlers` over that
//! table (ask the authenticator `run` was given for a request's caller, at the time of the clock `run` was given;
//! decode each parameter's JSON wire text by its type, call the endpoint on the state or as a function with the
//! `RequestContext` or `Logger` it takes, encode its result or envelope, ask an `auth:` rule, run the readiness
//! checks), and the `fortis.runtime` intrinsics `serve` and `start` on fortis-runtime's host. interpreter/http_host.py
//! is the reference; the host and its relay to the program's thread are fortis-runtime's `server` and `relay`.

use fortis_mir::model::{Expr, HttpApp, HttpDomain, HttpSegment, Program};
use fortis_runtime::dispatch::{Arg, Body, Domain, Failed, Handlers, Kind, Param, Place, Route, Scalar, Segment};

use crate::machine::{dynamic, Exit, Flow, Frame, Halt, Vm, R};
use crate::sync::Rc;
use crate::value::{shared, Obj, Value};

/// The caller and the scopes of the library's `Authenticated` (X-1417).
fn authenticated(v: &Value) -> Option<(Value, Vec<String>)> {
    let Value::Obj(o) = v.deref() else { return None };
    let o = o.borrow();
    let caller = o.get("caller")?.clone();
    let scopes = match o.get("scopes")?.deref() {
        Value::List(l) => l.borrow().iter().map(|s| match s.deref() {
            Value::Str(t) | Value::Scalar(t) => Some(t.to_string()),
            _ => None,
        }).collect::<Option<Vec<String>>>()?,
        _ => return None,
    };
    Some((caller, scopes))
}

/// The dispatcher's routes for the head's route table.
pub fn routes(prog: &fortis_mir::model::Program, app: &HttpApp) -> Vec<Route> {
    app.routes
        .iter()
        .map(|r| Route {
            limits: fortis_runtime::request_limits::Limits { body_bytes: r.body_bytes, timeout_ns: r.timeout_ns, rate: r.rate.map(|(requests,per_ns)| fortis_runtime::request_limits::Rate { requests,per_ns }), file_bytes: r.file_bytes }, page: r.page,
            upload: r.params.iter().any(|p| fortis_mir::web::upload_form(prog, &p.ty)),
            method: r.method.clone(),
            template: r.template.clone(),
            segments: r
                .segments
                .iter()
                .map(|s| match s {
                    HttpSegment::Literal(t) => Segment::Literal(t.clone()),
                    HttpSegment::Param(n, d) => Segment::Param(
                        n.clone(),
                        match d {
                            HttpDomain::Int(lo, hi) => Domain::Int(*lo, *hi),
                            HttpDomain::Bool => Domain::Bool,
                            HttpDomain::Enum(vs) => Domain::Enum(vs.clone()),
                            HttpDomain::Str(lo, hi) => Domain::Str(*lo, *hi),
                        },
                    ),
                })
                .collect(),
            kind: match r.kind.as_str() {
                "health" => Kind::Health,
                "ready" => Kind::Ready,
                "metrics" => Kind::Metrics,
                _ => Kind::Handler,
            },
            params: r
                .params
                .iter()
                .map(|p| Param {
                    name: p.name.clone(),
                    place: match p.place.as_str() {
                        // a `Queue[T]` the host mints, as it mints the request's context (Platform 5.5; X-1410)
                        "context" | "queue" => Place::Context,
                        "who" => Place::Who,
                        "path" => Place::Path,
                        "query" => Place::Query,
                        _ => Place::Body,
                    },
                    scalar: match p.scalar.as_str() {
                        "int" => Scalar::Int,
                        "bool" => Scalar::Bool,
                        "text" => Scalar::Text,
                        "never" => Scalar::Never,
                        _ => Scalar::Json,
                    },
                    optional: p.optional,
                    whole: p.whole,
                    lenient: p.lenient,
                })
                .collect(),
            status: r.status,
            responses: r.responses.clone(),
            failures: r.failures.clone(),
            auth: r.auth.is_some(),
            scopes: r.scopes.clone(),
        })
        .collect()
}

/// A request's context (LR 11.6): the kit's `RequestContext`, whose `log` is the request's `Logger`. The logger keeps
/// the request's ID and route, which every record written through it carries (R11, MM-RID).
pub fn request_context(request_id: &str, template: &str) -> Value {
    let log = Value::Obj(shared(Obj::new(Rc::from("Logger"), vec![(Rc::from("request"), Value::str(request_id)), (Rc::from("route"), Value::str(template))])));
    #[cfg(feature = "data")]
    let (handle, token) = fortis_runtime::sessions::context();
    #[cfg(not(feature = "data"))]
    let (handle, token) = (String::new(), String::new());
    let session = Value::Obj(shared(Obj::new(Rc::from("Session"), vec![(Rc::from("handle"), Value::str(&handle))])));
    let csrf = Value::Obj(shared(Obj::new(Rc::from("CsrfToken"), vec![(Rc::from("value"), Value::str(&token))])));
    Value::Obj(shared(Obj::new(
        Rc::from("RequestContext"),
        vec![(Rc::from("id"), Value::str(request_id)), (Rc::from("route"), Value::str(template)), (Rc::from("log"), log), (Rc::from("session"), session), (Rc::from("csrf"), csrf)],
    )))
}

/// The VM's handlers: the program's values on the thread that runs the VM.
pub struct VmHandlers<'v, 'p> {
    pub vm: &'v mut Vm<'p>,
    pub app: &'p HttpApp,
    pub state: Value,
    /// the `fortis.security.Authenticator` `run` was given (R19; X-929), and the clock it was given
    authenticator: Option<Value>,
    clock: Option<Value>,
    /// each route's `auth:` rule, evaluated once
    rules: Vec<Option<Value>>,
    /// the runner of the head's jobs (Platform 5.5; X-1410), by the id its `Queue` values name
    pub jobs: Option<(i128, std::sync::Arc<fortis_runtime::jobs::Runner>)>,
}

/// A `Queue[T]` the host mints for a request or a run (Platform 5.5; X-1410): the runner's id and the job's index.
pub fn queue_value(runner: i128, job: usize) -> Value {
    Value::Obj(shared(Obj::new(Rc::from("Queue"), vec![(Rc::from("runner"), Value::Int(runner)), (Rc::from("job"), Value::Int(job as i128))])))
}

/// A run's `TaskContext` (Platform 5.5; LR 11.6): its ID, the job's name, the attempt, and a logger whose records carry
/// `job` and `run`.
pub fn task_context(run: &str, job: &str, attempt: u32) -> Value {
    let log = Value::Obj(shared(Obj::new(Rc::from("Logger"), vec![(Rc::from("job"), Value::str(job)), (Rc::from("run"), Value::str(run))])));
    Value::Obj(shared(Obj::new(
        Rc::from("TaskContext"),
        vec![(Rc::from("id"), Value::str(run)), (Rc::from("job"), Value::str(job)), (Rc::from("attempt"), Value::Int(attempt as i128)), (Rc::from("log"), log)],
    )))
}

fn failure_code(v: &Value) -> String {
    match v {
        Value::Failure(f) => f.borrow().code.to_string(),
        other => crate::value::display(other),
    }
}

impl<'v, 'p> VmHandlers<'v, 'p> {
    /// The handlers of `run(...)` or `start(...)`, given the state, and the authenticator and clock when it was
    /// given them.
    pub fn new(vm: &'v mut Vm<'p>, app: &'p HttpApp, state: Value, authenticator: Option<Value>, clock: Option<Value>) -> VmHandlers<'v, 'p> {
        let rules = vec![None; app.routes.len()];
        VmHandlers { vm, app, state, authenticator, clock, rules, jobs: None }
    }

    /// The state and the authenticator, which the server owns while it serves, taken out once it has stopped so
    /// the VM can destroy them (Platform 2.3; D-1125).
    pub fn take_owned(&mut self) -> (Value, Option<Value>) {
        (std::mem::replace(&mut self.state, Value::Void), self.authenticator.take())
    }

    fn constant(&mut self, e: &Expr) -> R<Value> {
        let mut fr = Frame { locals: vec![], func: 0, consumed: None, lent: Default::default(), owned: Default::default(), ret_lent: true, live: vec![], held: Default::default() };
        self.vm.eval(&mut fr, e)
    }

    /// Call a function of the program: on the state (`self`) or not, with named arguments.
    fn invoke(&mut self, function: &str, on_state: bool, args: Vec<(String, Value)>) -> R<Value> {
        let receiver = on_state.then(|| self.state.clone());
        self.invoke_on(function, receiver, args)
    }

    /// Call a function of the program with `self` bound to a receiver, if any, and named arguments: its result, or
    /// the failure it ended with.
    fn invoke_on(&mut self, function: &str, receiver: Option<Value>, args: Vec<(String, Value)>) -> R<Value> {
        let fi = self.vm.func_index(function)?;
        let mut all = Vec::with_capacity(args.len() + 1);
        if let Some(r) = receiver {
            all.push(("self".to_string(), r));
        }
        all.extend(args);
        match self.vm.call(fi, all, &[]) {
            Err(Exit::Flow(Flow::Fail(v))) => Ok(v),
            Err(Exit::Flow(Flow::Return(v))) => Ok(v),
            other => other,
        }
    }

    /// The function implementing a method of a value's class or enum.
    fn method_of(&self, v: &Value, method: &str) -> Option<String> {
        let ty = match v.deref() {
            Value::Enum(e) => e.ty.to_string(),
            Value::Obj(o) => o.borrow().ty.to_string(),
            _ => return None,
        };
        self.vm.prog.type_def(&ty).and_then(|t| t.methods.iter().find(|(m, _)| m == method)).map(|(_, f)| f.clone())
    }

    /// The time the authenticator checks a token's `exp` and `nbf` against: the clock `run` was given reads it, else
    /// the system's clock, as interpreter/http_host.py's `now`.
    fn now(&mut self) -> R<Value> {
        match self.clock.clone() {
            Some(c) => crate::intrinsics::call(self.vm, "Clock.now", vec![c]),
            None => Ok(Value::Time(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0))),
        }
    }

    fn rule(&mut self, route: usize) -> R<Option<Value>> {
        if self.rules[route].is_none() {
            if let Some(e) = &self.app.routes[route].auth {
                let v = self.constant(e)?;
                self.rules[route] = Some(v);
            }
        }
        Ok(self.rules[route].clone())
    }

    fn body(&mut self, route: usize, v: Value) -> R<Body> {
        let prog: &Program = self.vm.prog;
        if self.page(route) { return Ok(crate::web::body(&v, &self.app.name)); }
        // a file answer (Platform 4.2, Downloads; X-1408)
        if self.vm.prog.function(&self.app.routes[route].function).is_some_and(|f| fortis_mir::web::download(prog, &f.ret)) { return Ok(crate::web::download(&v)); }
        let v = v.deref();
        if !self.app.routes[route].responses.is_empty() {
            if let Value::Enum(e) = &v {
                let json = match e.fields.len() {
                    0 => None,
                    1 => Some(crate::codec::to_json(prog, &e.fields[0].1)?),
                    _ => {
                        let mut parts = Vec::new();
                        for (k, x) in &e.fields {
                            parts.push(format!("{}:{}", crate::codec::json_string(k), crate::codec::to_json(prog, x)?));
                        }
                        Some(format!("{{{}}}", parts.join(",")))
                    }
                };
                return Ok(Body { variant: Some(e.variant.to_string()), json, ..Body::default() });
            }
        }
        if matches!(v, Value::Void) {
            return Ok(Body { variant: None, json: None, ..Body::default() });
        }
        Ok(Body { variant: None, json: Some(crate::codec::to_json(prog, &v)?), ..Body::default() })
    }

    /// A defect or a dynamic check in a handler: the request is answered with a 500 problem under this code, and the
    /// reason is written to the diagnostic plane.
    fn halted(&mut self, e: Exit) -> String {
        let why = match e {
            Exit::Halt(Halt::Defect(k)) => format!("defect: {k}"),
            Exit::Halt(Halt::Dynamic(m)) => format!("dynamic: {m}"),
            other => format!("{other:?}"),
        };
        fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("http: a handler stopped ({why})"));
        "runtime.defect".to_string()
    }
}

impl Handlers for VmHandlers<'_, '_> {
    type Value = Value;
    type Identity = Value;
    fn identity_key(&self, who: &Value) -> String { crate::codec::to_text(self.vm.prog,who).unwrap_or_else(|_| crate::value::display(who)) }
    fn body_limit(&self, route: usize) -> usize { self.app.routes[route].body_bytes.unwrap_or(usize::MAX) }
    fn page(&self, route: usize) -> bool { self.vm.prog.function(&self.app.routes[route].function).is_some_and(|f| fortis_mir::web::page(self.vm.prog, &f.ret)) }
    fn form(&self, route: usize, param: usize) -> bool { fortis_mir::web::named(self.vm.prog, &self.app.routes[route].params[param].ty, "Form").is_some() }
    fn session_config(&self) -> Option<String> {
        let Value::Obj(obj) = self.authenticator.as_ref()?.deref() else { return None; };
        let value = obj.borrow().get("session").cloned()?;
        match value { Value::Str(s) => Some(s.to_string()), Value::Present(v) => if let Value::Str(s) = v.as_ref() { Some(s.to_string()) } else { None }, _ => None }
    }
    fn session_now(&mut self) -> i64 { match self.now() { Ok(Value::Time(ns)) => (ns as i128).div_euclid(1_000_000_000) as i64, _ => 0 } }
    fn page_endpoint(&mut self, route: usize) -> bool {
        self.vm.prog.function(&self.app.routes[route].function).is_some_and(|f| fortis_types::types::base_name(&f.ret).is_some_and(|n| matches!(n, "Page" | "Html") && self.vm.prog.type_def(n).is_some_and(|t| t.module == "fortis.web.ssr")))
    }

    /// The caller `authenticate_scoped` finds (R19; X-929, X-1417).
    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<Value, String> {
        self.authenticate_scoped(credentials).map(|(who, _)| who)
    }

    /// `authenticator.authenticateScoped(Credentials(headers: ...), now)` (R19; X-929, X-1417), the library's host
    /// authentication step: the caller and the scopes its credential holds, or the code of the failure it refused the
    /// request with; a session's caller holds no scopes. A handler's stop in it refuses the request as
    /// `runtime.defect`.
    fn authenticate_scoped(&mut self, credentials: &[(String, String)]) -> Result<(Value, Vec<String>), String> {
        #[cfg(feature = "data")]
        if self.session_config().is_some() {
            let json = fortis_runtime::sessions::caller().ok_or_else(|| "auth.missing".to_string())?;
            let mut ty = self.app.routes.iter().flat_map(|r| &r.params).find(|p| p.place == "who").map(|p| p.ty.clone());
            if ty.is_none() {
                for index in 0..self.app.routes.len() {
                    if let Ok(Some(rule)) = self.rule(index) {
                        if let Some(name) = self.method_of(&rule, "grantedTo") {
                            ty = self.vm.prog.function(&name).and_then(|f| f.params.get(1).map(|p| f.locals[p.local as usize].ty.clone()));
                            if ty.is_some() { break; }
                        }
                    }
                }
            }
            let ty = ty.ok_or_else(|| "auth.missing".to_string())?;
            return match self.vm.decode_json_text(&ty, &json, false) {
                Ok(v) if !v.is_failure() => Ok((v, Vec::new())), _ => Err("auth.malformed".into()),
            };
        }
        let Some(authenticator) = self.authenticator.clone() else { return Err("auth.missing".into()) };
        let Some(f) = self.method_of(&authenticator, "authenticateScoped") else { return Err("auth.missing".into()) };
        let now = self.now().map_err(|e| self.halted(e))?;
        let mut headers = crate::value::OrderedMap::default();
        for (k, v) in credentials {
            headers.insert(crate::value::Key::Str(k.clone()), Value::str(k), Value::str(v));
        }
        let request = Value::Obj(shared(Obj::new(Rc::from("Credentials"), vec![(Rc::from("headers"), Value::Map(shared(headers)))])));
        match self.invoke_on(&f, Some(authenticator), vec![("request".into(), request), ("now".into(), now)]) {
            Ok(v) if v.is_failure() => Err(failure_code(&v)),
            Ok(v) => authenticated(&v).ok_or_else(|| "runtime.defect".to_string()),
            Err(e) => Err(self.halted(e)),
        }
    }

    fn decode_upload(&mut self, route: usize, param: usize, body: &fortis_runtime::multipart::FormBody) -> Result<Value, fortis_runtime::json::Invalid> {
        let ty = &self.app.routes[route].params[param].ty;
        crate::web::decode_upload(self.vm.prog, ty, body).map_err(|_| fortis_runtime::json::Invalid { code: "codec.invalid", detail: "form schema".into() })
    }

    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<Value, fortis_runtime::json::Invalid> {
        let ty = &self.app.routes[route].params[param].ty;
        if self.form(route, param) {
            return crate::web::decode(self.vm.prog, ty, json).map_err(|_| fortis_runtime::json::Invalid { code: "codec.invalid", detail: "form schema".into() });
        }
        match self.vm.decode_param(ty, json, lenient) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err((code, detail))) => Err(fortis_runtime::json::Invalid { code, detail }),
            Err(_) => Err(fortis_runtime::json::Invalid { code: "codec.invalid", detail: "the value does not decode".into() }),
        }
    }

    fn granted(&mut self, route: usize, who: &Value) -> bool {
        let rule = match self.rule(route) {
            Ok(Some(r)) => r,
            _ => return false,
        };
        let Some(f) = self.method_of(&rule, "grantedTo") else { return false };
        let fi = match self.vm.func_index(&f) {
            Ok(i) => i,
            Err(_) => return false,
        };
        matches!(self.vm.call(fi, vec![("self".into(), rule), ("who".into(), who.clone())], &[]), Ok(Value::Bool(true)))
    }

    fn call(&mut self, route: usize, args: Vec<Arg<Value, Value>>, request_id: &str, template: &str) -> Result<Body, Failed> {
        let app = self.app;
        let r = &app.routes[route];
        let mut named = Vec::with_capacity(args.len());
        for (p, a) in r.params.iter().zip(args) {
            let v = match a {
                Arg::Context if p.place == "queue" => match (&self.jobs, p.job) {
                    (Some((id, _)), Some(job)) => queue_value(*id, job),
                    _ => return Err("runtime.defect".into()),
                },
                Arg::Context => {
                    let ctx = request_context(request_id, template);
                    let logger = matches!(fortis_types::types::strip(&p.ty), fortis_types::types::Type::Named(n) if n.name == "Logger");
                    if logger {
                        match ctx {
                            Value::Obj(o) => o.borrow().fields.iter().find(|(k, _)| &**k == "log").map(|(_, v)| v.clone()).unwrap_or(Value::Void),
                            other => other,
                        }
                    } else {
                        ctx
                    }
                }
                Arg::Who(w) => w,
                Arg::Value(v) => v,
                Arg::Absent => Value::Null,
            };
            named.push((p.name.clone(), v));
        }
        let mark = self.vm.held_guards.len();
        // each coerced parameter's coercion, in parameter order, before the handler's hooks and body, which then take
        // the coerced values; its failure is the binding's, never the handler's (LR 8.5; Platform 4.1)
        for (i, p) in r.params.iter().enumerate() {
            let Some(c) = &p.coercion else { continue };
            let v = std::mem::replace(&mut named[i].1, Value::Void);
            match self.invoke(&c.function, false, vec![(p.name.clone(), v)]) {
                Ok(v) if v.is_failure() => return Err(Failed::coerced(&p.name, failure_code(&v))),
                Ok(v) => named[i].1 = v,
                Err(Exit::Halt(Halt::Cancel)) => return Err("http.timeout".into()),
                Err(e) => {
                    self.vm.poison_guards(mark);
                    return Err(self.halted(e).into());
                }
            }
        }
        let result = self.invoke(&r.entry(), r.on_state, named).and_then(|v| {
            if !matches!(v, Value::Future(_)) { return Ok(v); }
            let previous = self.vm.sched.take();
            let task = std::mem::replace(&mut self.vm.task, 0);
            let scheduler = self.vm.sched();
            {
                let mut st = scheduler.lock();
                st.request_clock = Some(fortis_runtime::request_limits::TaskClock::new(fortis_runtime::request_limits::deadline()));
                st.tasks[0].name = "request".into();
            }
            let mut result = self.vm.await_value(v);
            // the tasks the handler detached run on the request's executor under the host supervisor, as natively:
            // each completes or, past the request's deadline, is cancelled, and the supervisor writes its
            // `task-completion` record before the request ends (Platform 4.1; X-1154, D-1834)
            if matches!(result, Ok(_) | Err(Exit::Halt(Halt::Cancel))) {
                if let Err(e) = self.vm.drain_detached_tasks(false) {
                    result = Err(e);
                }
            }
            scheduler.shutdown();
            self.vm.sched = previous;
            self.vm.task = task;
            result
        });
        match result {
            Err(Exit::Halt(Halt::Cancel)) => Err("http.timeout".into()),
            Ok(v) if v.is_failure() => {
                if let Some(variant) = r.fallback.as_ref().filter(|_| !r.failures.iter().any(|(code, _)| code == &failure_code(&v))) {
                    self.vm.emit_report(&v, "report");
                    let status = r.responses.iter().find(|(n, _)| n == variant).map_or(500, |(_, s)| *s);
                    Ok(fortis_runtime::dispatch::fallback_body(variant, status, &failure_code(&v), request_id))
                } else { Err(failure_code(&v).into()) }
            }
            Ok(v) => self.body(route, v).map_err(|e| self.halted(e).into()),
            Err(e) => {
                // the stopped task never drops its guards (X-952)
                self.vm.poison_guards(mark);
                Err(self.halted(e).into())
            }
        }
    }

    fn run_job(&mut self, job: usize, run: &fortis_runtime::jobs::Run) -> (Option<String>, bool) {
        let app = self.app;
        let j = &app.jobs[job];
        let mut named = Vec::with_capacity(j.params.len());
        for p in &j.params {
            let v = match p.place.as_str() {
                "payload" => match self.vm.decode_param(&p.ty, run.payload.as_deref().unwrap_or("null"), false) {
                    Ok(Ok(v)) => v,
                    _ => {
                        fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("jobs: the payload of {} did not decode", j.name));
                        return (Some(fortis_runtime::jobs::DEFECT.into()), true);
                    }
                },
                "task" => task_context(&run.id, &j.name, run.attempt),
                _ => match (&self.jobs, p.job) {
                    (Some((id, _)), Some(k)) => queue_value(*id, k),
                    _ => return (Some(fortis_runtime::jobs::DEFECT.into()), true),
                },
            };
            named.push((p.name.clone(), v));
        }
        let mark = self.vm.held_guards.len();
        let result = self.invoke(&j.function, j.on_state, named).and_then(|v| {
            if !matches!(v, Value::Future(_)) { return Ok(v); }
            // an async run's future is its task on the cooperative executor, as an async handler's is (X-1117)
            let previous = self.vm.sched.take();
            let task = std::mem::replace(&mut self.vm.task, 0);
            let scheduler = self.vm.sched();
            {
                let mut st = scheduler.lock();
                st.request_clock = Some(fortis_runtime::request_limits::TaskClock::new(fortis_runtime::request_limits::deadline()));
                st.tasks[0].name = "job".into();
            }
            let mut result = self.vm.await_value(v);
            if matches!(result, Ok(_) | Err(Exit::Halt(Halt::Cancel))) {
                if let Err(e) = self.vm.drain_detached_tasks(false) {
                    result = Err(e);
                }
            }
            scheduler.shutdown();
            self.vm.sched = previous;
            self.vm.task = task;
            result
        });
        match result {
            Err(Exit::Halt(Halt::Cancel)) => (Some(fortis_runtime::jobs::TIMEOUT.into()), false),
            Ok(v) if v.is_failure() => (Some(failure_code(&v)), false),
            Ok(_) => (None, false),
            Err(e) => {
                self.vm.poison_guards(mark);
                let why = match e {
                    Exit::Halt(Halt::Defect(k)) => format!("defect: {k}"),
                    Exit::Halt(Halt::Dynamic(m)) => format!("dynamic: {m}"),
                    other => format!("{other:?}"),
                };
                fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, &format!("jobs: a run of {} stopped ({why})", j.name));
                (Some(fortis_runtime::jobs::DEFECT.into()), true)
            }
        }
    }

    fn ready(&mut self) -> bool {
        let app = self.app;
        for (f, on_state) in &app.readiness {
            match self.invoke(f, *on_state, vec![]) {
                Ok(Value::Bool(true)) => {}
                _ => return false,
            }
        }
        true
    }

    fn now_ns(&mut self) -> i128 {
        clock_ns()
    }
}

#[cfg(feature = "http")]
fn clock_ns() -> i128 {
    fortis_runtime::relay::now_ns()
}

#[cfg(not(feature = "http"))]
fn clock_ns() -> i128 {
    0
}

/// `request.log.info(message, field: value, ...)` (R11, MM-RID): one `log` record carrying the request's ID and route,
/// on the diagnostic plane, as the host writes its access records.
pub fn logger_record(vm: &mut Vm, name: &str, vals: Vec<(String, Value)>) -> R<Value> {
    let level = name.rsplit('.').next().unwrap_or("info").to_string();
    let mut vals = vals.into_iter().map(|(k, v)| (k, v.deref()));
    // a request's logger names its ID and route; a run's (Platform 5.5) its job and run ID
    let (request, route, job) = match vals.next() {
        Some((_, Value::Obj(o))) => {
            let o = o.borrow();
            let field = |k: &str| o.fields.iter().find(|(f, _)| &**f == k).map(|(_, v)| crate::value::display(v));
            match field("job") {
                Some(job) => (field("run").unwrap_or_default(), String::new(), Some(job)),
                None => (field("request").unwrap_or_default(), field("route").unwrap_or_default(), None),
            }
        }
        _ => return dynamic("a Logger call without its logger"),
    };
    let message = vals.next().map(|(_, v)| crate::value::display(&v)).unwrap_or_default();
    let mut fields: Vec<(String, String)> = Vec::new();
    for (k, v) in vals {
        let canonical = crate::codec::to_text(vm.prog, &v)?;
        fields.push((k, crate::intrinsics::field_text(canonical)));
    }
    let function = vm.stack.last().map(|n| n.split('#').next().unwrap_or("").to_string()).unwrap_or_else(|| "main".into());
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (json, text) = match &job {
        Some(job) => fortis_runtime::records::job_log(&level, &message, &function, &refs, job, Some(&request)),
        None => fortis_runtime::records::request_log(&level, &message, &function, &refs, &request, &route),
    };
    fortis_runtime::records::write(&json, &text);
    Ok(Value::Void)
}

/// `fortis.runtime`'s `serve` and `start` (Platform 2.3): (network, clock, port, tls, authenticate, state,
/// shutdownDeadline). Without the `http` feature the VM has no host, and refuses loudly (X-931).
pub fn intrinsic(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
    host::intrinsic(vm, name, a)
}

/// `fortis.runtime`'s `Tls.load` (X-942): what an HTTPS listener presents.
pub fn tls_load(a: &[Value]) -> R<Value> {
    host::tls_load(a)
}

#[cfg(not(feature = "http"))]
mod host {
    use super::*;

    pub fn intrinsic(_vm: &mut Vm, name: &str, _a: &[Value]) -> R<Value> {
        dynamic(format!("`{name}`: this VM was built without the `http` feature, so it cannot serve an HTTP program (build fortisc with its default features)"))
    }

    pub fn tls_load(_a: &[Value]) -> R<Value> {
        intrinsic_refused("Tls.load")
    }

    fn intrinsic_refused(name: &str) -> R<Value> {
        dynamic(format!("`{name}`: this VM was built without the `http` feature, so it cannot serve an HTTP program (build fortisc with its default features)"))
    }

    pub fn stop(_vm: &mut Vm, _id: i128) {}

    pub fn jobs_intrinsic(_vm: &mut Vm, name: &str, _a: &[Value]) -> R<Value> {
        intrinsic_refused(name)
    }

    /// Without a host there is no turn to give.
    pub struct Outside;

    pub fn outside(_vm: &Vm) -> Outside {
        Outside
    }
}

#[cfg(feature = "http")]
mod host {
    use super::*;
    use crate::intrinsics::failure;
    use fortis_runtime::lifecycle::{DEADLINE, PORT_UNAVAILABLE};
    use fortis_runtime::relay;
    use fortis_runtime::server::{Running, Settings, Stopped};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::Duration;

    /// What a started server's evaluator wrote, handed to the program when the server stops (D-1152).
    pub struct Drained {
        reports: Vec<crate::machine::Record>,
        failure_lines: Vec<String>,
        out: Vec<String>,
    }

    /// A started server's jobs (Platform 5.5; X-1410): its runner, and the program's way to ask the evaluator to run
    /// them (`runJobs()`, `advance(by:)`).
    type StartedJobs = Option<(Arc<fortis_runtime::jobs::Runner>, Arc<relay::Remote>)>;

    /// The servers `start` started, by the id their `RunningServer` value holds: destroying the value stops one.
    #[allow(clippy::type_complexity)]
    fn running() -> &'static Mutex<HashMap<i128, (Running, std::thread::JoinHandle<Drained>, StartedJobs)>> {
        static R: OnceLock<Mutex<HashMap<i128, (Running, std::thread::JoinHandle<Drained>, StartedJobs)>>> = OnceLock::new();
        R.get_or_init(Default::default)
    }

    /// The runners of the servers alive, by the id their `Queue` values name (X-1410).
    pub fn runners() -> &'static Mutex<HashMap<i128, Arc<fortis_runtime::jobs::Runner>>> {
        static R: OnceLock<Mutex<HashMap<i128, Arc<fortis_runtime::jobs::Runner>>>> = OnceLock::new();
        R.get_or_init(Default::default)
    }

    /// The jobs of the application's head as the runner takes them.
    fn job_specs(app: &HttpApp) -> Vec<fortis_runtime::jobs::Spec> {
        app.jobs
            .iter()
            .map(|j| fortis_runtime::jobs::Spec {
                name: j.name.clone(),
                schedule: j.kind == "schedule",
                attempts: j.attempts.max(1),
                backoff_ns: j.backoff_ns as i128,
                max_backoff_ns: j.max_backoff_ns as i128,
                timeout_ns: j.timeout_ns.map(|t| t as i128),
                concurrency: j.concurrency.max(1) as usize,
                queue: j.queue as usize,
                every_ns: j.every_ns.map(|e| e as i128),
                cron: j.cron.clone(),
            })
            .collect()
    }

    /// `queue.enqueue(payload)` (X-1410): the payload's canonical wire text into its job's queue at once; fails
    /// `job.full` or `job.stopping`.
    pub fn enqueue(vm: &mut Vm, queue: &Value, payload: &Value) -> R<Value> {
        let field = |k: &str| match queue.deref() {
            Value::Obj(o) => o.borrow().fields.iter().find(|(f, _)| &**f == k).map(|(_, v)| v.clone()),
            _ => None,
        };
        let (Some(Value::Int(id)), Some(Value::Int(job))) = (field("runner"), field("job")) else { return dynamic("Queue.enqueue of a queue the host did not mint") };
        // the payload's JSON wire text (Platform 4.5), which the run decodes by its job's payload type
        let text = crate::codec::to_json(vm.prog, &payload.deref())?;
        let runner = runners().lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned();
        Ok(match runner.map(|r| r.enqueue(job as usize, Some(text), fortis_runtime::tracing::capture())) {
            Some(Ok(())) => Value::Void,
            Some(Err(code)) => failure(code, vec![]),
            None => failure(fortis_runtime::jobs::STOPPING, vec![]),
        })
    }

    /// `server.runJobs()` (`by` None) and `server.advance(by:)` (X-1410): the evaluator of the started server runs what
    /// is due, while the program gives up its turn; what ran, as the kit's `JobRun` values.
    pub fn drive(vm: &mut Vm, server: &Value, by: Option<i128>) -> R<Value> {
        let id = match server.deref() {
            Value::Obj(o) => o.borrow().fields.iter().find(|(k, _)| &**k == "server").map(|(_, v)| v.clone()),
            _ => None,
        };
        let Some(Value::Int(id)) = id else { return dynamic("runJobs of a non-server") };
        let jobs = running().lock().unwrap_or_else(|e| e.into_inner()).get(&id).and_then(|(_, _, j)| j.clone());
        let Some((runner, remote)) = jobs else { return Ok(Value::list(vec![])) };
        let ran = {
            let _outside = outside(vm);
            remote.drive(runner, by)
        };
        match ran {
            Ok(reports) => Ok(Value::list(reports.iter().map(|r| job_run(vm.prog, r)).collect())),
            Err(code) => Ok(failure(code, vec![])),
        }
    }

    /// A run's step as the kit's `JobRun`: the job's name, the attempt, its `JobOutcome` and the failure's code.
    fn job_run(prog: &Program, r: &fortis_runtime::jobs::Report) -> Value {
        let named = |n: &str| prog.types.iter().find(|t| t.name == n || t.name.rsplit("::").next() == Some(n)).map_or(Rc::from(n), |t| Rc::from(t.name.as_str()));
        let variant = match r.outcome {
            "succeeded" => "Succeeded",
            "retrying" => "Retrying",
            "failed" => "Failed",
            _ => "Skipped",
        };
        let outcome = Value::Enum(Rc::new(crate::value::EnumVal { ty: named("JobOutcome"), variant: Rc::from(variant), fields: vec![] }));
        Value::Obj(shared(Obj::new(
            named("JobRun"),
            vec![(Rc::from("job"), Value::str(&r.name)), (Rc::from("attempt"), Value::Int(r.attempt as i128)), (Rc::from("outcome"), outcome), (Rc::from("code"), r.code.as_deref().map_or(Value::Null, Value::str))],
        )))
    }

    /// One evaluation at a time (Platform 2.3, LR 12.7; D-1153), as the interpreter's baton and native code's pump
    /// give: a started server's handlers run on an evaluator thread with a VM of their own, over values they share with
    /// the program behind locks that do not wait, so the program and the evaluators take turns. The program holds the
    /// turn from `start` on and gives it up only inside a client request and while a server stops; an evaluator holds
    /// it for each question it answers, and gives it up during a handler's own client request, so another server can
    /// answer that one. The program takes the turn back only when no question is part-way, so what it reads next is
    /// what a finished handler left. Every wait here ends: a question ends when its handler does (a defect or a panic
    /// included, by `Question`'s drop), a handler's client request ends by its own deadline, and no wait holds the turn.
    pub struct Turn {
        state: Mutex<TurnState>,
        free: std::sync::Condvar,
    }

    #[derive(Default)]
    struct TurnState {
        program: bool,
        /// the program is waiting for the turn: no new question begins, so a busy server cannot starve it
        wanted: bool,
        /// an evaluator is evaluating
        running: bool,
        /// questions begun and not ended, a handler in its own client request among them
        part_way: usize,
    }

    impl Turn {
        fn new() -> Turn {
            Turn { state: Mutex::new(TurnState::default()), free: std::sync::Condvar::new() }
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, TurnState> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn wait<'a>(&self, s: std::sync::MutexGuard<'a, TurnState>) -> std::sync::MutexGuard<'a, TurnState> {
            self.free.wait(s).unwrap_or_else(|e| e.into_inner())
        }

        fn program_takes(&self) {
            let mut s = self.lock();
            s.wanted = true;
            while s.part_way > 0 {
                s = self.wait(s);
            }
            s.wanted = false;
            s.program = true;
            self.free.notify_all();
        }

        fn program_gives(&self) {
            self.lock().program = false;
            self.free.notify_all();
        }

        fn question_begins(&self) {
            let mut s = self.lock();
            while s.program || s.wanted || s.running {
                s = self.wait(s);
            }
            s.running = true;
            s.part_way += 1;
        }

        fn question_ends(&self) {
            let mut s = self.lock();
            s.running = false;
            s.part_way -= 1;
            self.free.notify_all();
        }

        /// A handler goes into its own client request: its question stays part-way, so the program still waits.
        fn handler_gives(&self) {
            self.lock().running = false;
            self.free.notify_all();
        }

        /// The handler's client request ended. The program cannot hold the turn (its question is part-way), so this
        /// waits only for another evaluator, which gives way at its next client request or at its question's end.
        fn handler_takes(&self) {
            let mut s = self.lock();
            while s.running {
                s = self.wait(s);
            }
            s.running = true;
        }
    }

    /// One question an evaluator answers: the turn is held for it and given back when it ends, however it ends.
    struct Question(Arc<Turn>);

    impl Question {
        fn begin(turn: &Arc<Turn>) -> Question {
            turn.question_begins();
            Question(turn.clone())
        }
    }

    impl Drop for Question {
        fn drop(&mut self) {
            self.0.question_ends();
        }
    }

    /// Each program's turn and each evaluator's, by the address of the program its VM runs, with whether it is an
    /// evaluator's. A program with no started server has none, and nothing here waits for it.
    fn turns() -> &'static Mutex<HashMap<usize, (Arc<Turn>, bool)>> {
        static T: OnceLock<Mutex<HashMap<usize, (Arc<Turn>, bool)>>> = OnceLock::new();
        T.get_or_init(Default::default)
    }

    fn turn_of(vm: &Vm) -> Option<(Arc<Turn>, bool)> {
        turns().lock().unwrap_or_else(|e| e.into_inner()).get(&(std::ptr::from_ref(vm.prog) as usize)).cloned()
    }

    /// The VM's turn given up until this is dropped: around a client request and a server's stop.
    pub struct Outside(Option<(Arc<Turn>, bool)>);

    pub fn outside(vm: &Vm) -> Outside {
        let held = turn_of(vm);
        if let Some((turn, evaluator)) = &held {
            if *evaluator {
                turn.handler_gives();
            } else {
                turn.program_gives();
            }
        }
        Outside(held)
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            if let Some((turn, evaluator)) = &self.0 {
                if *evaluator {
                    turn.handler_takes();
                } else {
                    turn.program_takes();
                }
            }
        }
    }

    /// An optional argument's value: None for `null`.
    fn given(v: &Value) -> Option<Value> {
        match v.deref() {
            Value::Null | Value::Void => None,
            Value::Present(inner) => Some((*inner).clone()),
            other => Some(other),
        }
    }

    /// The id of the configuration a `Tls` value names.
    fn tls_id(v: &Value) -> Option<u64> {
        match v.deref() {
            Value::Obj(o) => match o.borrow().fields.iter().find(|(k, _)| &**k == "id").map(|(_, v)| v.clone()) {
                Some(Value::Int(id)) => u64::try_from(id).ok(),
                _ => None,
            },
            _ => None,
        }
    }

    /// `Tls.load(files, certificate, key)` (X-942): both files read through the `FileSystem` (its root and its
    /// failures), then fortis-runtime's `tls::identity`; the value names the configuration the runtime keeps, so the
    /// key is never a value of the program.
    pub fn tls_load(a: &[Value]) -> R<Value> {
        let c = match a.first().map(Value::deref) {
            Some(Value::Cap(c)) => c,
            _ => return dynamic("Tls.load without a FileSystem"),
        };
        let mut texts = Vec::new();
        for v in a.iter().skip(1).take(2) {
            let p = match v.deref() {
                Value::Path(p) => p,
                _ => return dynamic("Tls.load expects Paths"),
            };
            // read below the root without following a link, as every FileSystem read is (D-1305)
            use fortis_runtime::test_capabilities::{self as confine, Refusal};
            let pv = || vec![("path", Value::Path(p.clone()))];
            let root = match c.state.borrow().get("root") {
                Some(Value::Str(r)) => r.to_string(),
                _ => return Ok(failure("fs.outside_root", pv())),
            };
            let mut file = match confine::open_read(std::path::Path::new(&root), &p) {
                Ok(f) => f,
                Err(Refusal::Outside) => return Ok(failure("fs.outside_root", pv())),
                Err(Refusal::NotFound) => return Ok(failure("fs.not_found", pv())),
                Err(Refusal::NotAFile) => return Ok(failure("fs.not_a_file", pv())),
                Err(Refusal::Unsupported) => return dynamic(confine::UNSUPPORTED),
            };
            let mut bytes = Vec::new();
            let _ = std::io::Read::read_to_end(&mut file, &mut bytes);
            texts.push(bytes);
        }
        Ok(match fortis_runtime::tls::identity(&texts[0], &texts[1]) {
            Ok(config) => {
                let id = fortis_runtime::tls::keep(config) as i128;
                Value::Obj(shared(Obj::new(Rc::from("Tls"), vec![(Rc::from("id"), Value::Int(id))])))
            }
            Err(code) => failure(code, vec![]),
        })
    }

    pub fn stop(vm: &mut Vm, id: i128) {
        let entry = running().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        if let Some((r, evaluator, jobs)) = entry {
            // the program's way to the evaluator goes, so its questions end once the server has stopped (X-1410)
            drop(jobs);
            let outside_while_it_stops = outside(vm);
            if let Ok(Stopped::Deadline(unfinished)) = r.stop() {
                // the deadline passed with a request still running: no join and no turn taken back, since the handler
                // may never end; what the VM holds of the program's output goes first, for the VM writes it at the
                // end of a run (X-960)
                let _ = &outside_while_it_stops;
                vm.flush_failures();
                for line in &vm.out {
                    fortis_runtime::output::line(fortis_runtime::output::Stream::Stdout, line);
                }
                for line in &vm.failure_lines {
                    fortis_runtime::output::line(fortis_runtime::output::Stream::Stderr, line);
                }
                fortis_runtime::lifecycle::end_at_stop_deadline(unfinished.len());
            }
            let drained = evaluator.join();
            drop(outside_while_it_stops);
            // what its handlers wrote is the program's now (D-1152)
            if let Ok(d) = drained {
                vm.reports.extend(d.reports);
                vm.failure_lines.extend(d.failure_lines);
                vm.out.extend(d.out);
            }
        }
    }

    pub fn jobs_intrinsic(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Void);
        match name {
            "Queue.enqueue" => enqueue(vm, &arg(0), &arg(1)),
            "RunningServer.runJobs" => drive(vm, &arg(0), None),
            _ => match arg(1).deref() {
                Value::Dur(ns) => drive(vm, &arg(0), Some(ns as i128)),
                _ => dynamic("advance without a duration"),
            },
        }
    }

    pub fn intrinsic(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
        if a.len() != 10 {
            return dynamic(format!("`{name}` takes the host's ten arguments"));
        }
        let prog: &Program = vm.prog;
        // the application whose `run` or `start` makes the call (D-2401)
        let caller = vm.serving_from.take().map(|f| prog.functions[f].name.as_str()).unwrap_or("");
        let held = match a[5].deref() {
            Value::Obj(o) => Some(o.borrow().ty.to_string()),
            _ => None,
        };
        let Some((which, app)) = prog.application_for(caller, held.as_deref()) else { return dynamic("the program has no application head to serve") };
        let port = a[2].as_int().unwrap_or(0);
        let deadline = match a[6].deref() {
            Value::Dur(ns) => Duration::from_nanos(ns.max(0) as u64),
            _ => Duration::from_secs(30),
        };
        let state = a[5].deref();
        let (authenticator, clock) = (given(&a[4]), given(&a[1]));
        let mut settings = Settings::new(port as u16, deadline);
        // where it listens (X-950): the call's address, loopback for a test's `Network`
        let loopback = matches!(a[0].deref(), Value::Cap(c) if matches!(c.state.borrow().get("loopback"), Some(Value::Bool(true))));
        // the hosts it was narrowed to, which a started server's client keeps (X-1359); serving does not read them
        let hosts = crate::intrinsics::hosts_value(crate::intrinsics::network_hosts(&a[0])?.as_ref());
        let named = match a.get(9).map(Value::deref) {
            Some(Value::Str(s)) | Some(Value::Scalar(s)) => s.to_string(),
            _ => "127.0.0.1".to_string(),
        };
        settings.address = match fortis_runtime::server::listen_address(loopback, &named) {
            Some(addr) => addr,
            None => return Ok(failure(PORT_UNAVAILABLE, vec![("port", Value::Int(port))])),
        };
        // HTTPS (X-942): the configuration `Tls.load` kept
        settings.tls = given(&a[3]).and_then(|t| tls_id(&t)).and_then(fortis_runtime::tls::kept_config);
        let secure = settings.tls.is_some();
        settings.authenticator = authenticator.is_some();
        // the files of the head's `files:` (Platform 4.2; X-1366), which the command read before the program started
        if let Some(f) = &app.files {
            let Some(read) = &f.local.read else { return dynamic(format!("`{name}`: the folder of `files:` was not read before the program started")) };
            let file = |(path, digest, start, length): &(String, String, usize, usize)| fortis_runtime::files::File { path: path.clone(), digest: digest.clone(), start: *start, length: *length };
            match fortis_runtime::files::Table::new(read.files.iter().map(file), fortis_runtime::files::Content::Shared(read.content.clone())) {
                Ok(table) => settings.files = Some(Arc::new(table)),
                Err(why) => return dynamic(format!("`{name}`: {why}")),
            }
        }
        let field = |v: &Value, name: &str| match v.deref() { Value::Obj(o) => o.borrow().fields.iter().find(|(k,_)| &**k == name).map(|(_,v)| v.deref()), _ => None };
        let duration = |v: Option<Value>| match v.and_then(|v| given(&v)) { Some(Value::Dur(n)) => Some(n.max(0) as u64), _ => None };
        if let Some(limits) = given(&a[7]) {
            settings.request_limits.body_bytes = field(&limits,"bodyBytes").and_then(|v| v.as_int()).map(|n| n as usize);
            settings.request_limits.file_bytes = field(&limits,"fileBytes").and_then(|v| given(&v)).and_then(|v| v.as_int()).map(|n| n as usize);
            settings.request_limits.timeout_ns = duration(field(&limits,"timeout"));
            if let Some(r) = field(&limits,"rate").and_then(|v| given(&v)) {
                settings.request_limits.rate = Some(fortis_runtime::request_limits::Rate { requests: field(&r,"requests").and_then(|v| v.as_int()).unwrap_or(1) as u32, per_ns: duration(field(&r,"per")).unwrap_or(1) });
            }
        }
        if !settings.request_limits.valid() { return Ok(failure("runtime.bad_limits",vec![])) }
        let proxies = match a[8].deref() { Value::List(l) => l.borrow().iter().map(crate::value::display).collect::<Vec<_>>(), _ => vec![] };
        settings.trusted_proxies = match proxies.iter().map(|s| fortis_runtime::request_limits::Cidr::parse(s)).collect::<Option<Vec<_>>>() { Some(p) => p, None => return Ok(failure("runtime.bad_proxy", vec![])) };
        if let Err(code) = fortis_runtime::tracing::configure(&app.name) { return Ok(failure(code, vec![])); }

        let metrics: fortis_runtime::server::Metrics = Arc::new(fortis_runtime::metrics::registry());
        // the head's jobs (Platform 5.5; X-1410): a started server's wait for its test, in job time from the clock's
        // `now()`; a served one's run on the host's own workers, on the clock's time
        let jobs = if app.jobs.is_empty() {
            None
        } else {
            let now = match clock.clone().map(|c| crate::intrinsics::call(vm, "Clock.now", vec![c])) {
                Some(Ok(Value::Time(ns))) => ns as i128,
                _ => fortis_runtime::jobs::wall_ns(),
            };
            let runner = Arc::new(fortis_runtime::jobs::Runner::new(job_specs(app), now, name == "start", fortis_runtime::jobs::fresh_ids()).with_gauges(fortis_runtime::jobs::gauges_into(metrics.clone())));
            static NEXT_RUNNER: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
            let id = NEXT_RUNNER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as i128;
            runners().lock().unwrap_or_else(|e| e.into_inner()).insert(id, runner.clone());
            settings.jobs = Some(runner.clone());
            Some((id, runner))
        };
        if name == "serve" {
            // while it serves, a handler's failure record is written when it is reported, as `start`'s evaluator writes
            // it (D-1860)
            let streaming = vm.stream_failures;
            vm.stream_failures = streaming || (matches!(vm.host, crate::Host::Kept) && crate::streamed::enabled());
            let mut h = VmHandlers::new(vm, app, state, authenticator, clock);
            h.jobs = jobs.clone();
            let served = relay::serve_here(&mut h, routes(prog, app), metrics, settings, relay::stderr_recorder());
            h.vm.stream_failures = streaming;
            if let Some((id, _)) = &jobs {
                runners().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
            }
            let owned = h.take_owned();
            drop(h);
            return Ok(match served {
                Ok(Stopped::Clean) => {
                    destroy_owned(vm, owned)?;
                    Value::Void
                }
                // a request still running at the deadline reads the state: it is not destroyed under it, and the
                // process exits 1 (R4, DQ7; X-933), as the interpreter releases it
                Ok(Stopped::Deadline(unfinished)) => failure(DEADLINE, vec![("requests", Value::Int(unfinished.len() as i128))]),
                Err(_) => {
                    fortis_runtime::tracing::flush(Duration::ZERO);
                    destroy_owned(vm, owned)?;
                    failure(PORT_UNAVAILABLE, vec![("port", Value::Int(port))])
                }
            });
        }
        // `start` (R13): a started server, on the address above; its handlers run on an evaluator thread of their own
        // with a VM over the same program, so the test's code goes on while the server answers
        settings.signals = false;
        let (server, calls, remote) = match relay::start_relay_with(routes(prog, app), metrics, settings, relay::stderr_recorder()) {
            Ok(x) => x,
            Err(_) => {
                fortis_runtime::tracing::flush(Duration::ZERO);
                if let Some((id, _)) = &jobs {
                    runners().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                }
                return Ok(failure(PORT_UNAVAILABLE, vec![("port", Value::Int(port))]));
            }
        };
        let started_jobs: StartedJobs = jobs.as_ref().map(|(_, r)| (r.clone(), Arc::new(remote)));
        let evaluator_jobs = jobs.clone();
        let program = Arc::new(prog.clone());
        let file = vm.file.clone();
        let decl_files = vm.decl_files.clone();
        // the handlers write their console lines and records where the program writes its own (X-1296)
        let host = vm.host.clone();
        // the program holds the turn from here on, and this server's evaluator shares it (D-1153)
        let turn = {
            let mut turns = turns().lock().unwrap_or_else(|e| e.into_inner());
            let (turn, evaluator) = turns.entry(std::ptr::from_ref(vm.prog) as usize).or_insert_with(|| (Arc::new(Turn::new()), false)).clone();
            turns.insert(Arc::as_ptr(&program) as usize, (turn.clone(), true));
            drop(turns);
            if !evaluator {
                turn.program_takes();
            }
            turn
        };
        let evaluator = std::thread::Builder::new().name("fortis-vm-host".into()).stack_size(crate::stack_for(&program).max(crate::RUN_STACK)).spawn(move || {
            let mut evm = Vm::new(&program, &file);
            evm.decl_files = decl_files;
            // a handler's failure record is written when it is reported, also under the harness's kept host, which
            // writes the rest when the program ends: a service's operator sees it while the service runs (D-1860)
            evm.stream_failures = matches!(host, crate::Host::Kept) && crate::streamed::enabled();
            evm.host = host;
            let app = program.applications().nth(which).expect("the route table");
            let mut h = VmHandlers::new(&mut evm, app, state, authenticator, clock);
            h.jobs = evaluator_jobs.clone();
            let mut callers = relay::Callers::default();
            while let Ok(c) = calls.recv() {
                let _question = Question::begin(&turn);
                relay::answer(&mut h, &mut callers, c);
            }
            // the server has stopped (its relay closed): what it served with, which it owned, goes with it, on the
            // VM that ran its handlers, before `stop` returns (Platform 2.3, X-932; D-1125)
            let owned = h.take_owned();
            drop(h);
            {
                let _question = Question::begin(&turn);
                if let Err(e) = destroy_owned(&mut evm, owned) {
                    eprintln!("http: the state's cleanup stopped ({e:?})");
                }
            }
            turns().lock().unwrap_or_else(|e| e.into_inner()).remove(&(Arc::as_ptr(&program) as usize));
            if let Some((id, _)) = &evaluator_jobs {
                runners().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
            }
            evm.flush_failures();
            Drained { reports: std::mem::take(&mut evm.reports), failure_lines: std::mem::take(&mut evm.failure_lines), out: std::mem::take(&mut evm.out) }
        });
        let evaluator = match evaluator {
            Ok(t) => t,
            Err(e) => return dynamic(format!("the server's evaluator could not start: {e}")),
        };
        static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as i128;
        let bound = server.port() as i128;
        running().lock().unwrap_or_else(|e| e.into_inner()).insert(id, (server, evaluator, started_jobs));
        Ok(Value::Obj(shared(Obj::new(Rc::from("RunningServer"), vec![(Rc::from("server"), Value::Int(id)), (Rc::from("port"), Value::Int(bound)), (Rc::from("tls"), Value::Bool(secure)), (Rc::from("hosts"), hosts)]))))
    }
}

/// What a stopped server served with, destroyed in the interpreter's order: the state (its `cleanup` runs), then the
/// authenticator (Platform 2.3, R13; D-1125).
pub fn destroy_owned(vm: &mut Vm, owned: (Value, Option<Value>)) -> R<()> {
    let (state, authenticator) = owned;
    let first = vm.destroy(state);
    if let Some(a) = authenticator {
        vm.destroy(a)?;
    }
    first
}

/// A `RunningServer` value is destroyed: its server stops (Platform 2.3).
pub fn stop_running(vm: &mut Vm, o: &Obj) {
    if let Some((_, Value::Int(id))) = o.fields.iter().find(|(k, _)| &**k == "server") {
        host::stop(vm, *id);
    }
}

/// The VM's turn given up while it waits on a client request (D-1153).
pub use host::outside;

/// `Queue.enqueue`, `RunningServer.runJobs` and `RunningServer.advance` (Platform 5.5; X-1410).
pub fn jobs_intrinsic(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
    host::jobs_intrinsic(vm, name, a)
}
