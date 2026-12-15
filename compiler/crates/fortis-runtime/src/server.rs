//! The HTTP host on Tokio and hyper (Platform 2.3; v0.3 R1, R3; X-886, X-899), for the VM and native code: it accepts
//! connections, runs each request as a task on a bounded pool of host threads, answers it through the dispatcher
//! (`dispatch`) with the values a backend supplies (`Backend`, whose `Handlers` are W's seam), and stops gracefully.
//! The interpreter's peer is `interpreter/server.py`, on Python's standard library; both follow `lifecycle`.
//!
//! - **Requests are tasks on host threads.** The pool has `workers` threads, each with its own handlers from the
//!   backend; a handler is plain synchronous code that runs to completion. Admission is the lifecycle's: past the
//!   pool and its queue, a request is answered at once with a 503 problem (`http.overloaded`).
//! - **The boundary** (Platform 4.2; PLAT-08-04; X-945). Every byte a client sends passes a gate (`Gate`) before
//!   hyper reads it: the gate judges each request's head with `boundary::read`, under the limits and timeouts of
//!   `boundary`, and gives hyper only heads it accepts and the bodies they frame. A head it refuses (400, 408, 411,
//!   413, 414, 431) ends hyper's input; once hyper has answered the requests before it, the connection writes the
//!   refusal's problem itself, with `Connection: close`, and closes. The body must arrive within the body timeout
//!   (else a 408 problem `http.timeout`) and be UTF-8 (else a 400 problem `http.bad_body`, as one cut short is).
//! - **The request.** Its method, target, headers and body. The request ID is the one it brings, when the dispatcher
//!   keeps it, or a fresh 128-bit one (X-887). Every request gets its access record, those the host answers itself
//!   included. A request is admitted to the pool when its head is accepted, and is in flight from then: a stop waits
//!   for it while its body is still arriving, and the body has the body timeout to arrive.
//! - **The caller** (R19; X-929). For a request to an endpoint with `auth:`, when `run` was given an authenticator,
//!   the worker asks its handlers for the caller (`dispatch::authenticate`) before it dispatches, and writes a
//!   refusal's record, the failure's code alone, before the access record.
//! - **HTTPS** (X-942). With `Settings::tls`, every connection's TLS handshake (tokio-rustls, the configuration
//!   `tls::identity` made) comes first, within the head timeout; a connection that does not complete it is closed
//!   without an answer or a record. The boundary then judges what comes through the secured stream as it judges a
//!   plain one (X-945).
//! - **Stopping** (R3). SIGTERM or SIGINT (`serve`; on Windows Ctrl-C or Ctrl-Break, X-1232), or a running server's
//!   `stop` or destruction (`start`): the lifecycle stops, so `/ready` answers 503; the listener closes, so intake
//!   stops; each connection finishes the request in flight and closes. The requests in flight run to completion until
//!   the shutdown deadline; those still running then are reported once each, by request ID and route, and the result
//!   says so, for the backend to exit 1.
//!
//! hyper is used through its own traits: `Gate` adapts Tokio's socket to `hyper::rt::Read` and `Write` (copying
//! through `ReadBufCursor::put_slice`, so no `unsafe`), `TokioTimer` gives hyper its timer, and `Full` is a whole body.
//! hyper's own head timeout is off and its connections allow half-closing, so a client that shuts its side after a
//! request still reads the answer, and the gate's end of input lets hyper finish what it has before it closes.

use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use hyper::body::{Body as _, Bytes, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch, Notify};

use crate::boundary::{self, Limits, Read, Refusal, Timeouts};
use crate::dispatch::{self, Handlers, Host, Request, Response, Route};
use crate::lifecycle::{self, Lifecycle};
use crate::metrics::Registry;

/// The registry the host feeds and `/metrics` exposes: one a test makes (`Arc::new(Registry::new())`), or the
/// process's own (`Arc::new(metrics::registry())`), which the program's `record` statements count into (X-923).
pub type Metrics = Arc<dyn AsRef<Registry> + Send + Sync>;

pub use crate::boundary::{BAD_BODY, TIMEOUT, TOO_LARGE};

/// The host's settings: the calls' arguments (`port`, the head's `shutdownDeadline`) and its fixed policy.
#[derive(Clone, Debug)]
pub struct Settings {
    pub request_limits: crate::request_limits::Limits,
    pub trusted_proxies: Vec<crate::request_limits::Cidr>,
    /// the call's `address:`, loopback by default; always loopback for a test's `Network` (X-950)
    pub address: IpAddr,
    /// 0: the system chooses
    pub port: u16,
    pub shutdown_deadline: Duration,
    pub workers: usize,
    /// requests in flight at once: the workers and their queue
    pub capacity: usize,
    /// connections open at once; one more is closed as soon as it is accepted (X-961)
    pub max_connections: usize,
    /// `run` was given an authenticator
    pub authenticator: bool,
    /// SIGTERM and SIGINT stop the host (`run`); a started server stops when told or destroyed
    pub signals: bool,
    /// the boundary's bounds on a request's head and body (X-945)
    pub limits: Limits,
    pub timeouts: Timeouts,
    /// what every connection's TLS handshake presents (`run(tls:)`, X-942); none: plain HTTP
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// the files the head's `files:` names (Platform 4.2; X-1366)
    pub files: Option<Arc<crate::files::Table>>,
    /// the jobs and schedules the head lists (Platform 5.5; X-1410): a served host runs them on workers of its own; a
    /// started one's wait for its test (`manual`)
    pub jobs: Option<Arc<crate::jobs::Runner>>,
}

impl Settings {
    /// `run`'s settings: the loopback address (X-950), the pool the machine's parallelism gives (X-886), and the
    /// signals.
    pub fn new(port: u16, shutdown_deadline: Duration) -> Settings {
        let workers = lifecycle::workers(std::thread::available_parallelism().map_or(1, |n| n.get()));
        Settings {
            request_limits: Default::default(), trusted_proxies: vec![],
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            shutdown_deadline,
            workers,
            capacity: lifecycle::capacity(workers),
            max_connections: lifecycle::max_connections(lifecycle::capacity(workers)),
            authenticator: false,
            signals: true,
            limits: Limits::default(),
            timeouts: Timeouts::default(),
            tls: None,
            files: None,
            jobs: None,
        }
    }
}

pub use crate::lifecycle::listen_address;

/// What a backend (the VM, native code) supplies: the handlers of one worker thread, made on that thread, and the
/// diagnostic plane, where access records and the deadline's reports go.
pub trait Backend: Send + Sync + 'static {
    type H: Handlers<Identity: Send> + Send;
    fn handlers(&self) -> Self::H;
    fn record(&self, json: &str, text: &str);
}

/// How the host stopped: every request answered, or the shutdown deadline passed with these still running, each by
/// request ID and route (R3: the backend exits 1).
#[derive(Debug, PartialEq)]
pub enum Stopped {
    Clean,
    Deadline(Vec<(String, String)>),
}

/// Serve until SIGTERM or SIGINT and the shutdown that follows (`run`).
pub fn serve<B: Backend>(routes: Vec<Route>, metrics: Metrics, backend: Arc<B>, settings: Settings) -> io::Result<Stopped> {
    let (_keep, stop) = watch::channel(false);
    host(routes, metrics, backend, settings, stop, None)
}

