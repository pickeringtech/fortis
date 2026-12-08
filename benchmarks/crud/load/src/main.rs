//! The load generator of the v1.0 CRUD comparisons (PROG-NFR-08 and PROG-NFR-10; benchmarks/PREREGISTRATION-v1.0.md).
//!
//!   crud-load --port P --key K --seed S --items K [--connection close|keep-alive] [--concurrency C]
//!             [--warmup W] --requests N [--mix read=50,count=10,create=15,update=15,delete=10]
//!
//! It sends the same seeded request mix to whichever service listens on 127.0.0.1:P. C clients run at once, closed
//! loop: each sends its next request when its last response has been read whole. Client `c` draws its requests from a
//! splitmix64 stream seeded with `S + c`, so two runs with the same arguments send the same requests in the same order
//! per client. The database holds items 1..=K before the run (the runner writes it); reads and updates go to those
//! items, and each delete removes the oldest item that client has created (a delete with none left becomes a create),
//! so every request has one expected status: 200, or 201 for a create.
//!
//! After W untimed requests per client and a barrier, the measured phase is exactly N requests per client: a fixed
//! count, never a time window, so a faster service does no more work than a slower one and every request completes
//! (none is cut off at a boundary). Throughput is the measured requests over the time from the barrier until the last
//! client's last response. A request is built (method, target, headers and body) before its clock starts; its latency
//! runs from just before it is sent (including the connection, when each request has its own) until its whole
//! response body has been read. Every response must have its expected status and a create's body its new ID; on a
//! kept-alive connection the server must never close it. The run fails (exit 1) on any other outcome, and prints one
//! JSON object on standard output: the counts (with the warm-up's, so that the runner can check the rows and records
//! the service wrote), the statuses, the throughput, the latency percentiles overall and per kind of request, the
//! median latency of each client's first and last tenth of measured requests (a diagnostic of the warm-up), and the
//! CPU its own threads used during the measured requests: the busiest thread's share of that window, which shows a
//! saturated client thread whatever the size of the CPU set, and how many threads it observed (`generator`). A thread
//! reading that fails, is malformed or loses a thread is invalid, never zero: `generator` then says why, and the run
//! fails.
#![forbid(unsafe_code)]

use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::HeaderValue;
use hyper::{Method, Request};
use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

/// The kinds of request, in the order the mix and the report name them.
pub const KINDS: [&str; 5] = ["read", "count", "create", "update", "delete"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Count,
    Create,
    Update,
    Delete,
}

impl Kind {
    fn index(self) -> usize {
        self as usize
    }

    fn expected(self) -> u16 {
        if self == Kind::Create { 201 } else { 200 }
    }
}

/// splitmix64 (Steele, Lea and Flood), the generator DEL-43's edits use.
pub struct SplitMix(u64);

impl SplitMix {
    pub fn new(seed: u64) -> SplitMix {
        SplitMix(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The mix: a percentage per kind, in KINDS order, summing to 100.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mix(pub [u64; 5]);

impl Mix {
    pub fn parse(text: &str) -> Result<Mix, String> {
        let mut m = [0u64; 5];
        for part in text.split(',') {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("bad mix entry {part:?}"))?;
            let i = KINDS.iter().position(|n| *n == k).ok_or_else(|| format!("unknown kind {k:?}"))?;
            m[i] = v.parse().map_err(|_| format!("bad percentage {v:?}"))?;
        }
        if m.iter().sum::<u64>() != 100 {
            return Err("the mix's percentages must sum to 100".into());
        }
        Ok(Mix(m))
    }

    fn kind(&self, roll: u64) -> Kind {
        let mut acc = 0;
        for (i, p) in self.0.iter().enumerate() {
            acc += p;
            if roll < acc {
                return [Kind::Read, Kind::Count, Kind::Create, Kind::Update, Kind::Delete][i];
            }
        }
        Kind::Read
    }
}

/// One request, before its target is known (a delete's target is the client's oldest created item).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub kind: Kind,
    pub id: i64,
    pub name: String,
    pub stock: i64,
}

/// A client's request stream. Every draw is taken for every request, whatever its kind, so a client's stream depends
/// only on the seed and the mix.
pub struct Plan {
    rng: SplitMix,
    mix: Mix,
    items: u64,
    created: VecDeque<i64>,
}

impl Plan {
    pub fn new(seed: u64, mix: Mix, items: u64) -> Plan {
        Plan { rng: SplitMix::new(seed), mix, items, created: VecDeque::new() }
    }

