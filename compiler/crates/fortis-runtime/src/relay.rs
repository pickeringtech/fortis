//! The program's thread as the host's `Handlers` (v0.3 R1, R5; X-923), for the VM and native code. The host
//! (`server`) runs each request on a worker thread of its pool and asks that worker's `Handlers` to decode a
//! parameter, call the handler and run the readiness checks. A program's values live on the thread that runs it (a
//! native program's are not `Send`), so each worker's handlers are a `Remote` that relays every question to the
//! program's thread over a channel and waits for the answer, and that thread answers them one at a time with the
//! backend's own `Handlers`: one request evaluates at a time, as the interpreter evaluates under its baton
//! (interpreter/server.py), while admission, the pool's bound, `/health` and shutdown stay the host's.
//!
//! A decoded value never crosses threads: a parameter is decoded on the program's thread when the dispatcher asks,
//! which answers whether it decodes (a 422 problem when not), and again from the same JSON text when the handler is
//! called. Decoding is a function of the text and the type, so both give the same value. A request's caller (R19;
//! X-929) does not cross either: the program's thread keeps the value its authenticator gave, and the worker holds a
//! `Caller`, a handle naming it, which the rule's question and the handler's call send back; the program's thread
//! forgets the value once the worker drops the handle, whichever way the request ends.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::dispatch::{Arg, Body, Failed, Handlers, Route};
use crate::json::Invalid;
use crate::server::{self, Backend, Metrics, Running, Settings, Stopped};

/// The failure code of a call the program's thread can no longer answer (it has stopped).
pub const GONE: &str = "runtime.program_stopped";

/// A parameter as it crosses to the program's thread: the JSON text the program decoded once to check it.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub json: String,
    pub lenient: bool,
    /// an upload form's body, which the program's thread decodes when the handler is called (X-1408)
    pub upload: Option<crate::multipart::FormBody>,
}

/// A request's caller as a worker holds it: the handle of the value the program's thread keeps. Dropping it tells
/// the program's thread to forget the value.
#[derive(Debug)]
pub struct Caller {
    id: u64,
    tx: mpsc::Sender<Call>,
}

impl Drop for Caller {
    fn drop(&mut self) {
        let _ = self.tx.send(Call::Forget(self.id));
    }
}