/// A server `start` started (R13): it serves on its own thread until `stop`, or until it is destroyed.
pub struct Running {
    address: SocketAddr,
    stop: Option<watch::Sender<bool>>,
    thread: Option<std::thread::JoinHandle<io::Result<Stopped>>>,
}

impl Running {
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// Stop as a signal stops `run`, and wait for the shutdown to finish.
    pub fn stop(mut self) -> io::Result<Stopped> {
        self.finish()
    }

    fn finish(&mut self) -> io::Result<Stopped> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
        match self.thread.take() {
            Some(t) => t.join().unwrap_or_else(|_| Err(io::Error::other("the host's thread panicked"))),
            None => Ok(Stopped::Clean),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// Start serving on a thread of its own; the result is the bound server, or the reason the port could not be bound.
pub fn start<B: Backend>(routes: Vec<Route>, metrics: Metrics, backend: Arc<B>, settings: Settings) -> io::Result<Running> {
    let (stop_tx, stop) = watch::channel(false);
    let (bound_tx, bound) = mpsc::channel();
    let thread = std::thread::Builder::new().name("fortis-host".into()).spawn(move || host(routes, metrics, backend, settings, stop, Some(bound_tx)))?;
    match bound.recv() {
        Ok(Ok(address)) => Ok(Running { address, stop: Some(stop_tx), thread: Some(thread) }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => Err(thread.join().map_or_else(|_| io::Error::other("the host's thread panicked"), |r| r.err().unwrap_or_else(|| io::Error::other("the host stopped before it bound its port")))),
    }
}

struct Shared<B> {
    request_limits: crate::request_limits::Limits,
    trusted_proxies: Vec<crate::request_limits::Cidr>,
    buckets: Vec<Arc<Mutex<crate::request_limits::Buckets>>>,
    files: Option<Arc<crate::files::Table>>,
    /// the files' one bucket: they are one route to the call's `limits:` (Platform 4.2; X-1366)
    file_bucket: Mutex<crate::request_limits::Buckets>,
    lifecycle: Mutex<Lifecycle>,
    /// notified whenever a request is answered or a connection closes
    idle: Notify,
    /// the connections still open: a stop waits for them too, so each answer is written before the host returns
    connections: std::sync::atomic::AtomicUsize,
    routes: Vec<Route>,
    metrics: Metrics,
    authenticator: bool,
    backend: Arc<B>,
    /// the host's body bound for every route but an upload route's (Platform 2.3, 4.2)
    framing: usize,
    /// whether a head's route binds an upload form, when the application has one (Platform 4.2, Uploads; X-1408)
    uploads: Option<Uploads>,
    /// the upload bodies the host may hold in memory at once, and those it holds
    upload_memory: usize,
    upload_held: Arc<std::sync::atomic::AtomicUsize>,
}

/// Whether the route of a request's method and target binds an upload form.
type Uploads = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// An upload route's body limit: its `bodyBytes` and the server's, the smaller winning, 8 MiB by default (X-1408).
fn upload_limit(route: &Route, server: &crate::request_limits::Limits) -> usize {
    route.limits.effective(server).0.body_bytes.unwrap_or(boundary::UPLOAD_BODY)
}

/// The bytes of an upload body the host holds, given back when the request is answered.
struct Held(Arc<std::sync::atomic::AtomicUsize>, usize);
impl Drop for Held { fn drop(&mut self) { self.0.fetch_sub(self.1, std::sync::atomic::Ordering::SeqCst); } }

impl<B: Backend> Shared<B> {
    fn lifecycle(&self) -> std::sync::MutexGuard<'_, Lifecycle> {
        self.lifecycle.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The label of a request the host refuses before it answers: its route's template, or the files' own.
    fn label(&self, method: &str, target: &str) -> String {
        use crate::files::{Found, LABEL};
        let file = |t: &Arc<crate::files::Table>| matches!(t.find(&self.routes, method, target), Some(Found::File(_) | Found::Redirect(_)));
        match dispatch::label(&self.routes, method, target) {
            l if l == dispatch::UNMATCHED && self.files.as_ref().is_some_and(file) => LABEL.to_string(),
            l => l,
        }
    }

    fn finish(&self, ticket: u64) {
        self.lifecycle().finish(ticket);
        self.idle.notify_waiters();
    }

    /// The seconds after which the client may ask for a file again, when the call's rate (X-1042) is spent: one bucket for
    /// each client address and all the files.
    fn file_retry(&self, req: &Request) -> Option<u64> {
        if req.rates.is_empty() { return None; }
        let key = format!("address:{}", crate::request_limits::address_key(&req.client));
        let retry = self.file_bucket.lock().unwrap_or_else(|e| e.into_inner()).take(&key, &req.rates, crate::relay::now_ns().max(0) as u64);
        (retry > 0).then_some(retry)
    }

    /// A request the host answers itself (503, 408, 400, and the gate's refusals): counted and recorded as the
    /// dispatcher records its own, before the answer is written.
    fn refuse(&self, response: Response, method: &str, route: &str, request_id: &str, code: &str, headers: &[(String,String)], secure: bool, protocol: &str) -> Response {
        let _context = crate::tracing::activate(None);
        let req = Request { method: method.into(), headers: headers.to_vec(), secure, target: String::new(), body: String::new(), ..Request::default() };
        let mut span = request_span(&req, route, protocol);
        if let Some(s) = &mut span {
            s.attribute("http.response.status_code", crate::tracing::Attribute::Int(response.status as i64));
            if response.status >= 500 { s.error(code); }
        }
        (*self.metrics).as_ref().request_started(route);
        (*self.metrics).as_ref().request_finished(method, route, response.status, 0, Some(code));
        let (json, text) = crate::records::access(request_id, method, route, response.status, 0, Some(code));
        self.backend.record(&json, &text);
        if let Some(s) = span { s.finish(); }
        response
    }
}

/// The connection and any queued/running stage share admission until both are finished.
struct Ticket<B: Backend> { shared: Arc<Shared<B>>, id: u64 }
impl<B: Backend> Drop for Ticket<B> { fn drop(&mut self) { self.shared.finish(self.id); } }
struct Prepared<H: Handlers> {
    handlers: H,
    caller: Option<H::Identity>,
    #[cfg(feature = "data")]
    session: crate::sessions::Context,
}
enum Stage<H: Handlers> { Prepared(Prepared<H>), Answer(Response, Option<String>, Option<Vec<u8>>) }
struct Job<B: Backend> {
    trace: Option<crate::tracing::Context>,
    request: Request,
    request_id: String,
    _ticket: Arc<Ticket<B>>,
    reply: oneshot::Sender<Stage<B::H>>,
    prepared: Option<Prepared<B::H>>,
}

fn worker<B: Backend>(shared: Arc<Shared<B>>, jobs: Arc<Mutex<mpsc::Receiver<Job<B>>>>) {
    loop {
        let mut job = match jobs.lock().unwrap_or_else(|e| e.into_inner()).recv() { Ok(j) => j, Err(_) => return };
        let _deadline = crate::request_limits::activate(job.request.deadline);
        let _context = crate::tracing::activate(job.trace.clone());
        if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) { continue; }
        let phase = shared.lifecycle().phase();
        let host = Host { routes: &shared.routes, phase, authenticator: shared.authenticator, metrics: (*shared.metrics).as_ref() };
        let index = dispatch::matched(&shared.routes, &job.request.method, &job.request.target);
        if let Some(mut prepared) = job.prepared.take() {
            #[cfg(feature = "data")]
            let _session = crate::sessions::activate(prepared.session);
            job.request.prechecked = true;
            let out = dispatch::dispatch(&host, &job.request, prepared.caller, &job.request_id, &mut prepared.handlers);
            // a refusal's request record, before the access record the exchange writes (X-1417)
            if let Some((json,text)) = &out.log { shared.backend.record(json,text); }
            let _ = job.reply.send(Stage::Answer(out.response, out.failure, out.content));
        } else {
            let mut handlers = shared.backend.handlers();
            #[cfg(feature = "data")]
            let _session = crate::sessions::activate(None);
            // the caller, and on the request the credential's scopes and whether an issuer's keys could be had (X-1417)
            let (caller, refused) = dispatch::authenticate_request(&host, &mut job.request, &job.request_id, &mut handlers);
            if let Some((json,text)) = refused { shared.backend.record(&json,&text); }
            let early = index.and_then(|i| dispatch::preflight(&host,i,&shared.routes[i],&job.request,caller.as_ref(),&job.request_id,&mut handlers));
            if let Some(mut a) = early {
                // a scope refusal's record, before the access record the exchange writes (X-1417)
                if let Some((json,text)) = a.log.take() { shared.backend.record(&json,&text); }
                #[cfg(feature = "data")]
                crate::sessions::finish(&mut a);
                if job.request.headers.iter().any(|(k,v)| k.eq_ignore_ascii_case("content-length") && v != "0") { a.extra.push(("Connection".into(),"close".into())); }
                let failure = a.failure.clone();
                let _ = job.reply.send(Stage::Answer(dispatch::response(a,&job.request_id),failure,None));
            } else {
                let prepared = Prepared { handlers, caller, #[cfg(feature = "data")] session: crate::sessions::capture() };
                let _ = job.reply.send(Stage::Prepared(prepared));
            }
        }
        if let Some(deadline) = job.request.deadline.filter(|d| job.request.handler_started.load(std::sync::atomic::Ordering::Relaxed) && Instant::now() >= *d) {
            let late = Instant::now().duration_since(deadline).as_nanos().to_string();
            let (json,text) = crate::records::request_log("warn", "handler finished after request deadline", "http", &[("lateness_ns", late.as_str())], &job.request_id, index.map(|i| shared.routes[i].template.as_str()).unwrap_or(dispatch::UNMATCHED));
            shared.backend.record(&json,&text);
        }
    }
}

fn request_span(req: &Request, route: &str, protocol: &str) -> Option<crate::tracing::Span> {
    use crate::tracing::{self, Attribute as A, Context};
    let state = req.headers.iter().filter(|(k,_)| k.eq_ignore_ascii_case("tracestate")).map(|(_,v)| v.as_str()).collect::<Vec<_>>().join(",");
    let parents: Vec<_> = req.headers.iter().filter(|(k,_)| k.eq_ignore_ascii_case("traceparent")).collect();
    let parent = if parents.len() == 1 { Context::parse(&parents[0].1, Some(&state)) } else { None };
    let method = if crate::metrics::method_label(&req.method) == "other" { "_OTHER" } else { &req.method };
    tracing::start(&format!("{method} {route}"), 2, vec![
        ("http.request.method".into(), A::String(method.into())),
        ("http.route".into(), A::String(route.into())),
        ("url.scheme".into(), A::String(if req.secure { "https" } else { "http" }.into())),
        ("network.protocol.version".into(), A::String(protocol.into())),
    ], parent)
}

/// A fresh 128-bit request ID (X-887), from the system's random source.
pub(crate) fn fresh_id() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        b = n.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn host<B: Backend>(routes: Vec<Route>, metrics: Metrics, backend: Arc<B>, settings: Settings, stop: watch::Receiver<bool>, bound: Option<mpsc::Sender<io::Result<SocketAddr>>>) -> io::Result<Stopped> {
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("fortis-io").enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            if let Some(b) = &bound {
                let _ = b.send(Err(io::Error::new(e.kind(), e.to_string())));
            }
            return Err(e);
        }
    };
    let limits = settings.limits;
    let largest = routes.iter().filter(|r| r.upload).map(|r| upload_limit(r, &settings.request_limits)).max();
    let uploads: Option<Uploads> = largest.map(|_| {
        let routes = routes.clone();
        Arc::new(move |method: &str, target: &str| dispatch::matched(&routes, method, target).is_some_and(|i| routes[i].upload)) as Uploads
    });
    let mut settings = settings;
    settings.limits.body = settings.limits.body.max(largest.unwrap_or(0));
    let shared = Arc::new(Shared {
        framing: limits.body, uploads, upload_memory: boundary::UPLOAD_MEMORY.max(largest.unwrap_or(0).saturating_mul(2)), upload_held: Default::default(),
        request_limits: settings.request_limits.clone(),
        trusted_proxies: settings.trusted_proxies.clone(),
        buckets: routes.iter().map(|_| Arc::new(Mutex::new(crate::request_limits::Buckets::default()))).collect(),
        files: settings.files.clone(), file_bucket: Default::default(), lifecycle: Mutex::new(Lifecycle::new(settings.capacity)), idle: Notify::new(), connections: Default::default(), routes, metrics, authenticator: settings.authenticator, backend });
    // the four job families appear in `/metrics` when the head lists jobs, every series at zero (X-1410)
    if let Some(runner) = &settings.jobs {
        shared.metrics.as_ref().as_ref().set_jobs(&runner.names());
    }
    let (jobs_tx, jobs_rx) = mpsc::channel::<Job<B>>();
    let jobs_rx = Arc::new(Mutex::new(jobs_rx));
    for i in 0..settings.workers.max(1) {
        let (s, j) = (shared.clone(), jobs_rx.clone());
        std::thread::Builder::new().name(format!("fortis-request-{i}")).spawn(move || worker(s, j))?;
    }
    // a served host's jobs run on a pool of their own, as many workers as the request pool's, so a run never takes a
    // request's worker (Platform 5.5; X-1410); each run's calls go to the backend's handlers as a request's do
    if let Some(runner) = settings.jobs.clone().filter(|r| !r.manual) {
        for i in 0..settings.workers.max(lifecycle::MIN_WORKERS) {
            let (s, runner) = (shared.clone(), runner.clone());
            std::thread::Builder::new().name(format!("fortis-job-{i}")).spawn(move || {
                let mut h = s.backend.handlers();
                let record = |json: &str, text: &str| s.backend.record(json, text);
                runner.work(|run| h.run_job(run.job, run), |r| crate::jobs::emit(r, s.metrics.as_ref().as_ref(), &record));
            })?;
        }
    }
    let result = runtime.block_on(async {
        // the signals are taken before the port is bound, so once it accepts connections SIGTERM and SIGINT stop it
        let signals = host_signals(settings.signals)?;
        let listener = match TcpListener::bind((settings.address, settings.port)).await {
            Ok(l) => l,
            Err(e) => {
                if let Some(b) = &bound {
                    let _ = b.send(Err(io::Error::new(e.kind(), e.to_string())));
                }
                return Err(e);
            }
        };
        let address = listener.local_addr()?;
        shared.lifecycle().begin();
        if let Some(b) = &bound {
            let _ = b.send(Ok(address));
        }
        accept(listener, shared.clone(), jobs_tx, &settings, stop, signals).await
    });
    // a host that never served (its port could not be bound) stops its job workers too
    if let Some(runner) = &settings.jobs {
        runner.stop();
    }
    runtime.shutdown_timeout(Duration::from_millis(100));
    result
}

async fn next_signal(s: &mut Option<HostSignal>) {
    match s {
        Some(s) => {
            s.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
}

#[cfg(unix)]
type HostSignal = tokio::signal::unix::Signal;
#[cfg(windows)]
type HostSignal = console::Event;
type Signals = (Option<HostSignal>, Option<HostSignal>);

/// The shutdown requests the host takes (Platform 2.3): SIGTERM and SIGINT on Unix. On Windows, where another
/// process's SIGTERM is `TerminateProcess`, a hard kill, they are the console's Ctrl-C and Ctrl-Break: a harness or
/// service manager starts the program in a process group of its own, where Ctrl-C is off, and sends it Ctrl-Break
/// (X-1232), as the interpreter's host takes SIGBREAK.
fn host_signals(enabled: bool) -> io::Result<Signals> {
    if !enabled { return Ok((None, None)); }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        Ok((Some(signal(SignalKind::terminate())?), Some(signal(SignalKind::interrupt())?)))
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        Ok((Some(console::Event::CtrlC(ctrl_c()?)), Some(console::Event::CtrlBreak(ctrl_break()?))))
    }
}

/// The Windows console's two shutdown requests, received as one kind (X-1232).
#[cfg(windows)]
mod console {
    pub enum Event {
        CtrlC(tokio::signal::windows::CtrlC),
        CtrlBreak(tokio::signal::windows::CtrlBreak),
    }

    impl Event {
        /// The next request; None once the console's events can no longer be received, as tokio's own `recv`.
        pub async fn recv(&mut self) -> Option<()> {
            match self {
                Event::CtrlC(s) => s.recv().await,
                Event::CtrlBreak(s) => s.recv().await,
            }
        }
    }
}

#[cfg(test)]
mod signal_tests {
    #[test]
    fn a_test_server_does_not_install_process_signals() {
        let (first, second) = super::host_signals(false).unwrap();
        assert!(first.is_none() && second.is_none());
    }

    /// On Windows the host takes both console requests: Ctrl-C, and the Ctrl-Break a harness sends a process group
    /// (X-1232). Registering them is all a test may do here: sending one reaches every process on the console.
    /// (On Unix a test registers no handler: tokio's stays for the life of the process, which a deadline's SIGTERM
    /// would then not stop; tests/server.rs sends SIGTERM to a served host.)
    #[cfg(windows)]
    #[test]
    fn a_served_host_takes_ctrl_c_and_ctrl_break() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (first, second) = super::host_signals(true).unwrap();
            assert!(matches!(first, Some(super::console::Event::CtrlC(_))));
            assert!(matches!(second, Some(super::console::Event::CtrlBreak(_))));
        });
    }
}