    pub fn next(&mut self) -> Planned {
        let mut kind = self.mix.kind(self.rng.below(100));
        let target = 1 + self.rng.below(self.items) as i64;
        let name = format!("item-{}", self.rng.below(1_000_000));
        let stock = self.rng.below(1_000_001) as i64;
        let id = match kind {
            Kind::Delete => match self.created.pop_front() {
                Some(id) => id,
                None => {
                    kind = Kind::Create;
                    0
                }
            },
            Kind::Create | Kind::Count => 0,
            _ => target,
        };
        Planned { kind, id, name, stock }
    }

    /// Records the ID a create returned, for a later delete.
    pub fn created(&mut self, id: i64) {
        self.created.push_back(id);
    }
}

/// The method, path and body of a planned request.
pub fn request_parts(p: &Planned) -> (Method, String, Option<String>) {
    let body = || Some(format!("{{\"name\":\"{}\",\"stock\":{}}}", p.name, p.stock));
    match p.kind {
        Kind::Read => (Method::GET, format!("/items/{}", p.id), None),
        Kind::Count => (Method::GET, "/items".into(), None),
        Kind::Create => (Method::POST, "/items".into(), body()),
        Kind::Update => (Method::PUT, format!("/items/{}", p.id), body()),
        Kind::Delete => (Method::DELETE, format!("/items/{}", p.id), None),
    }
}

/// The `id` of a created item's body (`{"id":7,...}`).
pub fn created_id(body: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(body).ok()?;
    let rest = text.strip_prefix("{\"id\":")?;
    let end = rest.find(|c: char| !c.is_ascii_digit())?;
    rest[..end].parse().ok().filter(|id| *id > 0)
}

/// The nearest-rank percentile of sorted samples (q in 0..=1).
pub fn percentile(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (q * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub port: u16,
    pub key: String,
    pub seed: u64,
    pub items: u64,
    pub keep_alive: bool,
    pub concurrency: usize,
    pub warmup: usize,
    pub requests: usize,
    pub mix: Mix,
}

pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut o = Options { port: 0, key: String::new(), seed: 1, items: 0, keep_alive: true, concurrency: 1, warmup: 0, requests: 0, mix: Mix([50, 10, 15, 15, 10]) };
    let mut i = 0;
    while i < args.len() {
        let v = args.get(i + 1).ok_or_else(|| format!("{} needs a value", args[i]))?;
        let num = |what: &str| v.parse::<u64>().map_err(|_| format!("{what} is not a number: {v}"));
        match args[i].as_str() {
            "--port" => o.port = num("--port")?.try_into().map_err(|_| "bad port")?,
            "--key" => o.key = v.clone(),
            "--seed" => o.seed = num("--seed")?,
            "--items" => o.items = num("--items")?,
            "--connection" => {
                o.keep_alive = match v.as_str() {
                    "keep-alive" => true,
                    "close" => false,
                    _ => return Err("--connection is keep-alive or close".into()),
                }
            }
            "--concurrency" => o.concurrency = num("--concurrency")? as usize,
            "--warmup" => o.warmup = num("--warmup")? as usize,
            "--requests" => o.requests = num("--requests")? as usize,
            "--mix" => o.mix = Mix::parse(v)?,
            other => return Err(format!("unknown argument {other}")),
        }
        i += 2;
    }
    if o.port == 0 || o.key.is_empty() || o.items == 0 || o.concurrency == 0 || o.requests == 0 {
        return Err("--port, --key, --items, a non-zero --concurrency and a non-zero --requests are required".into());
    }
    Ok(o)
}

/// The CPU time each thread of this process has used, in nanoseconds, by thread ID: the first field of
/// /proc/self/task/TID/schedstat. Read when the measured requests start and when they end. A directory, a thread or
/// a schedstat that cannot be read or parsed makes the whole reading invalid (an error), never a smaller or empty
/// one (Codex's fourth review: failed reads were dropped, and an empty reading gave zero CPU).
pub fn thread_cpu_ns() -> Result<BTreeMap<u64, u64>, String> {
    thread_cpu_ns_in(std::path::Path::new("/proc/self/task"))
}

/// `thread_cpu_ns` of the task directory `dir`.
pub fn thread_cpu_ns_in(dir: &std::path::Path) -> Result<BTreeMap<u64, u64>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    thread_times(entries.map(|entry| {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok((entry.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(entry.path().join("schedstat"))))
    }))
}