/// A question a worker asks the program's thread, with the channel its answer comes back on.
pub enum Call {
    WithDeadline { deadline: Option<Instant>, call: Box<Call> },
    IdentityKey { caller: u64, reply: mpsc::Sender<String> },
    Trace { context: Option<crate::tracing::Context>, call: Box<Call> },
    Page { route: usize, reply: mpsc::Sender<bool> },
    Form { route: usize, param: usize, reply: mpsc::Sender<bool> },
    BodyLimit { route: usize, reply: mpsc::Sender<usize> },
    #[cfg(feature = "data")]
    PrepareSession { req: crate::dispatch::Request, reply: mpsc::Sender<crate::sessions::Context> },
    PageEndpoint { route: usize, reply: mpsc::Sender<bool> },
    /// the authenticator's caller for a request's credentials: the handle's id and the scopes the credential holds
    /// (X-1417), or the failure's code
    Authenticate { #[cfg(feature = "data")] session: crate::sessions::Context, credentials: Vec<(String, String)>, reply: mpsc::Sender<Result<(u64, Vec<String>), String>> },
    Decode { route: usize, param: usize, json: String, lenient: bool, reply: mpsc::Sender<Result<(), Invalid>> },
    /// the route's `auth:` rule's `grantedTo` the held caller
    Granted { route: usize, caller: u64, reply: mpsc::Sender<bool> },
    /// a handler's call, with the request's session and the request `fortis.security.openid` reads (X-1418)
    Call { #[cfg(feature = "data")] session: crate::sessions::Context, #[cfg(feature = "data")] signin: crate::openid::Context, route: usize, args: Vec<Arg<Decoded, Caller>>, request_id: String, template: String, started: Arc<AtomicBool>, reply: mpsc::Sender<Result<Body, Failed>> },
    Ready { reply: mpsc::Sender<bool> },
    /// one attempt of a run of a job (Platform 5.5; X-1410): the failure's code or None, and whether it was a defect
    RunJob { job: usize, run: crate::jobs::Run, reply: mpsc::Sender<(Option<String>, bool)> },
    /// a test's `runJobs()` (`by` None) or `advance(by:)` on a started server's runner, on the thread that answers its
    /// handlers' questions (X-1410)
    Drive { runner: Arc<crate::jobs::Runner>, by: Option<i128>, reply: mpsc::Sender<Result<Vec<crate::jobs::Report>, &'static str>> },
    /// a worker dropped the handle of a caller: its request has ended
    Forget(u64),
    /// the host has stopped (`serve`): its result
    Stopped(io::Result<Stopped>),
}

/// The callers the program's thread keeps for requests in flight, by the id of the `Caller` each worker holds.
pub struct Callers<I> {
    next: u64,
    held: HashMap<u64, I>,
}

impl<I> Default for Callers<I> {
    fn default() -> Self {
        Callers { next: 0, held: HashMap::new() }
    }
}

impl<I> Callers<I> {
    fn keep(&mut self, who: I) -> u64 {
        self.next += 1;
        self.held.insert(self.next, who);
        self.next
    }

    /// How many callers are kept: those of requests whose handles are still held.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// A worker's handlers: each question goes to the program's thread.
pub struct Remote {
    #[cfg(feature = "data")] session: crate::sessions::Context,
    tx: mpsc::Sender<Call>,
}

impl Remote {
    fn send(&self, call: Call) -> Result<(), mpsc::SendError<Call>> {
        self.tx.send(Call::Trace { context: crate::tracing::capture(), call: Box::new(Call::WithDeadline {
            deadline: crate::request_limits::deadline(), call: Box::new(call)
        }) })
    }
}

fn gone() -> Invalid {
    Invalid { code: GONE, detail: "the program has stopped".into() }
}

impl Handlers for Remote {
    fn page(&self, route: usize) -> bool {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Page { route, reply }).is_ok() && answer.recv().unwrap_or(false)
    }
    fn form(&self, route: usize, param: usize) -> bool {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Form { route, param, reply }).is_ok() && answer.recv().unwrap_or(false)
    }
    fn body_limit(&self, route: usize) -> usize {
        let (reply, answer) = mpsc::channel();
        if self.send(Call::BodyLimit { route, reply }).is_err() { return 0; }
        answer.recv().unwrap_or(0)
    }
    type Value = Decoded;
    type Identity = Caller;
    fn identity_key(&self, who: &Caller) -> String {
        let (reply, answer) = mpsc::channel();
        if self.send(Call::IdentityKey { caller: who.id, reply }).is_err() { return String::new() }
        answer.recv().unwrap_or_default()
    }
    fn prepare_session(&mut self, _req: &crate::dispatch::Request) {
        #[cfg(feature = "data")]
        {
            let (reply, answer) = mpsc::channel();
            if self.send(Call::PrepareSession { req: _req.clone(), reply }).is_ok() {
                self.session = answer.recv().unwrap_or_default();
                crate::sessions::set(self.session.clone());
            }
        }
    }
    fn page_endpoint(&mut self, route: usize) -> bool {
        let (reply, answer) = mpsc::channel();
        self.send(Call::PageEndpoint { route, reply }).is_ok() && answer.recv().unwrap_or(false)
    }

    fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<Caller, String> {
        self.authenticate_scoped(credentials).map(|(who, _)| who)
    }

    /// The caller's handle and the scopes its credential holds, which cross with it (X-1417).
    fn authenticate_scoped(&mut self, credentials: &[(String, String)]) -> Result<(Caller, Vec<String>), String> {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Authenticate { #[cfg(feature = "data")] session: self.session.clone(), credentials: credentials.to_vec(), reply }).map_err(|_| GONE.to_string())?;
        let (id, scopes) = answer.recv().unwrap_or_else(|_| Err(GONE.to_string()))?;
        Ok((Caller { id, tx: self.tx.clone() }, scopes))
    }

    fn decode(&mut self, route: usize, param: usize, json: &str, lenient: bool) -> Result<Decoded, Invalid> {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Decode { route, param, json: json.to_string(), lenient, reply }).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())??;
        Ok(Decoded { json: json.to_string(), lenient, upload: None })
    }

    /// An upload form always decodes, to `Valid` or `Invalid`: its body crosses to the program's thread whole, and is
    /// decoded there when the handler is called (Platform 4.2, Uploads; X-1408).
    fn decode_upload(&mut self, _route: usize, _param: usize, body: &crate::multipart::FormBody) -> Result<Decoded, Invalid> {
        Ok(Decoded { json: String::new(), lenient: false, upload: Some(body.clone()) })
    }

    fn granted(&mut self, route: usize, who: &Caller) -> bool {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Granted { route, caller: who.id, reply }).is_ok() && answer.recv().unwrap_or(false)
    }