async fn accept<B: Backend>(listener: TcpListener, shared: Arc<Shared<B>>, jobs: mpsc::Sender<Job<B>>, settings: &Settings, mut stop: watch::Receiver<bool>, signals: Signals) -> io::Result<Stopped> {
    let (mut term, mut int) = signals;
    let (closing_tx, closing) = watch::channel(false);
    loop {
        if *stop.borrow() {
            break;
        }
        let stopping = either(stop.changed(), either(next_signal(&mut term), next_signal(&mut int)));
        match either(listener.accept(), stopping).await {
            // past the cap on open connections, one more is closed at once: no task, no buffer, no record (X-961)
            Either::Left(Ok((stream, _))) if shared.connections.load(std::sync::atomic::Ordering::SeqCst) >= settings.max_connections => drop(stream),
            Either::Left(Ok((stream, _))) => connection(stream, shared.clone(), jobs.clone(), settings.limits, settings.timeouts, settings.tls.clone(), closing.clone()),
            // a transient failure (too many open files, a connection reset before it was accepted): try again
            Either::Left(Err(_)) => tokio::time::sleep(Duration::from_millis(10)).await,
            Either::Right(_) => break,
        }
    }
    // stopping (R3): `/ready` answers 503, intake stops, each connection finishes its request in flight and closes
    shared.lifecycle().stop();
    // and the scheduler stops: no occurrence or waiting run starts again, and each job's waiting runs are dropped, one
    // record per job with the count (Platform 5.5; X-1410)
    if let Some(runner) = &settings.jobs {
        let dropped = runner.stop();
        for (json, text) in runner.dropped_records(&dropped) {
            shared.backend.record(&json, &text);
        }
    }
    drop(listener);
    let _ = closing_tx.send(true);
    drop(jobs);
    let deadline = tokio::time::Instant::now() + settings.shutdown_deadline;
    loop {
        let mut idle = std::pin::pin!(shared.idle.notified());
        idle.as_mut().enable();
        if shared.lifecycle().in_flight() == 0 && shared.connections.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            break;
        }
        if let Either::Right(()) = either(idle, tokio::time::sleep_until(deadline)).await {
            break;
        }
    }
    // the runs in flight go on to completion within the same deadline (Platform 5.5)
    let mut runs = vec![];
    if let Some(runner) = &settings.jobs {
        loop {
            runs = runner.in_flight();
            if runs.is_empty() || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
        }
    }
    crate::tracing::flush(deadline.saturating_duration_since(tokio::time::Instant::now()));
    let mut unfinished = shared.lifecycle().unfinished();
    for (id, route) in &unfinished {
        let (json, text) = lifecycle::still_running(id, route);
        shared.backend.record(&json, &text);
    }
    // a run still running at the deadline is reported as a request is, by its job and run ID
    if let Some(runner) = &settings.jobs {
        for run in &runs {
            let (json, text) = runner.still_running(run);
            shared.backend.record(&json, &text);
            unfinished.push((run.id.clone(), runner.spec(run.job).name));
        }
    }
    Ok(if unfinished.is_empty() { Stopped::Clean } else { Stopped::Deadline(unfinished) })
}