/// Each thread's nanoseconds from what was read for it: its directory's name and its schedstat (the raw readings,
/// whatever read them). Any entry that failed, a name that is not a thread ID, a schedstat that could not be read or
/// is malformed, or no thread at all, is an error.
pub fn thread_times<I>(entries: I) -> Result<BTreeMap<u64, u64>, String>
where
    I: IntoIterator<Item = Result<(String, io::Result<String>), String>>,
{
    let mut out = BTreeMap::new();
    for entry in entries {
        let (name, text) = entry?;
        let tid: u64 = name.parse().map_err(|_| format!("a task named {name:?}"))?;
        let text = text.map_err(|e| format!("thread {tid}'s schedstat: {e}"))?;
        let ns = schedstat_ns(&text).ok_or_else(|| format!("thread {tid}'s schedstat is {:?}", text.trim()))?;
        out.insert(tid, ns);
    }
    if out.is_empty() {
        return Err("no thread of this process could be read".into());
    }
    Ok(out)
}

/// The nanoseconds a thread has run, from its schedstat line (`run_ns wait_ns slices`): exactly three unsigned
/// integers, or None.
pub fn schedstat_ns(text: &str) -> Option<u64> {
    let fields: Vec<u64> = text.split_whitespace().map(|f| f.parse().ok()).collect::<Option<_>>()?;
    if fields.len() == 3 { Some(fields[0]) } else { None }
}

/// What the generator's threads used over its measured window.
#[derive(Debug, PartialEq)]
pub struct Usage {
    /// The busiest thread's share of the window.
    pub busiest_share: f64,
    /// Every thread's CPU seconds together.
    pub cpu_s: f64,
    /// How many threads ran in the window.
    pub ran: usize,
    /// How many threads the window's end observed.
    pub observed: usize,
}

/// What the threads used between two readings over a window of `window_ns`. A thread that started in between counts
/// from zero; a thread the first reading saw and the second did not (its CPU in the window is unknown), a counter
/// that went backwards, or an empty window, is an error: the observation is incomplete, never a smaller figure.
pub fn thread_use(before: &BTreeMap<u64, u64>, after: &BTreeMap<u64, u64>, window_ns: u64) -> Result<Usage, String> {
    if window_ns == 0 {
        return Err("an empty measured window".into());
    }
    let lost: Vec<&u64> = before.keys().filter(|tid| !after.contains_key(tid)).collect();
    if !lost.is_empty() {
        return Err(format!("threads {lost:?} ended inside the measured window"));
    }
    let mut used = Vec::with_capacity(after.len());
    for (tid, ns) in after {
        let start = before.get(tid).copied().unwrap_or(0);
        used.push(ns.checked_sub(start).ok_or_else(|| format!("thread {tid}'s CPU time went from {start} to {ns}"))?);
    }
    let busiest = used.iter().copied().max().unwrap_or(0);
    Ok(Usage {
        busiest_share: busiest as f64 / window_ns as f64,
        cpu_s: used.iter().sum::<u64>() as f64 / 1e9,
        ran: used.iter().filter(|n| **n > 0).count(),
        observed: after.len(),
    })
}

/// The report's `generator` object: the window and what the threads used in it, or, when the observation was
/// invalid, why (and the run then fails).
pub fn generator_json(window_s: f64, usage: &Result<Usage, String>) -> String {
    match usage {
        Ok(u) => format!(
            "{{\"window_s\": {window_s:.6}, \"busiest_thread_share\": {:.4}, \"cpu_s\": {:.6}, \"threads_ran\": {}, \"threads_observed\": {}, \"threads_lost\": 0}}",
            u.busiest_share, u.cpu_s, u.ran, u.observed
        ),
        Err(why) => format!("{{\"window_s\": {window_s:.6}, \"invalid\": {}}}", quote(why)),
    }
}

/// A whole request body, sent as one frame.
struct Full(Option<Bytes>);

impl Body for Full {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(self.0.take().filter(|b| !b.is_empty()).map(|b| Ok(Frame::data(b))))
    }

    fn is_end_stream(&self) -> bool {
        self.0.as_ref().map_or(true, |b| b.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.0.as_ref().map_or(0, |b| b.len() as u64))
    }
}

