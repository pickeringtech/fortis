//! The HTTP kit natively (Platform 2.3, 4.1, 4.5; v0.3 R1, R5, R10, R11; X-923): what the `Handlers` that the lowering
//! generates for a program's `application` head use. The request's `RequestContext` and `Logger`, a parameter decoded
//! from its JSON wire text, a result or envelope encoded, and `serve`, which runs fortis-runtime's host while the
//! program's thread answers its handlers' questions one at a time (`relay::serve_here`), as the VM does. Only a
//! program that imports `fortis.http` links this module and the vendored HTTP stack (X-930).

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

pub use fortis_runtime::files::Table as FileTable;
pub use fortis_runtime::dispatch::{Arg, Body, Domain, Download, Failed, Handlers, Kind, Param, Place, Route, Scalar, Segment};
pub use fortis_runtime::json::Invalid;
pub use fortis_runtime::request_limits::{Limits, Rate};
pub use fortis_runtime::multipart::FormBody;

use fortis_runtime::lifecycle::{DEADLINE, PORT_UNAVAILABLE};
use fortis_runtime::relay;
use fortis_runtime::server::{Metrics, Settings, Stopped};

use crate::codec::{Codec, Refine};
use crate::failure::{Dyn, Failure, Outcome};
use crate::numeric::{Duration, Timestamp};
use crate::show::Show;

/// The code a handler call answers when its arguments are not the ones the dispatcher binds: a defect of the
/// generated handlers, never of the program.
pub const BAD_ARGUMENTS: &str = "runtime.defect";

/// The public RFC 9457 payload of a fallback response. It carries no private failure detail.
#[derive(Clone, Debug, PartialEq)]
pub struct PublicProblem {
    pub status: i64,
    pub code: String,
    pub request_id: String,
}
impl Show for PublicProblem {
    fn show(&self) -> String { "PublicProblem()".into() }
}
impl Codec for PublicProblem {
    fn enc_text(&self, out: &mut String) {
        out.push_str(&fortis_runtime::dispatch::fallback_body("", self.status as u16, &self.code, &self.request_id).json.unwrap());
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        use crate::codec::{T_RECORD, varint};
        out.push(T_RECORD); varint(out, 3);
        self.status.enc_bin(out); self.code.enc_bin(out); self.request_id.enc_bin(out);
    }
    fn dec_text(_: &crate::codec::J, _: &Refine) -> crate::codec::D<Self> {
        crate::codec::bad("PublicProblem is a host-created response")
    }
    fn dec_bin(_: &mut crate::codec::Bin, _: &Refine) -> crate::codec::D<Self> {
        crate::codec::bad("PublicProblem is a host-created response")
    }
}

/// A request's logger (R11, MM-RID): every record written through it carries the request's ID and route; a run's
/// (Platform 5.5; X-1410) carries the job's name and the run's ID (`job`, with the run's ID in `request`).
#[derive(Clone, Debug, PartialEq)]
pub struct Logger {
    pub request: String,
    pub route: String,
    pub job: Option<String>,
}

impl Logger {
    /// A run's logger: its records carry `job` and `run`.
    pub fn of_run(job: &str, run: &str) -> Logger {
        Logger { request: run.to_string(), route: String::new(), job: Some(job.to_string()) }
    }
}

/// A request's context (LR 11.6), which the host mints for each request: the kit's `RequestContext`, whose `log` is
/// the request's `Logger`.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestContext {
    pub id: String,
    pub route: String,
    pub log: Logger,
    pub session: Session,
    pub csrf: CsrfToken,
}

impl RequestContext {
    pub fn new(request_id: &str, template: &str) -> RequestContext {
        #[cfg(feature = "data")]
        let (handle, value) = fortis_runtime::sessions::context();
        #[cfg(not(feature = "data"))]
        let (handle, value) = (String::new(), String::new());
        RequestContext { session: Session { handle: handle.clone() }, csrf: CsrfToken { value }, id: request_id.to_string(), route: template.to_string(), log: Logger { request: request_id.to_string(), route: template.to_string(), job: None } }
    }
}

// the kit declares no fields of `Logger`, so it shows as the interpreter shows a class without fields
impl Show for Logger {
    fn show(&self) -> String {
        "Logger()".to_string()
    }
}

impl Show for RequestContext {
    fn show(&self) -> String {
        format!("RequestContext(id: {}, route: {}, log: {})", self.id, self.route, self.log.show())
    }
}