/// Counts a connection while its task lives, however the task ends.
struct Open<B: Backend>(Arc<Shared<B>>);

impl<B: Backend> Drop for Open<B> {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.0.idle.notify_waiters();
    }
}

type Answering = Pin<Box<dyn Future<Output = Result<hyper::Response<Full>, Infallible>> + Send>>;

/// An accepted connection sends each piece of an answer at once (TCP_NODELAY), as hyper's servers commonly do: an
/// answer written in several pieces (a streamed body, one larger than hyper's buffer, a TLS record after a head) does
/// not wait for the client's delayed acknowledgement, up to 40 ms on Linux (D-1856). The interpreter's host does the same.
fn accepted(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
}

fn connection<B: Backend>(stream: TcpStream, shared: Arc<Shared<B>>, jobs: mpsc::Sender<Job<B>>, limits: Limits, timeouts: Timeouts, tls: Option<Arc<rustls::ServerConfig>>, closing: watch::Receiver<bool>) {
    accepted(&stream);
    let peer = stream.peer_addr().map(|a| a.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    shared.connections.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let open = Open(shared.clone());
    tokio::spawn(async move {
        let _open = open;
        match tls {
            // HTTPS (X-942): the handshake first, within the time a request's head has; a client that does not
            // complete it is dropped, and no request of its is answered or recorded. The boundary then judges what
            // comes through the secured stream exactly as it judges a plain one (X-945).
            Some(config) => {
                let acceptor = tokio_rustls::TlsAcceptor::from(config);
                let handshake = either(acceptor.accept(stream), tokio::time::sleep(timeouts.head)).await;
                if let Either::Left(Ok(secured)) = handshake {
                    let gate = Gate::new(secured, limits, timeouts).framed(&shared);
                    exchange(gate, shared, jobs, closing, true, peer).await;
                }
            }
            None => {
                let gate = Gate::new(stream, limits, timeouts).framed(&shared);
                exchange(gate, shared, jobs, closing, false, peer).await
            }
        }
    });
}

/// Serves one connection's requests through the boundary's gate until it closes, or until the host stops and its
/// request in flight is answered; then writes the gate's refusal, if there is one, and ends the connection.
async fn exchange<B: Backend, S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(gate: Gate<S>, shared: Arc<Shared<B>>, jobs: mpsc::Sender<Job<B>>, mut closing: watch::Receiver<bool>, secure: bool, peer: IpAddr) {
    let (limits, timeouts) = (gate.limits, gate.timeouts);
    let s = shared.clone();
    let sending = gate.sending.clone();
    let framing = shared.framing;
    let service = service_fn(move |req| -> Answering { Box::pin(answer(req, s.clone(), jobs.clone(), framing, timeouts.body, secure, peer, sending.clone())) });
    let mut builder = http1::Builder::new();
    builder.timer(TokioTimer).header_read_timeout(None).half_close(true).keep_alive(true).max_headers(limits.fields + 1);
    let mut conn = builder.serve_connection(gate, service);
    let stopping = matches!(either(std::future::poll_fn(|cx| conn.poll_without_shutdown(cx)), closing.wait_for(|c| *c)).await, Either::Right(_));
    if stopping {
        Pin::new(&mut conn).graceful_shutdown();
        let _ = std::future::poll_fn(|cx| conn.poll_without_shutdown(cx)).await;
    }
    conn.into_parts().io.close(&shared, secure).await;
}

enum Either<L, R> {
    Left(L),
    Right(R),
}

/// The first of two futures to finish, the other dropped: what tokio's `select!` does, without its macros (which
/// would need proc-macro crates the vendored tree does not have). Every future raced here is cancel-safe.
async fn either<A: Future, B: Future>(a: A, b: B) -> Either<A::Output, B::Output> {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(x) = a.as_mut().poll(cx) {
            return Poll::Ready(Either::Left(x));
        }
        if let Poll::Ready(y) = b.as_mut().poll(cx) {
            return Poll::Ready(Either::Right(y));
        }
        Poll::Pending
    })
    .await
}