    fn call(&mut self, route: usize, args: Vec<Arg<Decoded, Caller>>, request_id: &str, template: &str) -> Result<Body, Failed> {
        self.call_live(route, args, request_id, template, Arc::new(AtomicBool::new(false)))
    }

    fn call_live(&mut self, route: usize, args: Vec<Arg<Decoded, Caller>>, request_id: &str, template: &str,
        started: Arc<AtomicBool>) -> Result<Body, Failed> {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Call { #[cfg(feature = "data")] session: self.session.clone(), #[cfg(feature = "data")] signin: crate::openid::capture(), route, args, request_id: request_id.to_string(), template: template.to_string(), started, reply }).map_err(|_| Failed::from(GONE))?;
        answer.recv().unwrap_or_else(|_| Err(GONE.into()))
    }

    fn ready(&mut self) -> bool {
        let (reply, answer) = mpsc::channel();
        self.send(Call::Ready { reply }).is_ok() && answer.recv().unwrap_or(false)
    }

    fn run_job(&mut self, job: usize, run: &crate::jobs::Run) -> (Option<String>, bool) {
        let (reply, answer) = mpsc::channel();
        if self.send(Call::RunJob { job, run: run.clone(), reply }).is_err() {
            return (Some(GONE.to_string()), true);
        }
        answer.recv().unwrap_or_else(|_| (Some(GONE.to_string()), true))
    }

    fn now_ns(&mut self) -> i128 {
        now_ns()
    }
}

impl Remote {
    /// A test's `runJobs()` or `advance(by:)` (X-1410), asked of the thread that answers the server's questions.
    pub fn drive(&self, runner: Arc<crate::jobs::Runner>, by: Option<i128>) -> Result<Vec<crate::jobs::Report>, &'static str> {
        let (reply, answer) = mpsc::channel();
        self.tx.send(Call::Drive { runner, by, reply }).map_err(|_| GONE)?;
        answer.recv().map_err(|_| GONE)?
    }
}

/// Monotonic nanoseconds since the first reading in this process: what a request's duration is measured on.
pub fn now_ns() -> i128 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_nanos() as i128
}

/// Where a host's records go: the diagnostic plane of the backend (its JSON line and its text line).
pub type Recorder = Box<dyn Fn(&str, &str) + Send + Sync>;

struct Relay {
    tx: Mutex<mpsc::Sender<Call>>,
    record: Recorder,
}

impl Backend for Relay {
    type H = Remote;