/// A started server's handlers and the questions its workers ask, kept on the program's thread, since a native
/// program's values are not `Send` (X-941): whenever that thread waits on its servers, it answers them.
trait Pump {
    /// Answers every question already asked; whether there was one.
    fn pump(&mut self) -> bool;
    /// A test's `runJobs()` (`by` None) or `advance(by:)` on the server's runner, with its handlers (X-1410).
    fn drive(&mut self, runner: &fortis_runtime::jobs::Runner, by: Option<i128>) -> Result<Vec<fortis_runtime::jobs::Report>, &'static str>;
}

struct Started<H: Handlers> {
    h: H,
    calls: std::sync::mpsc::Receiver<relay::Call>,
    callers: relay::Callers<H::Identity>,
}

impl<H: Handlers> Pump for Started<H> {
    fn pump(&mut self) -> bool {
        let mut any = false;
        while let Ok(c) = self.calls.try_recv() {
            any = true;
            relay::answer(&mut self.h, &mut self.callers, c);
        }
        any
    }

    fn drive(&mut self, runner: &fortis_runtime::jobs::Runner, by: Option<i128>) -> Result<Vec<fortis_runtime::jobs::Report>, &'static str> {
        let record = |json: &str, text: &str| fortis_runtime::records::write(json, text);
        fortis_runtime::jobs::drive(runner, &mut self.h, by, fortis_runtime::metrics::registry(), &record)
    }
}

type Pumped = Rc<RefCell<dyn Pump>>;

thread_local! {
    /// The servers this thread started and has not yet stopped.
    static STARTED: RefCell<Vec<Weak<RefCell<dyn Pump>>>> = const { RefCell::new(Vec::new()) };
}

/// The servers this thread started and has not yet stopped.
fn live_servers() -> Vec<Pumped> {
    STARTED.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|p| p.strong_count() > 0);
        s.iter().filter_map(Weak::upgrade).collect()
    })
}

/// One pass answering the questions of `live`; true when one was answered.
fn pump(live: &[Pumped]) -> bool {
    let mut answered = false;
    for p in live {
        // a server whose handler is running on this thread now (and waits on its own server) is not re-entered
        if let Ok(mut p) = p.try_borrow_mut() {
            answered |= p.pump();
        }
    }
    answered
}

/// One pass over the servers this thread started, while it waits on blocking-pool work (D-1526): `None` when it
/// started none, else whether a question was answered.
pub(crate) fn pump_started() -> Option<bool> {
    let live = live_servers();
    if live.is_empty() { None } else { Some(pump(&live)) }
}

/// Runs `work` on a thread of its own while this thread, the program's, answers the questions of every server it
/// started, so that a request to its own server, or a server's stop, never waits on itself (X-941). With no server
/// started, `work` runs here.
pub fn waiting<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let live = live_servers();
    if live.is_empty() {
        return work();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let deadline = fortis_runtime::request_limits::deadline();
    let worker = std::thread::spawn(move || {
        let _deadline = fortis_runtime::request_limits::activate(deadline);
        let _ = tx.send(work());
    });
    loop {
        let answered = pump(&live);
        let wait = if answered { std::time::Duration::ZERO } else { std::time::Duration::from_millis(1) };
        match rx.recv_timeout(wait) {
            Ok(v) => {
                let _ = worker.join();
                return v;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let _ = worker.join();
                panic!("the work the program's thread waited on ended without a result");
            }
        }
    }
}

/// A server `start` started (R13): it serves on the host's workers while the program's thread answers its
/// handlers' questions whenever it waits on a server (a client's request, a stop), and stops when it is destroyed.
pub struct RunningServer {
    port: i64,
    /// it serves HTTPS (X-942), so its client asks with `https`
    tls: bool,
    /// the hosts its `Network` was narrowed to, which its client keeps (X-1359)
    hosts: Option<fortis_runtime::egress::Hosts>,
    server: Option<fortis_runtime::server::Running>,
    pump: Option<Pumped>,
    /// the runner of the head's jobs, which its test runs (`runJobs()`, `advance(by:)`; X-1410)
    jobs: Option<Arc<fortis_runtime::jobs::Runner>>,
}

impl std::fmt::Debug for RunningServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RunningServer({})", self.port)
    }
}

impl PartialEq for RunningServer {
    fn eq(&self, other: &RunningServer) -> bool {
        self.port == other.port
    }
}