async fn answer<B: Backend>(req: hyper::Request<Incoming>, shared: Arc<Shared<B>>, jobs: mpsc::Sender<Job<B>>, max_body: usize, body_timeout: Duration, secure: bool, peer: IpAddr, sending: Sending) -> Result<hyper::Response<Full>, Infallible> {
    let started = Instant::now();
    let protocol = if req.version() == hyper::Version::HTTP_10 { "1.0" } else { "1.1" };
    let method = req.method().as_str().to_string();
    let target = req.uri().path_and_query().map_or_else(|| req.uri().path().to_string(), |pq| pq.as_str().to_string());
    let headers: Vec<(String,String)> = req.headers().iter().filter_map(|(k,v)| v.to_str().ok().map(|v| (k.as_str().into(),v.into()))).collect();
    let request_id = dispatch::request_id(&headers,&fresh_id());
    let index = dispatch::matched(&shared.routes,&method,&target);
    // a path no route matches may be a file's (Platform 4.2; X-1366): the table answers it here, without the program
    let file = shared.files.as_ref().filter(|_| index.is_none()).and_then(|t| t.find(&shared.routes,&method,&target).map(|f| t.reply(&f,&headers,&request_id)));
    let route = file.as_ref().map(|f| f.route).or(index.map(|i| shared.routes[i].template.as_str())).unwrap_or(dispatch::UNMATCHED).to_string();
    let (limits,rates) = if route == crate::files::LABEL { crate::request_limits::Limits::default().effective(&shared.request_limits) } else { index.filter(|i| shared.routes[*i].kind == dispatch::Kind::Handler).map(|i| shared.routes[i].limits.effective(&shared.request_limits)).unwrap_or_default() };
    let deadline = limits.timeout_ns.map(|n| started + Duration::from_nanos(n));
    let (client,secure,malformed) = crate::request_limits::forwarded(peer,secure,&headers,&shared.trusted_proxies);
    let ticket = match shared.lifecycle().admit(&request_id,&route) {
        Ok(t) => t,
        Err(code) => return Ok(to_hyper(shared.refuse(lifecycle::unavailable(code,&request_id),&method,&route,&request_id,code,&headers,secure,protocol)))
    };
    let ticket = Arc::new(Ticket { shared: shared.clone(), id: ticket });
    let mut request = Request { method: method.clone(), target, headers, secure, client: client.to_string(), limits: limits.clone(), rates, bucket: index.map(|i| shared.buckets[i].clone()), deadline, managed_metrics: true, ..Request::default() };
    let mut span = {
        let _context = crate::tracing::activate(None);
        request_span(&request, &route, protocol).map(crate::tracing::Span::detach)
    };
    let trace = span.as_ref().and_then(crate::tracing::DetachedSpan::context);
    if malformed {
        let _context = crate::tracing::activate(trace.clone());
        let (json,text) = crate::records::request_log("warn", "invalid forwarded hop; using peer address", "http", &[], &request_id, &route);
        shared.backend.record(&json,&text);
    }

    (*shared.metrics).as_ref().request_started(&route);
    let exchange = async {
        let stopped = || (lifecycle::unavailable(lifecycle::STOPPING,&request_id),Some(lifecycle::STOPPING.into()),None);
        let prepared = if file.is_some() {
            if let Some(retry) = shared.file_retry(&request) {
                let mut a = dispatch::problem(429,"http.rate_limited",&request_id,None);
                a.extra.push(("Retry-After".into(),retry.to_string()));
                if request.headers.iter().any(|(k,v)| k == "content-length" && v != "0") { a.extra.push(("Connection".into(),"close".into())); }
                return (dispatch::response(a,&request_id),Some("http.rate_limited".into()),None);
            }
            None
        } else {
            let (reply, answered) = oneshot::channel();
            let job = Job { trace: trace.clone(), request: request.clone(), request_id: request_id.clone(), _ticket: ticket.clone(), reply, prepared: None };
            if jobs.send(job).is_err() { return stopped(); }
            match answered.await {
                Ok(Stage::Answer(response, failure, content)) => return (response, failure, content.map(downloaded)),
                Ok(Stage::Prepared(prepared)) => Some(prepared),
                Err(_) => return stopped(),
            }
        };
        // an upload route's own limit, then the host's memory, before any of its body is read; its body is bytes and has
        // a second more for every 64 KiB it declares (Platform 4.2, Uploads; X-1408)
        let upload = index.is_some_and(|i| shared.routes[i].upload);
        let mut _held = None;
        let (max, body_timeout) = if upload {
            let max = upload_limit(&shared.routes[index.unwrap_or(0)], &shared.request_limits);
            let length = request.headers.iter().find(|(k,_)| k.eq_ignore_ascii_case("content-length")).and_then(|(_,v)| v.parse::<usize>().ok()).unwrap_or(0);
            if length > max { return (boundary::answer(&Refusal::new(413,TOO_LARGE),&request_id),Some(TOO_LARGE.into()),None); }
            let held = shared.upload_held.fetch_add(length, std::sync::atomic::Ordering::SeqCst);
            _held = Some(Held(shared.upload_held.clone(), length));
            if held + length > shared.upload_memory {
                let mut refused = lifecycle::unavailable(lifecycle::OVERLOADED,&request_id);
                if length > 0 { refused.headers.push(("Connection".into(),"close".into())); }
                return (refused,Some(lifecycle::OVERLOADED.into()),None);
            }
            (max, body_timeout + Duration::from_secs((length / boundary::UPLOAD_PACE) as u64))
        } else { (limits.body_bytes.unwrap_or(usize::MAX).min(max_body), body_timeout) };
        let body = match tokio::time::timeout(body_timeout,read_body(req.into_body(),max)).await {
            Ok(Ok(b)) if upload => { request.bytes = Some(Arc::new(b)); Ok(String::new()) }
            Ok(Ok(b)) => String::from_utf8(b).map_err(|_| BAD_BODY), Ok(Err(c)) => Err(c), Err(_) => Err(TIMEOUT)
        };
        request.body = match body {
            Ok(body) => body,
            Err(code) => {
                let status = match code { TOO_LARGE => 413, TIMEOUT => 408, _ => 400 };
                return (boundary::answer(&Refusal::new(status,code),&request_id),Some(code.into()),None);
            }
        };
        if let Some(f) = file { return (f.response,f.failure,f.body); }
        let (reply, answered) = oneshot::channel();
        let job = Job { trace: trace.clone(), request, request_id: request_id.clone(), _ticket: ticket.clone(), reply, prepared };
        if jobs.send(job).is_err() { return stopped(); }
        match answered.await {
            Ok(Stage::Answer(response, failure, content)) => (response, failure, content.map(downloaded)),
            _ => stopped(),
        }
    };
    let ((response,failure,content),timed_out) = if let Some(deadline) = deadline {
        match tokio::time::timeout_at(tokio::time::Instant::from_std(deadline),exchange).await {
            Ok(r) if Instant::now() < deadline => (r,false),
            _ => {
                let late = index.map_or_else(|| dispatch::problem(503,"http.timeout",&request_id,None),|i| dispatch::limit_answer(&shared.routes[i],503,"http.timeout",&request_id));
                ((dispatch::response(late,&request_id),Some("http.timeout".into()),None),true)
            }
        }
    } else { (exchange.await,false) };
    // a body the dispatcher finds malformed closes the connection, as the interpreter's host closes it (D-2700)
    let mut response = response;
    if failure.as_deref() == Some(BAD_BODY) && !response.headers.iter().any(|(k,_)| k.eq_ignore_ascii_case("connection")) { response.headers.push(("Connection".into(),"close".into())); }
    let duration = started.elapsed().as_nanos() as i128;
    let failure = failure.as_deref();
    (*shared.metrics).as_ref().request_finished(&method,&route,response.status,duration,failure);
    let _context = crate::tracing::activate(trace);
    if let Some(s) = &mut span {
        s.attribute("http.response.status_code", crate::tracing::Attribute::Int(response.status as i64));
        if response.status >= 500 { s.error(failure.unwrap_or("http.internal_error")); }
    }
    // the connection's fields in their sorted places, as the interpreter's server writes them (X-1295; D-1963)
    let client = client.to_string();
    let connection = crate::records::Connection { client: &client, secure, timed_out };
    let (json,text) = crate::records::access_from(&request_id,&method,&route,response.status,duration,failure,Some(connection));
    shared.backend.record(&json,&text);
    if let Some(s) = span { s.finish(); }
    let mut out = match content { Some(c) => with_content(response,c), None => to_hyper(response) };
    // the request is in flight until its answer is sent, as the interpreter's host counts it (D-2402)
    out.body_mut().1 = Some(Sent { ticket: Some(Box::new(ticket)), sending });
    Ok(if method == "HEAD" { with_length(out) } else { out })
}