    fn handlers(&self) -> Remote {
        Remote { #[cfg(feature = "data")] session: None, tx: self.tx.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    }

    fn record(&self, json: &str, text: &str) {
        (self.record)(json, text)
    }
}

/// Answer one question with the program's handlers and the callers it keeps; the host's result once it has stopped.
pub fn answer<H: Handlers>(h: &mut H, callers: &mut Callers<H::Identity>, call: Call) -> Option<io::Result<Stopped>> {
    match call {
        Call::WithDeadline { deadline, call } => { let _guard = crate::request_limits::activate(deadline); return answer(h, callers, *call); }
        Call::IdentityKey { caller, reply } => { let _ = reply.send(callers.held.get(&caller).map(|who| h.identity_key(who)).unwrap_or_default()); }
        Call::Trace { context, call } => {
            let _trace = crate::tracing::activate(context);
            return answer(h, callers, *call);
        }
        Call::Page { route, reply } => { let _ = reply.send(h.page(route)); }
        Call::Form { route, param, reply } => { let _ = reply.send(h.form(route, param)); }
        Call::BodyLimit { route, reply } => { let _ = reply.send(h.body_limit(route)); }
        #[cfg(feature = "data")]
        Call::PrepareSession { req, reply } => {
            let _guard = crate::sessions::activate(None);
            h.prepare_session(&req);
            let _ = reply.send(crate::sessions::capture());
        }
        Call::PageEndpoint { route, reply } => { let _ = reply.send(h.page_endpoint(route)); }
        Call::Authenticate { #[cfg(feature = "data")] session, credentials, reply } => {
            #[cfg(feature = "data")] let _guard = crate::sessions::activate(session);
            let _ = reply.send(h.authenticate_scoped(&credentials).map(|(who, scopes)| (callers.keep(who), scopes)));
        }
        Call::Decode { route, param, json, lenient, reply } => {
            let _ = reply.send(h.decode(route, param, &json, lenient).map(|_| ()));
        }
        Call::Granted { route, caller, reply } => {
            let _ = reply.send(match callers.held.get(&caller) {
                Some(who) => h.granted(route, who),
                None => false,
            });
        }
        Call::Forget(id) => {
            callers.held.remove(&id);
        }
        Call::Call { #[cfg(feature = "data")] session, #[cfg(feature = "data")] signin, route, args, request_id, template, started, reply } => {
            #[cfg(feature = "data")] let _guard = crate::sessions::activate(session);
            // the request's time is the application's clock, which this thread's handlers read (X-1418)
            #[cfg(feature = "data")] let _signin = crate::openid::activate(crate::openid::at(signin, h.session_now()));
            let mut values = Vec::with_capacity(args.len());
            for (param, a) in args.into_iter().enumerate() {
                values.push(match a {
                    Arg::Context => Arg::Context,
                    Arg::Absent => Arg::Absent,
                    // the caller's value is the request's: it is the handler's now, and the handle forgets nothing more
                    Arg::Who(handle) => match callers.held.remove(&handle.id) {
                        Some(who) => Arg::Who(who),
                        None => {
                            let _ = reply.send(Err(GONE.into()));
                            return None;
                        }
                    },
                    Arg::Value(d) => match match &d.upload { Some(body) => h.decode_upload(route, param, body), None => h.decode(route, param, &d.json, d.lenient) } {
                        Ok(v) => Arg::Value(v),
                        // the text decoded when the dispatcher asked, so this is a defect of the backend
                        Err(e) => {
                            let _ = reply.send(Err(e.code.into()));
                            return None;
                        }
                    },
                });
            }
            let _ = reply.send(h.call_live(route, values, &request_id, &template, started));
        }
        Call::Ready { reply } => {
            let _ = reply.send(h.ready());
        }
        Call::RunJob { job, run, reply } => {
            let _ = reply.send(h.run_job(job, &run));
        }
        Call::Drive { runner, by, reply } => {
            let record = |json: &str, text: &str| crate::records::write(json, text);
            let _ = reply.send(crate::jobs::drive(&runner, h, by, crate::metrics::registry(), &record));
        }
        Call::Stopped(r) => return Some(r),
    }
    None
}

/// `serve` (Platform 2.3): the host serves on threads of its own until SIGTERM or SIGINT and the shutdown that
/// follows, while this thread, the program's, answers its handlers' questions; the host's result.
pub fn serve_here<H: Handlers>(h: &mut H, routes: Vec<Route>, metrics: Metrics, settings: Settings, record: Recorder) -> io::Result<Stopped> {
    let (tx, calls) = mpsc::channel();
    let relay = Arc::new(Relay { tx: Mutex::new(tx.clone()), record });
    // whether this thread is answering a question (running a handler) rather than waiting for the next
    let busy = Arc::new(AtomicBool::new(false));
    let answering = busy.clone();
    let host = std::thread::Builder::new().name("fortis-serve".into()).spawn(move || {
        let r = server::serve(routes, metrics, relay, settings);
        let late = matches!(r, Ok(Stopped::Deadline(_)));
        let _ = tx.send(Call::Stopped(r));
        if late {
            end_at_deadline(&answering, DEADLINE_GRACE);
        }
    })?;
    let mut callers = Callers::default();
    loop {
        match calls.recv() {
            Ok(c) => {
                busy.store(true, Ordering::SeqCst);
                let stopped = answer(h, &mut callers, c);
                busy.store(false, Ordering::SeqCst);
                if let Some(r) = stopped {
                    let _ = host.join();
                    return r;
                }
            }
            Err(_) => return Err(io::Error::other("the host stopped without a result")),
        }
    }
}

/// How long the host waits, at the deadline, for the program's thread to finish the question it is answering.
const DEADLINE_GRACE: Duration = Duration::from_millis(200);

/// At the shutdown deadline, with a request still running (Platform 2.3): the host has written its records and handed
/// the program's thread `run`'s result. A handler cannot be cancelled (LR 12.4), and the program's thread runs the
/// handlers one at a time (X-923), so while it is still inside one it can never take the result: the process then
/// exits 1 at the deadline, as it does when `run`'s failure ends the program, rather than when the handler returns,
/// if it ever does (D-1038). A thread that finishes within the grace takes the result itself.
fn end_at_deadline(busy: &AtomicBool, grace: Duration) {
    let until = Instant::now() + grace;
    while busy.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    if busy.load(Ordering::SeqCst) {
        crate::output::flush();
        std::process::exit(1);
    }
}

/// `start` (R13): the running server, and the questions its handlers ask, which another thread answers with
/// `answer_all`; they end when the server has stopped and every worker is gone.
pub fn start_relay(routes: Vec<Route>, metrics: Metrics, settings: Settings, record: Recorder) -> io::Result<(Running, mpsc::Receiver<Call>)> {
    let (running, calls, _program) = start_relay_with(routes, metrics, settings, record)?;
    Ok((running, calls))
}

/// `start_relay`, with a `Remote` the program keeps to ask the same thread for a test's runs of jobs (X-1410); the
/// questions end once the server has stopped, every worker is gone and the program has dropped it.
pub fn start_relay_with(routes: Vec<Route>, metrics: Metrics, settings: Settings, record: Recorder) -> io::Result<(Running, mpsc::Receiver<Call>, Remote)> {
    let (tx, calls) = mpsc::channel();
    let program = Remote { #[cfg(feature = "data")] session: None, tx: tx.clone() };
    let relay = Arc::new(Relay { tx: Mutex::new(tx), record });
    let running = server::start(routes, metrics, relay, settings)?;
    Ok((running, calls, program))
}

/// Answer every question until the server that asks them has stopped.
pub fn answer_all<H: Handlers>(h: &mut H, calls: mpsc::Receiver<Call>) {
    let mut callers = Callers::default();
    while let Ok(c) = calls.recv() {
        answer(h, &mut callers, c);
    }
}

/// The diagnostic plane of the VM and native code: one JSON line per record on standard error, as a native
/// program writes every record (fortis-native `records`), or its text line where the VM's run writes text
/// (`records::write_as_text`, D-1915).
pub fn stderr_recorder() -> Recorder {
    Box::new(|json: &str, text: &str| crate::records::write(json, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The program's side: its callers are names, and its authenticator names `alice` for the key `good`.
    #[derive(Default)]
    struct Program {
        called_with: Vec<String>,
        asked: Vec<(usize, String)>,
    }

    impl Handlers for Program {
        fn page(&self, route: usize) -> bool { route == 2 }
        fn form(&self, route: usize, param: usize) -> bool { route == 2 && param == 1 }
        fn body_limit(&self, route: usize) -> usize { if route == 2 { 512 } else { usize::MAX } }
        type Value = String;
        type Identity = String;
        fn authenticate(&mut self, credentials: &[(String, String)]) -> Result<String, String> {
            match credentials.iter().find(|(k, _)| k == "x-api-key") {
                Some((_, v)) if v == "good" => Ok("alice".into()),
                Some(_) => Err("auth.unknown_key".into()),
                None => Err("auth.missing".into()),
            }
        }
        // `alice`'s key holds the scope `orders:read` (X-1417)
        fn authenticate_scoped(&mut self, credentials: &[(String, String)]) -> Result<(String, Vec<String>), String> {
            self.authenticate(credentials).map(|who| (who, vec!["orders:read".to_string()]))
        }
        fn decode(&mut self, _route: usize, _param: usize, json: &str, _lenient: bool) -> Result<String, Invalid> {
            Ok(json.to_string())
        }
        fn granted(&mut self, route: usize, who: &String) -> bool {
            self.asked.push((route, who.clone()));
            route == 0
        }
        fn call(&mut self, _route: usize, args: Vec<Arg<String, String>>, _request_id: &str, _template: &str) -> Result<Body, Failed> {
            for a in args {
                if let Arg::Who(who) = a {
                    self.called_with.push(who);
                }
            }
            Ok(Body { variant: None, json: Some("1".into()), ..Body::default() })
        }
        fn ready(&mut self) -> bool {
            true
        }
        fn now_ns(&mut self) -> i128 {
            0
        }
    }

    #[test]
    fn queued_call_expired_on_program_thread_does_not_start() {
        let mut program = Program { called_with: vec![], asked: vec![] };
        let mut callers = Callers::default();
        let started = Arc::new(AtomicBool::new(false));
        let (tx, calls) = mpsc::channel();
        // Queued with a live clock, answered only after the deadline. The flag belongs to
        // the request, not to the worker's attempt to send its handler call.
        let worker_started = started.clone();
        let worker = std::thread::spawn(move || {
            let _deadline = crate::request_limits::activate(Some(Instant::now()));
            let mut remote = Remote { #[cfg(feature = "data")] session: None, tx };
            remote.call_live(0, vec![], "expired", "/t", worker_started).err().map(|f| f.code)
        });
        let call = calls.recv_timeout(Duration::from_secs(2)).unwrap();
        answer(&mut program, &mut callers, call);
        assert_eq!(worker.join().unwrap().as_deref(), Some("http.timeout"));
        assert!(!started.load(Ordering::Relaxed));
        assert!(program.called_with.is_empty());
        // A live call is marked on entry even when it has no arguments.
        assert!(program.call_live(0, vec![], "live", "/t", started.clone()).is_ok());
        assert!(started.load(Ordering::Relaxed));
    }

    #[test]
    fn page_form_and_body_limit_questions_reach_the_program() {
        let (tx, calls) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let remote = Remote { #[cfg(feature = "data")] session: None, tx };
            assert!(remote.page(2));
            assert!(!remote.page(1));
            assert!(remote.form(2, 1));
            assert!(!remote.form(2, 0));
            assert_eq!(remote.body_limit(2), 512);
        });
        let mut program = Program::default();
        let mut callers = Callers::default();
        for _ in 0..5 { answer(&mut program, &mut callers, calls.recv_timeout(Duration::from_secs(5)).expect("metadata question")); }
        worker.join().unwrap();
    }

    fn key(k: &str) -> Vec<(String, String)> {
        vec![("x-api-key".into(), k.into())]
    }

    #[test]
    fn a_caller_stays_on_the_programs_thread_and_is_forgotten_when_its_request_ends() {
        let (tx, calls) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut remote = Remote { #[cfg(feature = "data")] session: None, tx };
            assert_eq!(remote.authenticate(&key("bad")).unwrap_err(), "auth.unknown_key");
            assert_eq!(remote.authenticate(&[]).unwrap_err(), "auth.missing");
            // a request the rule grants: the handler is called with the caller the program's thread kept
            let who = remote.authenticate(&key("good")).unwrap();
            assert!(remote.granted(0, &who));
            assert!(remote.call(0, vec![Arg::Who(who)], "r1", "/orders").is_ok());
            // a request the rule denies: it ends without a call, and dropping the handle forgets the caller
            let who = remote.authenticate(&key("good")).unwrap();
            assert!(!remote.granted(1, &who));
        });
        let mut program = Program::default();
        let mut callers = Callers::default();
        while let Ok(c) = calls.recv() {
            answer(&mut program, &mut callers, c);
        }
        worker.join().unwrap();
        assert_eq!(program.called_with, vec!["alice".to_string()]);
        assert_eq!(program.asked, vec![(0, "alice".to_string()), (1, "alice".to_string())]);
        assert!(callers.is_empty(), "every caller is forgotten once its request has ended");
    }

    /// D-1038: at the deadline the host ends the process only while the program's thread is inside a handler; a thread
    /// that is waiting, or finishes within the grace, takes `run`'s result itself (the exit itself ends the test runner,
    /// so tests/cases/http/serve.json's `deadline` row checks it on every backend).
    #[test]
    fn a_free_program_thread_takes_the_result_at_the_deadline() {
        let idle = AtomicBool::new(false);
        let begun = Instant::now();
        end_at_deadline(&idle, Duration::from_secs(5));
        assert!(begun.elapsed() < Duration::from_secs(1), "a waiting thread is not waited for");
        let busy = Arc::new(AtomicBool::new(true));
        let finishing = busy.clone();
        let handler = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            finishing.store(false, Ordering::SeqCst);
        });
        end_at_deadline(&busy, Duration::from_secs(5));
        handler.join().unwrap();
        assert!(!busy.load(Ordering::SeqCst));
    }

    #[test]
    fn a_handle_the_program_no_longer_holds_is_never_granted_or_called() {
        let (tx, calls) = mpsc::channel();
        let mut program = Program::default();
        let mut callers: Callers<String> = Callers::default();
        let (reply, granted) = mpsc::channel();
        answer(&mut program, &mut callers, Call::Granted { route: 0, caller: 7, reply });
        assert!(!granted.recv().unwrap());
        let (reply, called) = mpsc::channel();
        let args = vec![Arg::Who(Caller { id: 7, tx: tx.clone() })];
        answer(&mut program, &mut callers, Call::Call { #[cfg(feature = "data")] session: None, #[cfg(feature = "data")] signin: None, route: 0, args, request_id: "r".into(), template: "/t".into(), started: Arc::new(AtomicBool::new(false)), reply });
        assert_eq!(called.recv().unwrap().err().map(|f| f.code).as_deref(), Some(GONE));
        assert!(program.called_with.is_empty() && program.asked.is_empty());
        drop(tx);
        assert!(matches!(calls.recv(), Ok(Call::Forget(7))));
    }

    #[test]
    fn the_credentials_scopes_cross_with_the_callers_handle() {
        let (tx, calls) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut remote = Remote { #[cfg(feature = "data")] session: None, tx };
            let (who, scopes) = remote.authenticate_scoped(&key("good")).unwrap();
            assert_eq!(scopes, vec!["orders:read".to_string()]);
            assert!(remote.call(0, vec![Arg::Who(who)], "r1", "/orders").is_ok());
            assert_eq!(remote.authenticate_scoped(&key("bad")).unwrap_err(), "auth.unknown_key");
        });
        let mut program = Program::default();
        let mut callers = Callers::default();
        while let Ok(c) = calls.recv() {
            answer(&mut program, &mut callers, c);
        }
        worker.join().unwrap();
        assert_eq!(program.called_with, vec!["alice".to_string()]);
        assert!(callers.is_empty());
    }
}