impl RunningServer {
    pub fn port(&self) -> i64 {
        self.port
    }

    /// `runJobs()` (Platform 5.5; X-1410): every run due at the server's job time, those they enqueue included, one at
    /// a time on this thread, the program's; what ran, or `job.unfinished` past 10,000 runs.
    pub fn run_jobs(&self, origin: &'static str) -> Outcome<Vec<fortis_runtime::jobs::Report>> {
        self.drive(None, origin)
    }

    /// `advance(by:)` (X-1410): job time moves forward by `by`, and what falls due on the way runs, in time order.
    pub fn advance(&self, by: Duration, origin: &'static str) -> Outcome<Vec<fortis_runtime::jobs::Report>> {
        self.drive(Some(by.0 as i128), origin)
    }

    fn drive(&self, by: Option<i128>, origin: &'static str) -> Outcome<Vec<fortis_runtime::jobs::Report>> {
        let (Some(runner), Some(pump)) = (&self.jobs, &self.pump) else { return Ok(vec![]) };
        // the program's thread runs them: no question of the server is answered meanwhile, as in a handler of its own
        let ran = match pump.try_borrow_mut() {
            Ok(mut p) => p.drive(runner, by),
            Err(_) => return crate::dynamic_t("runJobs inside a handler of the same server"),
        };
        ran.map_err(|code| Failure::new(code, origin))
    }

    /// A client that sends its requests to this server over loopback (R13, X-932).
    pub fn client(&self) -> Client {
        Client { settings: client::Settings { hosts: self.hosts.clone(), ..client::Settings::server(self.port as u16, self.tls) } }
    }
}

impl Show for RunningServer {
    fn show(&self) -> String {
        "RunningServer()".to_string()
    }
}

/// Destroying a running server stops it (Platform 2.3): intake stops and the requests in flight finish, the program's
/// thread answering them meanwhile; then its handlers, the state and the authenticator with them, are destroyed.
impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            // this thread answers the handlers meanwhile, so it may be inside one at the deadline; the thread that
            // waits for the stop ends the process then, with no wait for the handler (X-960)
            let _ = waiting(move || {
                let stopped = server.stop();
                if let Ok(Stopped::Deadline(unfinished)) = &stopped {
                    fortis_runtime::lifecycle::end_at_stop_deadline(unfinished.len());
                }
                stopped
            });
        }
        let _ = self.pump.take();
    }
}

/// The files an executable holds (the head's `files:`; Platform 4.2; X-1366), each (path, SHA-256, start, length).
pub fn files(content: &'static [u8], table: &[(&str, &str, usize, usize)]) -> Result<Arc<FileTable>, String> {
    use fortis_runtime::files::{Content, File};
    let file = |&(path, digest, start, length): &(&str, &str, usize, usize)| File { path: path.into(), digest: digest.into(), start, length };
    FileTable::new(table.iter().map(file), Content::Static(content)).map(Arc::new)
}

/// What a host takes from its `Network`.
pub struct Listen {
    /// where it listens, or None when the call names no IP literal (`runtime.port_unavailable`)
    address: Option<std::net::IpAddr>,
    /// the hosts the `Network` was narrowed to: serving does not read them, and a started server's client keeps them
    hosts: Option<fortis_runtime::egress::Hosts>,
}

/// Where a host started with `network` listens when the call names `address` (X-950): loopback for a test's
/// `Network`, else the address.
pub fn bind_address(network: &crate::host::Network, address: &str) -> Listen {
    Listen { address: fortis_runtime::server::listen_address(network.is_loopback(), address), hosts: network.hosts() }
}