async fn read_body(mut body: Incoming, max: usize) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        let frame = frame.map_err(|_| BAD_BODY)?;
        if let Ok(data) = frame.into_data() {
            if out.len() + data.len() > max {
                return Err(TOO_LARGE);
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

/// A download's content as the body a file's would be (Platform 4.2, Downloads; X-1408).
fn downloaded(bytes: Vec<u8>) -> crate::files::Piece {
    let length = bytes.len();
    crate::files::Piece { content: crate::files::Content::Shared(Arc::new(bytes)), start: 0, length }
}

/// A response whose body is a file's content (Platform 4.2; X-1366): the table's own bytes, never a copy of them.
fn with_content(r: Response, c: crate::files::Piece) -> hyper::Response<Full> {
    use crate::files::Content;
    struct Held(Arc<Vec<u8>>);
    impl AsRef<[u8]> for Held {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
    let all = match c.content {
        Content::Static(b) => Bytes::from_static(b),
        Content::Shared(b) => Bytes::from_owner(Held(b)),
    };
    let mut out = to_hyper(r);
    out.body_mut().0 = Some(all.slice(c.start..c.start + c.length));
    out
}

/// The answer to a HEAD with its `Content-Length`, as GET has it (Platform 4.2; D-1295): hyper writes it for HEAD only when the
/// body is not empty (D-2400).
fn with_length(mut out: hyper::Response<Full>) -> hyper::Response<Full> {
    if !boundary::bodyless(out.status().as_u16()) {
        let length = out.body().size_hint().lower();
        out.headers_mut().insert(hyper::header::CONTENT_LENGTH, length.into());
    }
    out
}

fn to_hyper(r: Response) -> hyper::Response<Full> {
    let suppressed = boundary::bodyless(r.status);
    let mut out = hyper::Response::new(Full(if suppressed { None } else { Some(Bytes::from(r.body)) }, None));
    *out.status_mut() = hyper::StatusCode::from_u16(r.status).unwrap_or(hyper::StatusCode::INTERNAL_SERVER_ERROR);
    for (k, v) in r.headers {
        if suppressed && k.eq_ignore_ascii_case("content-length") { continue; }
        if let (Ok(k), Ok(v)) = (hyper::header::HeaderName::from_bytes(k.as_bytes()), hyper::header::HeaderValue::from_str(&v)) {
            out.headers_mut().append(k, v);
        }
    }
    out
}

#[cfg(test)]
mod response_tests {
    use super::*;

    /// D-1856: a connection the host accepts has Nagle's algorithm off, so no piece of an answer waits for an acknowledgement.
    #[test]
    fn an_accepted_connection_sends_at_once() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let client = tokio::spawn(async move { TcpStream::connect(address).await.unwrap() });
            let (stream, _) = listener.accept().await.unwrap();
            assert!(!stream.nodelay().unwrap(), "a socket starts with Nagle's algorithm on");
            accepted(&stream);
            assert!(stream.nodelay().unwrap());
            drop(client.await.unwrap());
        });
    }

    /// D-2400: an empty answer to HEAD has the length GET's has, unless its status has no length.
    #[test]
    fn a_head_answer_has_its_length_when_it_is_empty() {
        let length = |status, body: &str| with_length(to_hyper(Response { status, headers: vec![], body: body.into() })).headers().get("content-length").map(|v| v.to_str().unwrap().to_string());
        assert_eq!(length(200, ""), Some("0".into()));
        assert_eq!(length(303, ""), Some("0".into()));
        assert_eq!(length(200, "abc"), Some("3".into()));
        assert_eq!((length(204, ""), length(304, "")), (None, None));
    }

    /// X-1366: a large body is handed to hyper in bounded frames, whole and in order.
    #[test]
    fn a_body_is_sent_in_bounded_frames() {
        let whole: Vec<u8> = (0..FRAME * 2 + 5).map(|i| i as u8).collect();
        let mut body = Full(Some(Bytes::from(whole.clone())), None);
        assert_eq!(body.size_hint().exact(), Some(whole.len() as u64));
        let (mut got, mut cx) = (Vec::new(), Context::from_waker(std::task::Waker::noop()));
        while let Poll::Ready(Some(Ok(frame))) = Pin::new(&mut body).poll_frame(&mut cx) {
            let data = frame.into_data().unwrap();
            assert!(!data.is_empty() && data.len() <= FRAME);
            got.extend_from_slice(&data);
        }
        assert!(got == whole && body.is_end_stream());
    }

    #[test]
    fn shared_bodyless_responses_drop_the_body_before_hyper() {
        for row in fortis_testkit::read_cases("http/bodyless.json") {
            if row.input.get("method").unwrap().as_str() != Some("GET") { continue; }
            let status = row.input.get("status").unwrap().as_i64().unwrap() as u16;
            let out = to_hyper(Response { status, headers: vec![("Content-Length".into(), "4".into())], body: "\"hi\"".into() });
            assert_eq!(out.status().as_u16(), status);
            let length = row.expect.get("headers").unwrap().get("content-length").and_then(|v| v.as_str());
            assert_eq!(out.headers().get("content-length").map(|v| v.to_str().unwrap()), length, "{}", row.name);
            let body = out.into_body().0.unwrap_or_default();
            assert_eq!(body.as_ref(), row.expect.get("body").unwrap().as_str().unwrap().as_bytes(), "{}", row.name);
        }
    }
}