/// A Tokio stream as hyper's I/O.
struct Io(TcpStream);

impl hyper::rt::Read for Io {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, mut buf: hyper::rt::ReadBufCursor<'_>) -> Poll<io::Result<()>> {
        let mut tmp = [0u8; 8192];
        let n = buf.remaining().min(tmp.len());
        let mut rb = ReadBuf::new(&mut tmp[..n]);
        match Pin::new(&mut self.0).poll_read(cx, &mut rb) {
            Poll::Ready(Ok(())) => {
                buf.put_slice(rb.filled());
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl hyper::rt::Write for Io {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

type Sender = hyper::client::conn::http1::SendRequest<Full>;

async fn connect(port: u16) -> io::Result<Sender> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.set_nodelay(true)?;
    let (sender, conn) = hyper::client::conn::http1::handshake(Io(stream)).await.map_err(io::Error::other)?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender)
}

/// One client's outcome.
#[derive(Default)]
struct Tally {
    /// (kind, latency in nanoseconds) of each measured request, in the order they were sent
    samples: Vec<(u8, u64)>,
    statuses: BTreeMap<u16, u64>,
    unexpected: Vec<String>,
    errors: Vec<String>,
    reconnects: u64,
    /// every request sent, the warm-up's included, and the creates and deletes that succeeded (the rows they changed)
    sent: u64,
    created: u64,
    deleted: u64,
    /// when this client's last measured response had been read
    finished: Option<Instant>,
}

struct Client {
    opts: Arc<Options>,
    plan: Plan,
    sender: Option<Sender>,
    host: HeaderValue,
    key: HeaderValue,
}

impl Client {
    /// The request of a planned step, whole, before any clock starts.
    fn request(&self, method: Method, path: &str, body: Option<String>) -> Result<Request<Full>, String> {
        let mut req = Request::builder().method(method).uri(path).header("host", self.host.clone()).header("x-api-key", self.key.clone());
        if body.is_some() {
            req = req.header("content-type", HeaderValue::from_static("application/json"));
        }
        if !self.opts.keep_alive {
            req = req.header("connection", HeaderValue::from_static("close"));
        }
        req.body(Full(body.map(Bytes::from))).map_err(|e| e.to_string())
    }

    /// Sends one built request and reads its response whole: the status and the body, or the transport's error. A
    /// kept-alive connection the server closed is replaced, and counted: the run then fails.
    async fn exchange(&mut self, req: Request<Full>, tally: &mut Tally) -> Result<(u16, Vec<u8>), String> {
        if self.sender.as_ref().is_some_and(|s| s.is_closed()) {
            self.sender = None;
            tally.reconnects += 1;
        }
        let mut sender = match self.sender.take() {
            Some(s) => s,
            None => connect(self.opts.port).await.map_err(|e| format!("connect: {e}"))?,
        };
        std::future::poll_fn(|cx| sender.poll_ready(cx)).await.map_err(|e| format!("ready: {e}"))?;
        let response = sender.send_request(req).await.map_err(|e| format!("send: {e}"))?;
        let status = response.status().as_u16();
        let mut incoming: Incoming = response.into_body();
        let mut out = Vec::with_capacity(64);
        while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut incoming).poll_frame(cx)).await {
            if let Ok(data) = frame.map_err(|e| format!("body: {e}"))?.into_data() {
                out.extend_from_slice(&data);
            }
        }
        if self.opts.keep_alive {
            self.sender = Some(sender);
        }
        Ok((status, out))
    }

    /// Plans, builds, sends and checks one request: its kind, its status (none on a transport error), whether it had
    /// its expected outcome, and its latency. The clock runs only around `exchange`. What went wrong is kept in
    /// `tally`, in the warm-up too.
    async fn step(&mut self, tally: &mut Tally) -> (Kind, Option<u16>, bool, u64) {
        let p = self.plan.next();
        let (method, path, body) = request_parts(&p);
        tally.sent += 1;
        let req = match self.request(method.clone(), &path, body) {
            Ok(r) => r,
            Err(e) => {
                tally.errors.push(format!("{method} {path}: {e}"));
                return (p.kind, None, false, 0);
            }
        };
        let started = Instant::now();
        let outcome = self.exchange(req, tally).await;
        let took = started.elapsed().as_nanos() as u64;
        match outcome {
            Err(e) => {
                tally.errors.push(format!("{method} {path}: {e}"));
                (p.kind, None, false, took)
            }
            Ok((status, body)) => {
                if status != p.kind.expected() {
                    let shown: String = String::from_utf8_lossy(&body).chars().take(200).collect();
                    tally.unexpected.push(format!("{method} {path}: {status} {shown}"));
                    return (p.kind, Some(status), false, took);
                }
                match p.kind {
                    Kind::Create => match created_id(&body) {
                        Some(id) => {
                            self.plan.created(id);
                            tally.created += 1;
                        }
                        None => {
                            tally.unexpected.push(format!("{method} {path}: no ID in {}", String::from_utf8_lossy(&body)));
                            return (p.kind, Some(status), false, took);
                        }
                    },
                    Kind::Delete => tally.deleted += 1,
                    _ => {}
                }
                (p.kind, Some(status), true, took)
            }
        }
    }
}