/// `fortis.runtime`'s `start` (R13): serves the routes on `address` and `port` (0: the system chooses) and returns
/// at once; `runtime.port_unavailable` when the address or the port cannot be bound.
#[allow(clippy::too_many_arguments)]
pub fn start<H: Handlers + 'static>(h: H, routes: Vec<Route>, listen: Listen, port: i64, tls: Option<Tls>, authenticator: bool, deadline: Duration, limits: Limits, proxies: &[String], jobs: Option<Arc<fortis_runtime::jobs::Runner>>, origin: &'static str) -> Outcome<RunningServer> {
    crate::records::flush();
    let Some(address) = listen.address else {
        return Err(Failure::new(PORT_UNAVAILABLE, origin).with("port", Dyn::Int(port as i128)));
    };
    let mut settings = Settings::new(port as u16, std::time::Duration::from_nanos(deadline.0.max(0) as u64));
    if !limits.valid() { return Err(Failure::new("runtime.bad_limits",origin)); }
    settings.request_limits = limits;
    settings.trusted_proxies = proxies.iter().map(|s| fortis_runtime::request_limits::Cidr::parse(s)).collect::<Option<Vec<_>>>().ok_or_else(|| Failure::new("runtime.bad_proxy", origin))?;
    fortis_runtime::tracing::configure(h.service_name()).map_err(|code| Failure::new(code, origin))?;
    settings.authenticator = authenticator;
    // a table that does not fit its content is found here, before the port is bound, and never by a request (X-1366)
    settings.files = h.files().map_err(|why| Failure::new("runtime.defect", origin).with("reason", Dyn::Str(why)))?;
    let secure = tls.is_some();
    settings.tls = tls.map(|t| t.0);
    settings.address = address;
    settings.signals = false;
    settings.jobs = jobs.clone();
    let metrics: Metrics = Arc::new(fortis_runtime::metrics::registry());
    let (server, calls) = match relay::start_relay(routes, metrics, settings, relay::stderr_recorder()) {
        Ok(x) => x,
        Err(_) => {
            fortis_runtime::tracing::flush(std::time::Duration::ZERO);
            return Err(Failure::new(PORT_UNAVAILABLE, origin).with("port", Dyn::Int(port as i128)));
        }
    };
    let pump: Pumped = Rc::new(RefCell::new(Started { h, calls, callers: relay::Callers::default() }));
    STARTED.with(|s| s.borrow_mut().push(Rc::downgrade(&pump)));
    Ok(RunningServer { port: server.port() as i64, tls: secure, hosts: listen.hosts, server: Some(server), pump: Some(pump), jobs })
}

use fortis_runtime::client;

/// `fortis.runtime`'s `Tls` (X-942): what an HTTPS listener presents, a rustls configuration the program cannot read.
#[derive(Clone)]
pub struct Tls(Arc<fortis_runtime::tls::ServerConfig>);

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tls()")
    }
}

impl PartialEq for Tls {
    fn eq(&self, other: &Tls) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

// the kit declares no fields of `Tls`, so it shows as the interpreter shows a class without fields
impl Show for Tls {
    fn show(&self) -> String {
        "Tls()".to_string()
    }
}

impl Tls {
    /// `Tls.load(files, certificate, key)`: both files read through the `FileSystem` (its root and its failures),
    /// then fortis-runtime's `tls::identity`, which fails `http.bad_identity`.
    pub fn load(files: &crate::host::FileSystem, certificate: &crate::host::Path, key: &crate::host::Path) -> Outcome<Tls> {
        let chain = files.read_all(certificate)?;
        let key = files.read_all(key)?;
        fortis_runtime::tls::identity(&chain, &key).map(Tls).map_err(|code| Failure::new(code, ""))
    }
}

/// `fortis.http.client`'s `Header` (Platform 4.6; v0.3 R6, X-940).
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    pub fn of(name: &str, value: &str) -> Header {
        Header { name: name.to_string(), value: value.to_string() }
    }
}

impl Show for Header {
    fn show(&self) -> String {
        format!("Header(name: {}, value: {})", self.name, self.value)
    }
}

/// `fortis.http.client`'s `Response`: its status, its headers in the order they came, and its body as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: i64,
    pub headers: Vec<Header>,
    pub body: String,
}

impl Response {
    /// The body (a copy).
    pub fn text(&self) -> String {
        self.body.clone()
    }

    /// The value of the first header named `name`, compared without regard to ASCII case.
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers.iter().find(|h| h.name.eq_ignore_ascii_case(name)).map(|h| h.value.clone())
    }
}

impl Show for Response {
    fn show(&self) -> String {
        format!("Response(status: {}, headers: {}, body: {})", self.status, self.headers.show(), self.body)
    }
}

/// `fortis.http.client`'s `Client` (Platform 4.6, 8.3; v0.3 R6, X-940): fortis-runtime's client settings. Its
/// requests block the program's thread, as on the VM.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    settings: client::Settings,
}

// the kit declares no fields of `Client`, so it shows as the interpreter shows a class without fields
impl Show for Client {
    fn show(&self) -> String {
        "Client()".to_string()
    }
}