/// A whole response body, sent in frames of at most `FRAME` bytes: hyper copies a frame into the connection's buffer and
/// asks for the next as the client reads, so a slow client holds a bounded part of a large file and not all of it (X-1366).
/// It holds its request in flight while it is sent (`Sent`; D-2402).
pub struct Full(Option<Bytes>, Option<Sent>);

/// What an answer's body holds while it is sent (D-2402): its request's ticket, which keeps the request in flight. When
/// hyper has taken the body's last bytes, or drops it unsent, the ticket passes to the connection (`Sending`), which lets it
/// go once it has written all it holds, so a stop waits for an answer a slow client is still reading, as the interpreter's
/// host waits for its last write, and at the deadline reports it.
struct Sent {
    ticket: Option<Box<dyn Send>>,
    sending: Sending,
}

impl Drop for Sent {
    fn drop(&mut self) {
        if let Some(t) = self.ticket.take() {
            self.sending.0.lock().unwrap_or_else(|e| e.into_inner()).push(t);
        }
    }
}

/// The tickets of a connection's answers whose bodies hyper has taken whole: they go when the connection's writes are
/// flushed (`Gate::poll_flush`, which hyper calls only once its own buffer is written), or with the connection.
#[derive(Clone, Default)]
struct Sending(Arc<Mutex<Vec<Box<dyn Send>>>>);

impl Sending {
    /// The answers whose last bytes are written: their requests are no longer in flight.
    fn sent(&self) {
        let done = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        drop(done);
    }
}

const FRAME: usize = 64 * 1024;

impl hyper::body::Body for Full {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let Some(b) = self.0.as_mut().filter(|b| !b.is_empty()) else { return Poll::Ready(None) };
        let n = b.len().min(FRAME);
        Poll::Ready(Some(Ok(Frame::data(b.split_to(n)))))
    }

    fn is_end_stream(&self) -> bool {
        self.0.as_ref().map_or(true, |b| b.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.0.as_ref().map_or(0, |b| b.len() as u64))
    }
}

/// What the gate waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wait {
    /// a request's first byte: the idle timeout runs from when hyper first asks for it
    Idle,
    /// the rest of a head whose first byte has come: the head timeout runs from that byte
    Head,
    /// this many more bytes of a body (whose timeout is `answer`'s, which reads it)
    Body(usize),
}