/// When the measured requests started: the threads' CPU times (or why they could not be read), then the clock.
type Start = Arc<std::sync::OnceLock<(Result<BTreeMap<u64, u64>, String>, Instant)>>;

async fn run_client(opts: Arc<Options>, index: usize, barrier: Arc<tokio::sync::Barrier>, start: Start) -> Tally {
    let host = HeaderValue::from_str(&format!("127.0.0.1:{}", opts.port)).expect("an ASCII host");
    let key = HeaderValue::from_str(&opts.key).unwrap_or_else(|_| HeaderValue::from_static("invalid"));
    let mut client = Client { plan: Plan::new(opts.seed.wrapping_add(index as u64), opts.mix.clone(), opts.items), opts: opts.clone(), sender: None, host, key };
    let mut tally = Tally { samples: Vec::with_capacity(opts.requests), ..Tally::default() };
    for _ in 0..opts.warmup {
        client.step(&mut tally).await;
    }
    barrier.wait().await;
    start.get_or_init(|| (thread_cpu_ns(), Instant::now()));
    for _ in 0..opts.requests {
        let (kind, status, ok, took) = client.step(&mut tally).await;
        if let Some(s) = status {
            *tally.statuses.entry(s).or_default() += 1;
        }
        if ok {
            tally.samples.push((kind.index() as u8, took));
        }
    }
    tally.finished = Some(Instant::now());
    tally
}

fn stats_json(sorted: &[u64]) -> String {
    let mean = if sorted.is_empty() { 0 } else { (sorted.iter().map(|&x| x as u128).sum::<u128>() / sorted.len() as u128) as u64 };
    format!(
        "{{\"count\": {}, \"min\": {}, \"p50\": {}, \"p90\": {}, \"p95\": {}, \"p99\": {}, \"p999\": {}, \"max\": {}, \"mean\": {}}}",
        sorted.len(),
        sorted.first().copied().unwrap_or(0),
        percentile(sorted, 0.50),
        percentile(sorted, 0.90),
        percentile(sorted, 0.95),
        percentile(sorted, 0.99),
        percentile(sorted, 0.999),
        sorted.last().copied().unwrap_or(0),
        mean
    )
}