pub(crate) fn refused(r: client::Refused) -> Failure {
    let mut f = Failure::new(r.code, "");
    for (k, v) in r.payload {
        f = f.with(k, Dyn::Str(v));
    }
    f
}

impl Client {
    /// The client's settings, as an issuer's exchanges use them (X-1417).
    pub(crate) fn settings(&self) -> &client::Settings {
        &self.settings
    }

    /// `Client.create(network)`: Platform 8.3's limits; a test's `Network` reaches loopback only, and one `allowHosts`
    /// narrowed its hosts only (X-1359).
    pub fn create(network: &crate::host::Network) -> Client {
        Client { settings: client::Settings { loopback: network.is_loopback(), hosts: network.hosts(), ..client::Settings::default() } }
    }

    pub fn with_timeout(&self, timeout: Duration) -> Client {
        Client { settings: client::Settings { timeout_ns: timeout.0 as i128, ..self.settings.clone() } }
    }

    pub fn with_max_body(&self, bytes: i64) -> Client {
        Client { settings: client::Settings { max_body: bytes.max(0) as u64, ..self.settings.clone() } }
    }

    pub fn with_max_redirects(&self, count: i64) -> Client {
        Client { settings: client::Settings { max_redirects: count.clamp(0, u32::MAX as i64) as u32, ..self.settings.clone() } }
    }

    /// `withIdleTimeout(timeout)`: an idle connection kept for at most `timeout`; zero or less keeps none (X-1420).
    pub fn with_idle_timeout(&self, timeout: Duration) -> Client {
        Client { settings: client::Settings { idle_timeout_ns: timeout.0 as i128, ..self.settings.clone() } }
    }

    /// `withMaxConnections(count)`: at most `count` connections open to one origin at once (X-1420).
    pub fn with_max_connections(&self, count: i64) -> Client {
        Client { settings: client::Settings { max_connections: count.clamp(1, u32::MAX as i64) as u32, ..self.settings.clone() } }
    }

    /// This client, also trusting the authorities in `pem`; `http.bad_certificate` when it holds none or one that
    /// does not parse.
    pub fn trusting(&self, pem: &str) -> Outcome<Client> {
        client::check_trust(pem).map_err(refused)?;
        let mut settings = self.settings.clone();
        settings.trust.push(pem.to_string());
        Ok(Client { settings })
    }

    /// `send(method, target, headers, body)`.
    pub fn send(&self, method: &str, target: &str, headers: &[Header], body: &str) -> Outcome<Response> {
        let hs: Vec<(String, String)> = headers.iter().map(|h| (h.name.clone(), h.value.clone())).collect();
        self.exchange(method, target, &hs, body)
    }

    /// A verb without a body (`get`, `delete`) or with a JSON one (`post`, `put`, `patch`).
    pub fn call(&self, method: &str, target: &str, json: Option<&str>) -> Outcome<Response> {
        match json {
            Some(body) => self.exchange(method, target, &[("Content-Type".to_string(), "application/json".to_string())], body),
            None => self.exchange(method, target, &[], ""),
        }
    }

    /// `postForm(target, parts)`: POST with a multipart form body of the parts, each its name, file name (None for a
    /// text field), media type and content, the same bytes on every backend (Platform 4.6; X-1408).
    pub fn post_form(&self, target: &str, parts: Vec<(String, Option<String>, String, Vec<u8>)>) -> Outcome<Response> {
        let parts: Vec<_> = parts.into_iter().map(|(name, file_name, media_type, data)| fortis_runtime::multipart::Outgoing { name, file_name, media_type, data }).collect();
        let (settings, target) = (self.settings.clone(), target.to_string());
        let trace = fortis_runtime::tracing::capture();
        let r = waiting(move || {
            let _trace = fortis_runtime::tracing::activate(trace);
            client::post_form(&settings, &target, &parts)
        }).map_err(refused)?;
        Ok(Response { status: r.status as i64, headers: r.headers.into_iter().map(|(name, value)| Header { name, value }).collect(), body: r.body })
    }

    /// The exchange, while the program's thread answers its started servers (X-941).
    fn exchange(&self, method: &str, target: &str, headers: &[(String, String)], body: &str) -> Outcome<Response> {
        let (settings, method, target, headers, body) = (self.settings.clone(), method.to_string(), target.to_string(), headers.to_vec(), body.to_string());
        let trace = fortis_runtime::tracing::capture();
        let r = waiting(move || {
            let _trace = fortis_runtime::tracing::activate(trace);
            client::request(&settings, &method, &target, &headers, &body)
        }).map_err(refused)?;
        Ok(Response { status: r.status as i64, headers: r.headers.into_iter().map(|(name, value)| Header { name, value }).collect(), body: r.body })
    }
}