/// Tokio's socket, or rustls's stream over it, as hyper's I/O, through the boundary (X-945). Reads collect the client's bytes; each head is
/// judged by `boundary::read` and passed on only when accepted, with the body it frames, so hyper never parses a head
/// the boundary refuses. A refusal, a timeout or the client's end of input ends hyper's input once it has taken what
/// was passed; hyper then finishes the requests it has, and `close` writes the refusal's problem. Writes pass
/// through, and one that makes no progress for the write timeout fails.
struct Gate<S> {
    stream: S,
    limits: Limits,
    timeouts: Timeouts,
    /// bytes from the socket not yet judged or passed on
    input: Vec<u8>,
    /// how many of `input`'s bytes came since it was last judged
    unjudged: usize,
    /// bytes passed on, which hyper has not yet taken
    output: Vec<u8>,
    taken: usize,
    wait: Wait,
    timer: Option<Pin<Box<tokio::time::Sleep>>>,
    write_timer: Option<Pin<Box<tokio::time::Sleep>>>,
    /// hyper's input has ended
    ended: bool,
    socket_ended: bool,
    refused: Option<Refusal>,
    /// the answers whose bodies hyper has taken whole, released at the next flush (D-2402)
    sending: Sending,
    /// the host's body bound for a head whose route binds no upload form, which `limits.body` may exceed (X-1408)
    framing: usize,
    uploads: Option<Uploads>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Gate<S> {
    fn new(stream: S, limits: Limits, timeouts: Timeouts) -> Gate<S> {
        Gate { stream, limits, timeouts, input: Vec::new(), unjudged: 0, output: Vec::new(), taken: 0, wait: Wait::Idle, timer: None, write_timer: None, ended: false, socket_ended: false, refused: None, sending: Sending::default(), framing: limits.body, uploads: None }
    }

    /// This gate, framing past the host's bound only the bodies of upload routes (Platform 4.2, Uploads; X-1408).
    fn framed<B: Backend>(mut self, shared: &Shared<B>) -> Gate<S> {
        self.framing = shared.framing;
        self.uploads = shared.uploads.clone();
        self
    }

    fn refuse(&mut self, r: Refusal) {
        self.refused = Some(r);
        self.ended = true;
        self.input.clear();
    }

    fn wait_for(&mut self, wait: Wait) {
        self.wait = wait;
        self.timer = match wait {
            Wait::Head => Some(Box::pin(tokio::time::sleep(self.timeouts.head))),
            _ => None,
        };
    }

    /// Judge or pass on what `input` holds; true when something changed.
    fn step(&mut self) -> bool {
        match self.wait {
            Wait::Body(n) => {
                if self.input.is_empty() {
                    return false;
                }
                let k = n.min(self.input.len());
                self.output.extend(self.input.drain(..k));
                self.wait_for(if k == n { Wait::Idle } else { Wait::Body(n - k) });
                true
            }
            Wait::Idle | Wait::Head => {
                let mut fresh = false;
                if self.wait == Wait::Idle {
                    let empty = boundary::empty_lines(&self.input);
                    self.input.drain(..empty);
                    if self.input.is_empty() || self.input == b"\r" {
                        return false;
                    }
                    self.wait_for(Wait::Head);
                    fresh = true;
                }
                if !fresh && !boundary::worth_reading(&self.input, self.unjudged, &self.limits) {
                    return false;
                }
                self.unjudged = 0;
                match boundary::read(&self.input, &self.limits) {
                    Read::More => fresh,
                    // past the host's bound, only an upload route's body is read: any other is refused as its head is
                    Read::Head(head, _) if head.length > self.framing && !self.uploads.as_ref().is_some_and(|u| u(&head.method, &head.target)) => {
                        self.refuse(Refusal { status: 413, code: TOO_LARGE, method: head.method, target: Some(head.target), headers: Some(head.headers) });
                        true
                    }
                    Read::Head(head, n) => {
                        self.output.extend(self.input.drain(..n));
                        self.wait_for(if head.length > 0 { Wait::Body(head.length) } else { Wait::Idle });
                        true
                    }
                    Read::Refused(r) => {
                        self.refuse(r);
                        true
                    }
                }
            }
        }
    }

    /// Whether the current wait's deadline has passed (arming it, so the task wakes when it does).
    fn expired(&mut self, cx: &mut Context<'_>) -> bool {
        let limit = match self.wait {
            Wait::Idle => self.timeouts.idle,
            Wait::Head => self.timeouts.head,
            Wait::Body(_) => return false,
        };
        let timer = self.timer.get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
        if timer.as_mut().poll(cx).is_pending() {
            return false;
        }
        self.timer = None;
        match self.wait {
            // an idle connection closes without an answer
            Wait::Idle => self.ended = true,
            _ => self.refuse(Refusal::new(408, TIMEOUT)),
        }
        true
    }

    /// After hyper: write the refusal's problem, if there is one, recorded first; then end the connection, reading and
    /// discarding for a moment what the client still sends, so that it reads the answer rather than a reset.
    async fn close<B: Backend>(mut self, shared: &Shared<B>, secure: bool) {
        let Some(r) = self.refused.take() else {
            let _ = tokio::time::timeout(self.timeouts.write, self.stream.shutdown()).await;
            return;
        };
        let request_id = match &r.headers {
            Some(h) => dispatch::request_id(h, &fresh_id()),
            None => fresh_id(),
        };
        let route = match &r.target {
            Some(t) => shared.label(&r.method, t),
            None => dispatch::UNMATCHED.to_string(),
        };
        let response = shared.refuse(boundary::answer(&r, &request_id), &r.method, &route, &request_id, r.code, r.headers.as_deref().unwrap_or(&[]), secure, "1.1");
        let wrote = tokio::time::timeout(self.timeouts.write, self.stream.write_all(&boundary::wire(&response))).await;
        if !matches!(wrote, Ok(Ok(()))) {
            return;
        }
        let _ = tokio::time::timeout(self.timeouts.write, self.stream.shutdown()).await;
        let until = tokio::time::Instant::now() + boundary::LINGER;
        let mut sink = [0u8; 8192];
        while let Ok(Ok(n)) = tokio::time::timeout_at(until, self.stream.read(&mut sink)).await {
            if n == 0 {
                break;
            }
        }
    }

    fn stalled<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        let limit = self.timeouts.write;
        let timer = self.write_timer.get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
        match timer.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "the client took no data for the write timeout"))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn progressed<T>(&mut self, p: Poll<io::Result<T>>, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        match p {
            Poll::Pending => self.stalled(cx),
            ready => {
                self.write_timer = None;
                ready
            }
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> hyper::rt::Read for Gate<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, mut buf: hyper::rt::ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        let g = &mut *self;
        loop {
            if g.taken < g.output.len() {
                let n = buf.remaining().min(g.output.len() - g.taken);
                buf.put_slice(&g.output[g.taken..g.taken + n]);
                g.taken += n;
                if g.taken == g.output.len() {
                    g.output.clear();
                    g.taken = 0;
                }
                return Poll::Ready(Ok(()));
            }
            if g.ended {
                return Poll::Ready(Ok(()));
            }
            if g.step() {
                continue;
            }
            if g.socket_ended {
                // the client's input ended: a head cut short is a bad request; otherwise hyper's input ends too (a body
                // cut short is then hyper's to report, as a bad body)
                match g.wait {
                    Wait::Head => g.refuse(Refusal::new(400, boundary::BAD_REQUEST)),
                    _ => g.ended = true,
                }
                continue;
            }
            if g.expired(cx) {
                continue;
            }
            let mut tmp = [0u8; 8192];
            let mut rb = ReadBuf::new(&mut tmp);
            match Pin::new(&mut g.stream).poll_read(cx, &mut rb) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) if rb.filled().is_empty() => g.socket_ended = true,
                Poll::Ready(Ok(())) => {
                    g.input.extend_from_slice(rb.filled());
                    g.unjudged += rb.filled().len();
                }
            }
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> hyper::rt::Write for Gate<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let p = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.progressed(p, cx)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // hyper flushes the stream only once its buffer is written: what it held of an answer taken whole is sent (D-2402)
        let p = Pin::new(&mut self.stream).poll_flush(cx);
        if matches!(p, Poll::Ready(Ok(()))) {
            self.sending.sent();
        }
        self.progressed(p, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// hyper's timer on Tokio's.
#[derive(Clone, Copy)]
struct TokioTimer;

struct TokioSleep(Pin<Box<tokio::time::Sleep>>);

impl Future for TokioSleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.0.as_mut().poll(cx)
    }
}

impl hyper::rt::Sleep for TokioSleep {}

impl hyper::rt::Timer for TokioTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(TokioSleep(Box::pin(tokio::time::sleep(duration))))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(TokioSleep(Box::pin(tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)))))
    }
}