/// The median latency of each client's first and of its last tenth of measured requests, pooled over the clients:
/// when the warm-up was enough, the two are close.
pub fn drift(clients: &[Vec<u64>]) -> (u64, u64) {
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for samples in clients {
        let n = samples.len().div_ceil(10);
        first.extend_from_slice(&samples[..n.min(samples.len())]);
        last.extend_from_slice(&samples[samples.len() - n.min(samples.len())..]);
    }
    first.sort_unstable();
    last.sort_unstable();
    (percentile(&first, 0.5), percentile(&last, 0.5))
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(o) => Arc::new(o),
        Err(e) => {
            eprintln!("crud-load: {e}");
            std::process::exit(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a Tokio runtime");
    let barrier = Arc::new(tokio::sync::Barrier::new(opts.concurrency));
    let start: Start = Arc::new(std::sync::OnceLock::new());
    let tallies: Vec<Tally> = runtime.block_on(async {
        let handles: Vec<_> = (0..opts.concurrency).map(|i| tokio::spawn(run_client(opts.clone(), i, barrier.clone(), start.clone()))).collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap_or_default());
        }
        out
    });
    let after = thread_cpu_ns();
    let last = tallies.iter().filter_map(|t| t.finished).max();
    let elapsed = match (start.get(), last) {
        (Some((_, t0)), Some(end)) => end.saturating_duration_since(*t0),
        _ => Duration::ZERO,
    };
    let (usage, window_s) = match start.get() {
        Some((before, t0)) => {
            let window = t0.elapsed();
            let usage = match (before, &after) {
                (Ok(b), Ok(a)) => thread_use(b, a, window.as_nanos() as u64),
                (Err(e), _) => Err(format!("at the window's start: {e}")),
                (_, Err(e)) => Err(format!("at the window's end: {e}")),
            };
            (usage, window.as_secs_f64())
        }
        None => (Err("the measured window never started".into()), 0.0),
    };
    let mut all: Vec<u64> = Vec::new();
    let mut by_kind: Vec<Vec<u64>> = vec![Vec::new(); KINDS.len()];
    let mut per_client: Vec<Vec<u64>> = Vec::new();
    let mut statuses: BTreeMap<u16, u64> = BTreeMap::new();
    let (mut unexpected, mut errors, mut reconnects) = (Vec::new(), Vec::new(), 0);
    let (mut sent, mut created, mut deleted) = (0u64, 0u64, 0u64);
    for t in tallies {
        per_client.push(t.samples.iter().map(|(_, ns)| *ns).collect());
        for (k, ns) in t.samples {
            all.push(ns);
            by_kind[k as usize].push(ns);
        }
        for (s, n) in t.statuses {
            *statuses.entry(s).or_default() += n;
        }
        unexpected.extend(t.unexpected);
        errors.extend(t.errors);
        reconnects += t.reconnects;
        sent += t.sent;
        created += t.created;
        deleted += t.deleted;
    }
    if opts.keep_alive && reconnects > 0 {
        errors.push(format!("the server closed {reconnects} kept-alive connections"));
    }
    if let Err(why) = &usage {
        errors.push(format!("the generator's own CPU could not be observed: {why}"));
    }
    all.sort_unstable();
    for v in &mut by_kind {
        v.sort_unstable();
    }
    let (first_tenth, last_tenth) = drift(&per_client);
    let secs = elapsed.as_secs_f64();
    let kinds: Vec<String> = KINDS.iter().zip(&by_kind).map(|(k, v)| format!("{}: {}", quote(k), stats_json(v))).collect();
    let statuses: Vec<String> = statuses.iter().map(|(s, n)| format!("\"{s}\": {n}")).collect();
    let examples: Vec<String> = unexpected.iter().chain(errors.iter()).take(10).map(|s| quote(s)).collect();
    println!(
        "{{\"schema\": \"crud-load/v4\", \"seed\": {}, \"items\": {}, \"connection\": \"{}\", \"concurrency\": {}, \"warmup_per_client\": {}, \"requests_per_client\": {}, \"mix\": {{{}}}, \"sent\": {sent}, \"created\": {created}, \"deleted\": {deleted}, \"measured\": {}, \"elapsed_s\": {:.6}, \"throughput_rps\": {:.3}, \"latency_ns\": {}, \"by_kind\": {{{}}}, \"drift\": {{\"first_tenth_p50\": {first_tenth}, \"last_tenth_p50\": {last_tenth}}}, \"statuses\": {{{}}}, \"unexpected\": {}, \"errors\": {}, \"reconnects\": {}, \"generator\": {}, \"examples\": [{}]}}",
        opts.seed,
        opts.items,
        if opts.keep_alive { "keep-alive" } else { "close" },
        opts.concurrency,
        opts.warmup,
        opts.requests,
        KINDS.iter().zip(opts.mix.0).map(|(k, p)| format!("{}: {p}", quote(k))).collect::<Vec<_>>().join(", "),
        all.len(),
        secs,
        if secs > 0.0 { all.len() as f64 / secs } else { 0.0 },
        stats_json(&all),
        kinds.join(", "),
        statuses.join(", "),
        unexpected.len(),
        errors.len(),
        reconnects,
        generator_json(window_s, &usage),
        examples.join(", ")
    );
    std::process::exit(if unexpected.is_empty() && errors.is_empty() { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds (read, count, create, update, delete) two clients seeded 20261129 and 20261130 send in 1,100
    /// requests each.
    const PLANNED_COUNTS: [u64; 5] = [1051, 241, 366, 324, 218];

    #[test]
    fn splitmix_matches_its_published_sequence() {
        // the first outputs for seed 1234567 (the reference implementation's test vector)
        let mut r = SplitMix::new(1234567);
        assert_eq!([r.next(), r.next(), r.next()], [6457827717110365317, 3203168211198807973, 9817491932198370423]);
    }

    #[test]
    fn a_plan_depends_only_on_its_seed() {
        let mix = Mix::parse("read=50,count=10,create=15,update=15,delete=10").unwrap();
        let mut a = Plan::new(7, mix.clone(), 1000);
        let mut b = Plan::new(7, mix.clone(), 1000);
        let mut c = Plan::new(8, mix, 1000);
        let xs: Vec<Planned> = (0..200).map(|_| a.next()).collect();
        assert_eq!(xs, (0..200).map(|_| b.next()).collect::<Vec<_>>());
        assert_ne!(xs, (0..200).map(|_| c.next()).collect::<Vec<_>>());
        assert!(xs.iter().all(|p| p.kind == Kind::Create || p.kind == Kind::Count || (1..=1000).contains(&p.id) || p.kind == Kind::Delete));
    }

    #[test]
    fn deletes_take_the_oldest_created_item_or_become_creates() {
        let mut p = Plan::new(1, Mix([0, 0, 0, 0, 100]), 10);
        assert_eq!(p.next().kind, Kind::Create);
        p.created(41);
        p.created(42);
        let d = p.next();
        assert_eq!((d.kind, d.id), (Kind::Delete, 41));
        assert_eq!(p.next().id, 42);
        assert_eq!(p.next().kind, Kind::Create);
    }

    #[test]
    fn the_mix_follows_its_percentages() {
        let mut p = Plan::new(3, Mix([50, 10, 15, 15, 10]), 1000);
        let mut counts = [0usize; 5];
        for i in 0..100_000 {
            let x = p.next();
            if x.kind == Kind::Create {
                p.created(i + 1);
            }
            counts[x.kind.index()] += 1;
        }
        let pct: Vec<usize> = counts.iter().map(|c| (c + 500) / 1000).collect();
        assert_eq!(pct, vec![50, 10, 15, 15, 10]);
    }

    #[test]
    fn requests_and_bodies() {
        let p = Planned { kind: Kind::Update, id: 3, name: "item-9".into(), stock: 7 };
        assert_eq!(request_parts(&p), (Method::PUT, "/items/3".into(), Some(r#"{"name":"item-9","stock":7}"#.into())));
        assert_eq!(created_id(br#"{"id":17,"name":"a","stock":1}"#), Some(17));
        assert_eq!(created_id(br#"{"name":"a"}"#), None);
    }

    #[test]
    fn nearest_rank_percentiles() {
        let xs: Vec<u64> = (1..=100).collect();
        assert_eq!((percentile(&xs, 0.5), percentile(&xs, 0.95), percentile(&xs, 0.99), percentile(&xs, 1.0)), (50, 95, 99, 100));
        assert_eq!(percentile(&[5], 0.999), 5);
        assert_eq!(percentile(&[], 0.5), 0);
    }

    #[test]
    fn arguments() {
        let a: Vec<String> = "--port 9 --key k --items 10 --requests 5 --connection close --concurrency 2".split(' ').map(String::from).collect();
        let o = parse_args(&a).unwrap();
        assert_eq!((o.port, o.keep_alive, o.concurrency, o.requests), (9, false, 2, 5));
        assert!(parse_args(&a[..6]).is_err());
        // a time window is no longer a workload: the count is fixed
        let window: Vec<String> = "--port 9 --key k --items 10 --duration 1".split(' ').map(String::from).collect();
        assert!(parse_args(&window).is_err());
        let none: Vec<String> = "--port 9 --key k --items 10".split(' ').map(String::from).collect();
        assert!(parse_args(&none).is_err());
        assert!(Mix::parse("read=50,count=50,create=1").is_err());
    }

    #[test]
    fn thread_times_give_the_busiest_threads_share_of_the_window() {
        assert_eq!(schedstat_ns("479570 3967 2\n"), Some(479_570));
        let before = BTreeMap::from([(1, 1_000), (2, 5_000)]);
        let after = BTreeMap::from([(1, 501_000), (2, 105_000), (3, 50_000)]);
        let u = thread_use(&before, &after, 1_000_000).unwrap();
        assert_eq!((u.busiest_share, u.ran, u.observed), (0.5, 3, 3));
        assert!((u.cpu_s - 650_000.0 / 1e9).abs() < 1e-12);
        // the test harness runs other tests on threads that end while this reads (one can end between the listing and
        // its schedstat, which is then an error, as it must be), so the live reading is retried here; the generator's
        // own threads are Tokio's fixed workers and the main thread, which do not end inside a run
        let mine = (0..1000).find_map(|_| thread_cpu_ns().ok()).expect("this test's own threads are readable");
        assert!(!mine.is_empty());
        let json = generator_json(1.0, &Ok(u));
        assert!(json.contains("\"threads_observed\": 3") && json.contains("\"threads_lost\": 0"), "{json}");
    }

    #[test]
    fn a_thread_reading_that_is_missing_or_malformed_is_invalid_never_zero() {
        // Codex's fourth review: failed reads were dropped, and an empty reading gave zero CPU, a zero busiest-thread
        // share and no threads, which passed. Each raw reading below is mocked unavailable or malformed.
        for text in ["", "479570", "479570 3967", "x 1 2", "1 2 3 4", "-5 1 2"] {
            assert_eq!(schedstat_ns(text), None, "{text:?}");
        }
        let ok = |tid: &str, text: &str| Ok((tid.to_string(), Ok(text.to_string())));
        assert_eq!(thread_times(vec![ok("7", "10 0 1"), ok("8", "20 0 1")]), Ok(BTreeMap::from([(7, 10), (8, 20)])));
        let unreadable = Ok(("9".to_string(), Err(io::Error::new(io::ErrorKind::NotFound, "gone"))));
        let cases: Vec<Vec<Result<(String, io::Result<String>), String>>> = vec![
            vec![],                                                // no thread at all
            vec![ok("7", "10 0 1"), unreadable],                   // a schedstat that cannot be read
            vec![ok("7", "10 0 1"), ok("8", "")],                  // an empty schedstat
            vec![ok("7", "10 0 1"), ok("self", "20 0 1")],         // a task that is not a thread ID
            vec![ok("7", "10 0 1"), Err("readdir failed".into())], // the directory's listing failed part-way
        ];
        for entries in cases {
            assert!(thread_times(entries).is_err());
        }
        // the task directory itself cannot be read
        assert!(thread_cpu_ns_in(std::path::Path::new("/proc/self/task/no-such-thread")).is_err());
        // a thread lost inside the window, a counter that went backwards, and an empty window
        let before = BTreeMap::from([(1, 1_000), (2, 5_000)]);
        assert!(thread_use(&before, &BTreeMap::from([(1, 2_000)]), 1_000).is_err());
        assert!(thread_use(&before, &BTreeMap::from([(1, 500), (2, 6_000)]), 1_000).is_err());
        assert!(thread_use(&before, &before, 0).is_err());
        // and the report then says why, with no figure, so the runner refuses it
        let json = generator_json(1.0, &Err("thread 9's schedstat: gone".into()));
        assert!(json.contains("\"invalid\"") && !json.contains("cpu_s"), "{json}");
    }

    #[test]
    fn a_plans_kinds_are_what_the_runner_expects() {
        // crud_bench.py's `planned` replays the same plan; tests/python/performance/test_v1_apparatus.py holds the same
        // counts for the same seeds
        let mix = Mix::parse("read=50,count=10,create=15,update=15,delete=10").unwrap();
        let mut counts = [0u64; 5];
        let mut created = 0u64;
        for client in 0..2u64 {
            let mut plan = Plan::new(20261129 + client, mix.clone(), 1000);
            for _ in 0..1100 {
                let p = plan.next();
                counts[p.kind.index()] += 1;
                if p.kind == Kind::Create {
                    created += 1;
                    plan.created(created as i64);
                }
            }
        }
        assert_eq!(counts, PLANNED_COUNTS);
    }

    #[test]
    fn drift_compares_each_clients_first_and_last_tenth() {
        let steady: Vec<Vec<u64>> = vec![(0..100).map(|_| 10).collect(), (0..100).map(|_| 10).collect()];
        assert_eq!(drift(&steady), (10, 10));
        // a client still warming up: its first tenth is slow
        let warming: Vec<u64> = (0..100).map(|i| if i < 10 { 50 } else { 10 }).collect();
        assert_eq!(drift(&[warming]), (50, 10));
        assert_eq!(drift(&[vec![7]]), (7, 7));
        assert_eq!(drift(&[]), (0, 0));
    }
}