/// `request.log.info(message, field: value, ...)` (R11, MM-RID): one `log` record on the diagnostic plane carrying
/// the request's ID and route, as the host writes its access records; each field is its value's text, as a log
/// statement's is (Q8).
pub fn log<T: AsRef<str> + ?Sized>(logger: &Logger, level: &str, message: &T, function: &str, fields: Vec<(&str, String)>) {
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (json, text) = match &logger.job {
        Some(job) => fortis_runtime::records::job_log(level, message.as_ref(), function, &refs, job, Some(&logger.request)),
        None => fortis_runtime::records::request_log(level, message.as_ref(), function, &refs, &logger.request, &logger.route),
    };
    fortis_runtime::records::write(&json, &text);
}

/// A parameter's value from its JSON wire text (Platform 4.5), `lenient` ignoring object keys its type does not
/// declare, or why it does not decode: the dispatcher's 422 problem.
pub fn decode<T: Codec>(json: &str, r: &Refine, lenient: bool) -> Result<T, Invalid> {
    crate::codec::from_json_param(json, r, lenient).map_err(|e| Invalid { code: e.code, detail: e.detail })
}

/// A handler's result: its JSON wire text.
pub fn encode<T: Codec>(v: &T) -> Body {
    Body { variant: None, json: Some(crate::codec::to_json(v)), ..Body::default() }
}

/// A handler's result holding a `Bytes`, written by its shape (D-2001).
pub fn encode_as<S: crate::codec::Shape<T>, T>(v: &T) -> Body {
    Body { variant: None, json: Some(crate::codec::to_json_as::<S, T>(v)), ..Body::default() }
}

/// A parameter holding a `Bytes`, read by its shape (D-2001).
pub fn decode_as<S: crate::codec::Shape<T>, T>(json: &str, r: &Refine, lenient: bool) -> Result<T, Invalid> {
    crate::codec::from_json_param_as::<S, T>(json, r, lenient).map_err(|e| Invalid { code: e.code, detail: e.detail })
}

/// A handler's result with no body (`Void`).
pub fn empty() -> Body {
    Body { variant: None, json: None, ..Body::default() }
}

/// An envelope's variant (`responses:`): its name and its payload's JSON wire text, None without a payload.
pub fn variant(name: &str, json: Option<String>) -> Body {
    Body { variant: Some(name.to_string()), json, ..Body::default() }
}

/// The payload of an envelope's variant with several fields: an object of their wire texts in declaration order.
pub fn object(fields: Vec<(&str, String)>) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        crate::codec::json_string(k, &mut out);
        out.push(':');
        out.push_str(v);
    }
    out.push('}');
    out
}

/// A request's credential headers as `fortis.security`'s `Credentials` holds them (X-929).
pub fn credentials(headers: &[(String, String)]) -> crate::OrderedMap<String, String> {
    let mut m = crate::OrderedMap::new();
    for (k, v) in headers {
        m.set(k.clone(), v.clone());
    }
    m
}

/// The time an authenticator checks a token against: the clock `run` was given, else the system's.
pub fn now(clock: Option<&crate::host::Clock>) -> Timestamp {
    match clock {
        Some(c) => c.now(),
        None => Timestamp(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64)),
    }
}

/// Monotonic nanoseconds: what a request's duration is measured on.
pub fn now_ns() -> i128 {
    relay::now_ns()
}

/// `fortis.runtime`'s `serve` (Platform 2.3): serves the routes on `port` until SIGTERM or SIGINT and the shutdown
/// that follows, while this thread, the program's, answers the handlers' questions. A request still running at the
/// deadline fails it with `runtime.shutdown_deadline`; a port it cannot bind, with `runtime.port_unavailable`.
#[allow(clippy::too_many_arguments)]
pub fn serve<H: Handlers>(h: &mut H, routes: Vec<Route>, listen: Listen, port: i64, tls: Option<Tls>, authenticator: bool, deadline: Duration, limits: Limits, proxies: &[String], jobs: Option<Arc<fortis_runtime::jobs::Runner>>, origin: &'static str) -> Outcome<()> {
    crate::records::flush();
    let Some(address) = listen.address else {
        return Err(Failure::new(PORT_UNAVAILABLE, origin).with("port", Dyn::Int(port as i128)));
    };
    let mut settings = Settings::new(port as u16, std::time::Duration::from_nanos(deadline.0.max(0) as u64));
    settings.address = address;
    if !limits.valid() { return Err(Failure::new("runtime.bad_limits",origin)); }
    settings.request_limits = limits;
    settings.trusted_proxies = proxies.iter().map(|s| fortis_runtime::request_limits::Cidr::parse(s)).collect::<Option<Vec<_>>>().ok_or_else(|| Failure::new("runtime.bad_proxy", origin))?;
    fortis_runtime::tracing::configure(h.service_name()).map_err(|code| Failure::new(code, origin))?;
    settings.authenticator = authenticator;
    // a table that does not fit its content is found here, before the port is bound, and never by a request (X-1366)
    settings.files = h.files().map_err(|why| Failure::new("runtime.defect", origin).with("reason", Dyn::Str(why)))?;
    settings.tls = tls.map(|t| t.0);
    settings.jobs = jobs;
    let metrics: Metrics = Arc::new(fortis_runtime::metrics::registry());
    match relay::serve_here(h, routes, metrics, settings, relay::stderr_recorder()) {
        Ok(Stopped::Clean) => Ok(()),
        Ok(Stopped::Deadline(unfinished)) => Err(Failure::new(DEADLINE, origin).with("requests", Dyn::Int(unfinished.len() as i128))),
        Err(_) => {
            fortis_runtime::tracing::flush(std::time::Duration::ZERO);
            Err(Failure::new(PORT_UNAVAILABLE, origin).with("port", Dyn::Int(port as i128)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_requests_context_carries_its_id_and_route_to_its_logger() {
        let c = RequestContext::new("r-1", "/orders/{id}");
        assert_eq!((c.id.as_str(), c.route.as_str()), ("r-1", "/orders/{id}"));
        assert_eq!(c.log, Logger { request: "r-1".into(), route: "/orders/{id}".into(), job: None });
    }

    #[test]
    fn a_parameter_decodes_by_its_type_or_names_the_codes_failure() {
        assert_eq!(decode::<i64>("12", &Refine::NONE, false).ok(), Some(12));
        const SMALL: Refine = Refine { lo: Some(1), hi: Some(9), ..Refine::NONE };
        assert_eq!(decode::<i64>("12", &SMALL, false).err().map(|e| e.code), Some("refinement.out_of_range"));
        assert_eq!(decode::<i64>("\"x\"", &Refine::NONE, false).err().map(|e| e.code), Some("codec.invalid"));
        assert_eq!(decode::<String>("\"tea\"", &Refine::NONE, false).ok().as_deref(), Some("tea"));
    }

    #[test]
    fn results_and_envelopes_encode_as_the_wire_says() {
        assert_eq!(encode(&5i64).json.as_deref(), Some("5"));
        assert!(empty().json.is_none() && empty().variant.is_none());
        let b = variant("Created", Some(object(vec![("id", "1".into()), ("name", "\"a\"".into())])));
        assert_eq!((b.variant.as_deref(), b.json.as_deref()), (Some("Created"), Some("{\"id\":1,\"name\":\"a\"}")));
    }

    #[test]
    fn credentials_keep_the_hosts_header_rule() {
        let m = credentials(&[("x-api-key".into(), "k".into()), ("accept".into(), "a, b".into())]);
        assert_eq!(m.get("x-api-key").map(String::as_str), Some("k"));
        assert_eq!(m.get("accept").map(String::as_str), Some("a, b"));
    }
}


#[derive(Clone, Debug, PartialEq)]
pub struct Session { pub handle: String }
#[derive(Clone, Debug, PartialEq)]
pub struct CsrfToken { pub value: String }
impl Show for Session { fn show(&self) -> String { "Session()".into() } }
impl Show for CsrfToken { fn show(&self) -> String { "CsrfToken()".into() } }
impl Session {
    pub fn start<C: Codec>(&self, caller: &C) -> Outcome<()> {
        if self.handle.is_empty() { crate::dynamic_t::<()>("session operation requires a session authenticator"); }
        #[cfg(feature = "data")]
        { fortis_runtime::sessions::start(&self.handle, &crate::codec::to_json(caller)).map_err(crate::data::failure) }
        #[cfg(not(feature = "data"))]
        { let _ = caller; crate::dynamic_t("session operation requires a session authenticator") }
    }
    pub fn end(&self) -> Outcome<()> {
        if self.handle.is_empty() { crate::dynamic_t::<()>("session operation requires a session authenticator"); }
        #[cfg(feature = "data")]
        { fortis_runtime::sessions::end(&self.handle).map_err(crate::data::failure) }
        #[cfg(not(feature = "data"))]
        { crate::dynamic_t("session operation requires a session authenticator") }
    }
}
impl CsrfToken {
    pub fn markup(&self) -> String { fortis_runtime::csrf::markup(&self.value) }
}

#[cfg(feature = "data")]
pub fn cookie_sessions(database: &crate::data::Database, key: &crate::host::Secret<String>, lifetime: Duration, login: &str) -> String {
    fortis_runtime::sessions::configure(database.0.clone(), key.expose(), lifetime.0 as i128, login)
        .unwrap_or_else(|e| crate::dynamic_t(&e.detail))
}
#[cfg(feature = "data")]
pub fn session_caller() -> Option<String> { fortis_runtime::sessions::caller() }
pub fn local_path(value: &str) -> Outcome<String> {
    if !fortis_runtime::web::local_path(value) {
        Err(Failure::new("path.invalid", "").with("text", Dyn::Str(value.into())))
    } else { Ok(value.into()) }
}

/// Await an async route on its request executor; cancellation is mapped only at the host boundary.
pub fn run_handler<F, T>(future: F) -> Result<T, String>
where F: std::future::Future<Output = crate::task::Async<T>> {
    crate::task::request(future, fortis_runtime::request_limits::deadline())
        .map_err(|_| "http.timeout".to_string())
}

#[cfg(test)]
mod async_handler_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn handler_awaits_and_restores_the_outer_executor() {
        let before = crate::task::launched();
        assert_eq!(run_handler(async {
            crate::task::sleep(1_000_000).await?;
            Ok(7)
        }), Ok(7));
        assert_eq!(crate::task::launched(), before);
        assert!(!crate::task::cancelled());
    }

    #[test]
    fn deadline_cancels_a_sleep_and_runs_the_continuation() {
        // the handler must start before the deadline for its continuation to run: on a loaded host 2 ms passed first, now
        // and then, and the handler then rightly never ran (D-2437); the sleep is a minute, so half a second still cuts it
        let deadline = Instant::now() + Duration::from_millis(500);
        let _deadline = fortis_runtime::request_limits::activate(Some(deadline));
        let cleaned = std::cell::Cell::new(false);
        let result: Result<(), String> = run_handler(async {
            let result = crate::task::sleep(60_000_000_000).await;
            cleaned.set(true);
            result
        });
        assert_eq!(result, Err("http.timeout".into()));
        assert!(cleaned.get());
        assert!(!crate::task::cancelled());
    }

    #[cfg(feature = "data")]
    #[test]
    fn cancellation_abandons_a_live_transaction() {
        use crate::data;
        let supplied = crate::test_capabilities::Supplied::new(&["FileSystem"], 42).unwrap();
        let database = data::open(&supplied.file_system(), "request.db").unwrap();
        let db = database.connect().unwrap();
        data::execute(&db, "CREATE TABLE items (id TEXT) STRICT", &[]).unwrap();
        let tx = db.transaction().unwrap();
        data::execute(&tx, "INSERT INTO items VALUES ('pending')", &[]).unwrap();
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() + Duration::from_millis(500)));
        let result: Result<(), String> = run_handler(async move {
            let result = crate::task::sleep(60_000_000_000).await;
            tx.abandon();
            result
        });
        assert_eq!(result, Err("http.timeout".into()));
        drop(_deadline);
        assert!(data::query(&db, "SELECT id FROM items", &[]).unwrap().is_empty());
    }
}

pub use fortis_runtime::dispatch::fallback_body;

#[cfg(test)]
mod public_problem_tests {
    use super::*;
    #[test]
    fn public_problem_encodes_only_the_public_response() {
        let p = PublicProblem { status: 503, code: "test.missing".into(), request_id: "request-1".into() };
        let json = crate::codec::to_json(&p);
        assert!(json.contains("\"status\":503"));
        assert!(json.contains("request-1"));
        assert!(json.contains("test.missing"));
    }
}
