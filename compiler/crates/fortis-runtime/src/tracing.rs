//! Bounded OTLP/HTTP JSON tracing (Platform 6.6; v0.5 R1/R2). Only permitted, caller-supplied attributes enter
//! this module. Export credentials are deliberately neither Debug nor included in any diagnostic.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BAD_TELEMETRY: &str = "runtime.bad_telemetry";
pub const QUEUE_CAPACITY: usize = 2048;
pub const BATCH_SIZE: usize = 512;
const INTERVAL: Duration = Duration::from_secs(5);
/// The toolchain's version, the resource's `telemetry.sdk.version` (Platform 6.6; X-1412): this crate's, which is the
/// workspace's, as `fortis --version` prints it.
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

fn service_version_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}
/// The package's `version:`, the resource's `service.version` (Platform 6.6; X-1412), set by the program's launcher
/// before the program runs: the VM from the manifest of the package it runs, a native executable from the version
/// its `main` was built with. A program that is a single file sets none, and its resource has no `service.version`.
pub fn set_service_version(version: &str) {
    *service_version_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(version.to_string()).filter(|v| !v.is_empty());
}
pub fn service_version() -> Option<String> { service_version_slot().lock().unwrap_or_else(|e| e.into_inner()).clone() }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: bool,
    pub tracestate: Option<String>,
}
impl Context {
    /// W3C Trace Context level 1, version 00. Uppercase hex, extra bytes and zero IDs are invalid.
    pub fn parse(parent: &str, state: Option<&str>) -> Option<Self> {
        let p = parent.as_bytes();
        if p.len() != 55 || &p[..3] != b"00-" || p[35] != b'-' || p[52] != b'-' {
            return None;
        }
        let hex = |s: &[u8]| s.iter().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
        if !hex(&p[3..35]) || !hex(&p[36..52]) || !hex(&p[53..55]) || p[3..35].iter().all(|b| *b == b'0') || p[36..52].iter().all(|b| *b == b'0') {
            return None;
        }
        Some(Self { trace_id: parent[3..35].into(), span_id: parent[36..52].into(), sampled: u8::from_str_radix(&parent[53..55], 16).ok()? & 1 != 0, tracestate: state.and_then(tracestate) })
    }
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![("traceparent".into(), format!("00-{}-{}-{:02x}", self.trace_id, self.span_id, u8::from(self.sampled)))];
        if let Some(s) = self.tracestate.as_ref().filter(|s| !s.is_empty()) { h.push(("tracestate".into(), s.clone())); }
        h
    }
}

fn tracestate(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > 512 { return None; }
    let members: Vec<_> = value.split(',').filter(|member| !member.trim_matches([' ', '\t']).is_empty()).collect();
    let mut keys = std::collections::HashSet::new();
    let tail = |s: &str| s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_*/-".contains(&b));
    let key_part = |s: &str, max: usize, digit: bool| !s.is_empty() && s.len() <= max &&
        (s.as_bytes()[0].is_ascii_lowercase() || digit && s.as_bytes()[0].is_ascii_digit()) && tail(s);
    for member in &members {
        let (key, val) = member.trim_matches([' ', '\t']).split_once('=')?;
        let valid_key = if let Some((tenant, system)) = key.split_once('@') {
            key_part(tenant, 241, true) && key_part(system, 14, false)
        } else { key_part(key, 256, false) };
        if !valid_key || !keys.insert(key) || val.is_empty() || val.len() > 256 ||
            !val.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b',' && b != b'=') { return None; }
    }
    Some(members[..members.len().min(32)].join(","))
}

thread_local! {
    static CURRENT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}
pub fn suppressed() -> bool { SUPPRESSED.with(Cell::get) }
pub fn with_suppressed<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore { fn drop(&mut self) { SUPPRESSED.with(|s| s.set(self.0)); } }
    let _restore = Restore(SUPPRESSED.with(|s| s.replace(true)));
    f()
}
pub fn capture() -> Option<Context> {
    if suppressed() { None } else { CURRENT.with(|s| s.borrow().clone()) }
}
pub struct Guard { previous: Option<Context>, _thread: std::marker::PhantomData<std::rc::Rc<()>> }
impl Drop for Guard { fn drop(&mut self) { CURRENT.with(|s| *s.borrow_mut() = self.previous.take()); } }
pub fn activate(context: Option<Context>) -> Guard {
    Guard { previous: CURRENT.with(|s| s.replace(context)), _thread: std::marker::PhantomData }
}
pub fn current_trace() -> Option<String> {
    if suppressed() { return None; }
    CURRENT.with(|s| s.borrow().as_ref().map(|c| c.trace_id.clone()))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Attribute { String(String), Int(i64) }
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sampler { parent_based: bool, ratio: f64 }
impl Sampler {
    fn parse(name: &str, arg: Option<&str>) -> Self {
        let (parent_based, root) = match name.strip_prefix("parentbased_") { Some(s) => (true, s), None => (false, name) };
        let ratio = match root {
            "always_on" => 1.0,
            "always_off" => 0.0,
            "traceidratio" => arg.and_then(|s| s.parse::<f64>().ok()).filter(|f| f.is_finite() && (0.0..=1.0).contains(f)).unwrap_or(1.0),
            _ => return Self { parent_based: true, ratio: 1.0 },
        };
        Self { parent_based, ratio }
    }
    fn sampled(self, trace: &str, parent: Option<&Context>) -> bool {
        if self.parent_based { if let Some(p) = parent { return p.sampled; } }
        if self.ratio == 0.0 { return false; }
        if self.ratio == 1.0 { return true; }
        // Standard TraceIdRatioBased: compare the low 63 bits with ratio * 2^63.
        let value = u64::from_str_radix(&trace[16..], 16).unwrap_or(0) & 0x7fff_ffff_ffff_ffff;
        value < (self.ratio * 9_223_372_036_854_775_808.0) as u64
    }
}
struct Config {
    endpoint: String,
    headers: Vec<(String, String)>,
    timeout: Duration,
    service: String,
    version: Option<String>,
    instance: String,
    sampler: Sampler,
}
fn nonempty(get: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> { get(key).filter(|s| !s.is_empty()) }
impl Config {
    fn read(read: impl Fn(&str) -> Result<Option<String>, &'static str>, service: &str, instance: &str) -> Result<Option<Self>, &'static str> {
        let keys = ["OTEL_SDK_DISABLED", "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL", "OTEL_EXPORTER_OTLP_PROTOCOL",
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "OTEL_EXPORTER_OTLP_ENDPOINT", "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
            "OTEL_EXPORTER_OTLP_HEADERS", "OTEL_EXPORTER_OTLP_TIMEOUT", "OTEL_TRACES_SAMPLER", "OTEL_TRACES_SAMPLER_ARG", "OTEL_SERVICE_NAME"];
        let values = keys.iter().map(|key| Ok((*key, read(key)?))).collect::<Result<std::collections::HashMap<_,_>, &'static str>>()?;
        let get = |key: &str| values.get(key).cloned().flatten();
        if nonempty(&get, "OTEL_SDK_DISABLED").is_some_and(|s| s.eq_ignore_ascii_case("true")) { return Ok(None); }
        let protocol = nonempty(&get, "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL").or_else(|| nonempty(&get, "OTEL_EXPORTER_OTLP_PROTOCOL"));
        if protocol.is_some_and(|p| p != "http/json") { return Err(BAD_TELEMETRY); }
        let endpoint = nonempty(&get, "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").or_else(|| nonempty(&get, "OTEL_EXPORTER_OTLP_ENDPOINT").map(|s| append_trace_path(&s)));
        let Some(endpoint) = endpoint else { return Ok(None); };
        crate::client::parse_url(&endpoint, None).map_err(|_| BAD_TELEMETRY)?;
        let headers = nonempty(&get, "OTEL_EXPORTER_OTLP_TRACES_HEADERS").or_else(|| nonempty(&get, "OTEL_EXPORTER_OTLP_HEADERS")).map(|s| parse_headers(&s)).transpose()?.unwrap_or_default();
        let millis = nonempty(&get, "OTEL_EXPORTER_OTLP_TIMEOUT").unwrap_or_else(|| "10000".into()).parse::<f64>().map_err(|_| BAD_TELEMETRY)?;
        if !millis.is_finite() || millis <= 0.0 { return Err(BAD_TELEMETRY); }
        let nanos = millis * 1_000_000.0;
        if !nanos.is_finite() || nanos < 1.0 || nanos >= 9_223_372_036_854_775_808.0 { return Err(BAD_TELEMETRY); }
        let timeout = Duration::from_nanos(nanos as u64);
        let name = nonempty(&get, "OTEL_TRACES_SAMPLER").unwrap_or_else(|| "parentbased_always_on".into());
        if !["always_on", "always_off", "traceidratio", "parentbased_always_on", "parentbased_always_off", "parentbased_traceidratio"].contains(&name.as_str()) { return Err(BAD_TELEMETRY); }
        let arg = nonempty(&get, "OTEL_TRACES_SAMPLER_ARG");
        if name.ends_with("traceidratio") {
            let ratio = arg.as_deref().unwrap_or("1").parse::<f64>().map_err(|_| BAD_TELEMETRY)?;
            if !ratio.is_finite() || !(0.0..=1.0).contains(&ratio) { return Err(BAD_TELEMETRY); }
        }
        let sampler = Sampler::parse(&name, arg.as_deref());
        Ok(Some(Self { endpoint, headers, timeout, sampler, service: nonempty(&get, "OTEL_SERVICE_NAME").unwrap_or_else(|| service.into()), version: service_version(), instance: instance.into() }))
    }
}
fn append_trace_path(base: &str) -> String {
    let (path, suffix) = base.find(['?', '#']).map(|i| base.split_at(i)).unwrap_or((base, ""));
    format!("{}/v1/traces{suffix}", path.trim_end_matches('/'))
}
// Preserve number tokens as strings before using the bounded diagnostic JSON parser. Validate
// RFC 8259 number syntax here; the parser still validates the complete document and its strings.
// This keeps huge counts (and unrelated fractional numbers) from invalidating a valid response.
fn collector_json(body: &str) -> Option<fortis_diag::Json> {
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => { i += 1; break; }
                    _ => i += 1,
                }
            }
            out.extend_from_slice(bytes.get(start..i)?);
        } else if bytes[i] == b'-' || bytes[i].is_ascii_digit() {
            let start = i;
            if bytes[i] == b'-' { i += 1; }
            match bytes.get(i)? {
                b'0' => i += 1,
                b'1'..=b'9' => while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; },
                _ => return None,
            }
            if bytes.get(i).is_some_and(u8::is_ascii_digit) { return None; }
            if bytes.get(i) == Some(&b'.') {
                i += 1;
                let first = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
                if i == first { return None; }
            }
            if matches!(bytes.get(i), Some(b'e' | b'E')) {
                i += 1;
                if matches!(bytes.get(i), Some(b'+' | b'-')) { i += 1; }
                let first = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
                if i == first { return None; }
            }
            if bytes[i..].iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b':') { return None; }
            out.push(b'"');
            out.extend_from_slice(&bytes[start..i]);
            out.push(b'"');
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    fortis_diag::Json::parse(std::str::from_utf8(&out).ok()?).ok()
}

fn rejected_spans(body: &str, count: usize) -> usize {
    let Some(json) = collector_json(body) else { return 0; };
    let Some(value) = json.get("partialSuccess").and_then(|j| j.get("rejectedSpans")).and_then(fortis_diag::Json::as_str) else { return 0; };
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) { return 0; }
    value.bytes().fold(0usize, |n, digit| n.saturating_mul(10).saturating_add((digit - b'0') as usize).min(count))
}

fn parse_headers(raw: &str) -> Result<Vec<(String, String)>, &'static str> {
    fn decode(s: &str) -> Option<String> {
        let bytes = s.as_bytes(); let mut out = Vec::new(); let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let a = (char::from(*bytes.get(i + 1)?)).to_digit(16)?;
                let b = (char::from(*bytes.get(i + 2)?)).to_digit(16)?;
                out.push((a * 16 + b) as u8); i += 3;
            } else { out.push(bytes[i]); i += 1; }
        }
        String::from_utf8(out).ok()
    }
    let headers: Vec<_> = raw.split(',').map(|part| {
        let (k, v) = part.trim().split_once('=').ok_or(BAD_TELEMETRY)?;
        Ok((k.trim().to_string(), decode(v.trim()).ok_or(BAD_TELEMETRY)?))
    }).collect::<Result<_, &'static str>>()?;
    if !crate::client::valid_headers(&headers) || headers.iter().any(|(k, _)| ["host", "content-length", "transfer-encoding", "connection", "content-type"].iter().any(|own| k.eq_ignore_ascii_case(own))) { return Err(BAD_TELEMETRY); }
    Ok(headers)
}

fn random_id(bytes: usize) -> Option<String> {
    #[cfg(feature = "tokens")]
    {
        use ring::rand::SecureRandom;
        let mut b = vec![0; bytes];
        loop {
            ring::rand::SystemRandom::new().fill(&mut b).ok()?;
            if b.iter().any(|v| *v != 0) { return Some(crate::telemetry::hex(&b)); }
        }
    }
    #[cfg(not(feature = "tokens"))]
    { let _ = bytes; None }
}
fn unix_ns() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() }

struct Record {
    context: Context, parent: Option<String>, name: String, kind: u8,
    start: u128, end: u128, error: bool, attributes: Vec<(String, Attribute)>,
}
struct State {
    queue: VecDeque<Record>, closing: Option<Instant>, stopped: bool,
    in_flight: usize, in_flight_counted: bool,
    hosts: usize, submitted: u64, completed: u64, force_until: u64,
}
struct Engine { config: Config, state: Mutex<State>, wake: Condvar }
fn global() -> &'static Mutex<Option<Arc<Engine>>> {
    static ENGINE: OnceLock<Mutex<Option<Arc<Engine>>>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(None))
}
pub fn enabled() -> bool { !suppressed() && global().lock().unwrap_or_else(|e| e.into_inner()).is_some() }
/// Read host-owned configuration and acquire one head reference, balanced by `flush` on stop or failed start.
/// With no endpoint this changes neither output nor propagation.
pub fn configure(service: &str) -> Result<(), &'static str> { configure_with_instance(service, "") }
pub fn configure_with_instance(service: &str, instance: &str) -> Result<(), &'static str> {
    let config = Config::read(|key| std::env::var_os(key).map(|s| s.into_string().map_err(|_| BAD_TELEMETRY)).transpose(), service, instance)?;
    // A core-only build has no networking/random dependency. Its applications cannot run HTTP heads.
    #[cfg(not(feature = "http"))]
    { let _ = config; return Ok(()); }
    #[cfg(feature = "http")]
    {
        let mut slot = global().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(engine) = slot.as_ref() { engine.retain(); return Ok(()); }
        let Some(mut config) = config else { return Ok(()); };
        if config.instance.is_empty() { config.instance = crate::telemetry::producer_identity(); }
        let engine = Arc::new(Engine { config, state: Mutex::new(State { queue: VecDeque::new(), closing: None, stopped: false, in_flight: 0, in_flight_counted: false, hosts: 1, submitted: 0, completed: 0, force_until: 0 }), wake: Condvar::new() });
        let worker = Arc::clone(&engine);
        std::thread::Builder::new().name("fortis-otlp".into()).spawn(move || worker.run()).map_err(|_| BAD_TELEMETRY)?;
        *slot = Some(engine);
        crate::metrics::registry().set_tracing(true);
        Ok(())
    }
}

/// An activation guard. Construct, use and drop on the same program thread; dropping also covers unwinding.
pub struct Span {
    engine: Arc<Engine>, record: Option<Record>, previous: Option<Context>, started: Instant,
    // A span is tied to its thread's context stack.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
pub fn start(name: &str, kind: u8, attributes: Vec<(String, Attribute)>, incoming: Option<Context>) -> Option<Span> {
    if suppressed() { return None; }
    let engine = global().lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let previous = CURRENT.with(|s| s.borrow().clone());
    let parent = incoming.or_else(|| previous.clone());
    let trace_id = match &parent { Some(c) => c.trace_id.clone(), None => random_id(16)? };
    let sampled = engine.config.sampler.sampled(&trace_id, parent.as_ref());
    let context = Context { trace_id, span_id: random_id(8)?, sampled, tracestate: parent.as_ref().and_then(|p| p.tracestate.clone()) };
    CURRENT.with(|s| *s.borrow_mut() = Some(context.clone()));
    Some(Span { engine, previous, started: Instant::now(), record: Some(Record { context, parent: parent.map(|p| p.span_id), name: name.into(), kind, start: unix_ns(), end: 0, error: false, attributes }), _thread: std::marker::PhantomData })
}
impl Span {
    pub fn attribute(&mut self, key: &str, value: Attribute) {
        if let Some(r) = &mut self.record {
            if let Some((_, v)) = r.attributes.iter_mut().find(|(k, _)| k == key) { *v = value; }
            else { r.attributes.push((key.into(), value)); }
        }
    }
    pub fn error(&mut self, code: &str) {
        if let Some(r) = &mut self.record { r.error = true; }
        self.attribute("error.type", Attribute::String(code.into()));
    }
    pub fn headers(&self) -> Vec<(String, String)> { self.record.as_ref().map_or_else(Vec::new, |r| r.context.headers()) }
    pub fn finish(self) { drop(self); }
    /// Move a host span out of the thread's context stack before awaiting its response.
    pub fn detach(mut self) -> DetachedSpan {
        DetachedSpan { engine: self.engine.clone(), record: self.record.take(), started: self.started }
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        CURRENT.with(|s| *s.borrow_mut() = self.previous.take());
        if let Some(mut r) = self.record.take() {
            if r.context.sampled { r.end = r.start.saturating_add(self.started.elapsed().as_nanos()); self.engine.enqueue(r); }
        }
    }
}
/// A response-owned span, safe to carry across async suspension. Context activation remains thread-local.
pub struct DetachedSpan { engine: Arc<Engine>, record: Option<Record>, started: Instant }
impl DetachedSpan {
    pub fn context(&self) -> Option<Context> { self.record.as_ref().map(|r| r.context.clone()) }
    pub fn attribute(&mut self, key: &str, value: Attribute) {
        if let Some(r) = &mut self.record {
            if let Some((_, v)) = r.attributes.iter_mut().find(|(k, _)| k == key) { *v = value; }
            else { r.attributes.push((key.into(), value)); }
        }
    }
    pub fn error(&mut self, code: &str) {
        if let Some(r) = &mut self.record { r.error = true; }
        self.attribute("error.type", Attribute::String(code.into()));
    }
    pub fn finish(self) { drop(self); }
}
impl Drop for DetachedSpan {
    fn drop(&mut self) {
        if let Some(mut r) = self.record.take() {
            if r.context.sampled { r.end = r.start.saturating_add(self.started.elapsed().as_nanos()); self.engine.enqueue(r); }
        }
    }
}

impl Engine {
    // Both lifecycle calls run under the process slot lock, so an acquire cannot race the final release.
    fn retain(&self) { self.state.lock().unwrap_or_else(|e| e.into_inner()).hosts += 1; }
    fn release(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.hosts = state.hosts.saturating_sub(1);
        state.hosts == 0
    }
    fn force_flush(&self, budget: Duration) {
        let deadline = Instant::now().checked_add(budget).unwrap_or_else(Instant::now);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let target = state.submitted;
        state.force_until = state.force_until.max(target);
        self.wake.notify_all();
        while state.completed < target && !state.stopped && Instant::now() < deadline {
            state = self.wake.wait_timeout(state, deadline.saturating_duration_since(Instant::now())).unwrap_or_else(|e| e.into_inner()).0;
        }
        // Another host still owns this worker. A timeout leaves its pending spans eligible for later export.
    }
    fn enqueue(&self, record: Record) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closing.is_some() || state.queue.len() >= QUEUE_CAPACITY {
            crate::metrics::registry().spans_dropped(1);
        } else {
            state.submitted += 1;
            state.queue.push_back(record);
            if state.queue.len() >= BATCH_SIZE { self.wake.notify_one(); }
        }
    }
    fn run(&self) {
        let mut next = Instant::now() + INTERVAL;
        loop {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.closing.is_none() && state.completed >= state.force_until && state.queue.len() < BATCH_SIZE && Instant::now() < next {
                let left = next.saturating_duration_since(Instant::now());
                state = self.wake.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            if let Some(deadline) = state.closing {
                if state.queue.is_empty() || Instant::now() >= deadline {
                    crate::metrics::registry().spans_dropped(state.queue.len() as u64);
                    state.queue.clear(); state.stopped = true; self.wake.notify_all(); return;
                }
            }
            let count = state.queue.len().min(BATCH_SIZE);
            let records: Vec<_> = state.queue.drain(..count).collect();
            state.in_flight = records.len(); state.in_flight_counted = false;
            let timeout = state.closing.map_or(self.config.timeout, |d| self.config.timeout.min(d.saturating_duration_since(Instant::now())));
            drop(state);
            let rejected = if records.is_empty() { 0 } else { self.export(&records, timeout) };
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.in_flight_counted { crate::metrics::registry().spans_dropped(rejected as u64); }
            state.completed += state.in_flight as u64;
            state.in_flight = 0; self.wake.notify_all();
            next = Instant::now() + INTERVAL;
        }
    }
    fn export(&self, records: &[Record], timeout: Duration) -> usize {
        let mut headers = self.config.headers.clone();
        headers.push(("Content-Type".into(), "application/json".into()));
        let settings = crate::client::Settings { timeout_ns: timeout.as_nanos().min(i128::MAX as u128) as i128, max_redirects: 0, ..Default::default() };
        let body = payload(&self.config, records);
        match with_suppressed(|| crate::client::request(&settings, "POST", &self.config.endpoint, &headers, &body)) {
            Ok(r) if (200..300).contains(&r.status) => rejected_spans(&r.body, records.len()),
            _ => records.len(),
        }
    }
    fn close(&self, budget: Duration) {
        let deadline = Instant::now().checked_add(budget).unwrap_or_else(Instant::now);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closing = Some(deadline); self.wake.notify_all();
        while !state.stopped && Instant::now() < deadline {
            state = self.wake.wait_timeout(state, deadline.saturating_duration_since(Instant::now())).unwrap_or_else(|e| e.into_inner()).0;
        }
        if !state.stopped {
            let in_flight = if state.in_flight_counted { 0 } else { state.in_flight };
            crate::metrics::registry().spans_dropped((state.queue.len() + in_flight) as u64);
            state.queue.clear(); state.in_flight_counted = true;
        }
    }
}
/// Release one host. Flush its pending spans within the budget; only the last host closes the worker.
/// Context belongs to activation guards, so stopping a host never clears the caller's enclosing client span.
pub fn flush(budget: Duration) {
    let pending = {
        let mut slot = global().lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().cloned().map(|engine| {
            let last = engine.release();
            if last { *slot = None; }
            (engine, last)
        })
    };
    if let Some((engine, last)) = pending {
        if last { engine.close(budget); } else { engine.force_flush(budget); }
    }
}
fn quoted(s: &str) -> String { let mut out = String::new(); crate::telemetry::json_str(&mut out, s); out }
fn attributes(attrs: &[(String, Attribute)]) -> String {
    attrs.iter().map(|(key, value)| {
        let value = match value { Attribute::String(s) => format!("\"stringValue\":{}", quoted(s)), Attribute::Int(i) => format!("\"intValue\":\"{i}\"") };
        format!("{{\"key\":{},\"value\":{{{value}}}}}", quoted(key))
    }).collect::<Vec<_>>().join(",")
}
fn payload(config: &Config, records: &[Record]) -> String {
    let mut resource = vec![("service.name".to_string(), Attribute::String(config.service.clone()))];
    if let Some(version) = &config.version {
        resource.push(("service.version".into(), Attribute::String(version.clone())));
    }
    resource.push(("service.instance.id".into(), Attribute::String(config.instance.clone())));
    resource.push(("telemetry.sdk.name".into(), Attribute::String("fortis".into())));
    resource.push(("telemetry.sdk.version".into(), Attribute::String(SDK_VERSION.into())));
    let resource = attributes(&resource);
    let spans = records.iter().map(|s| {
        let parent = s.parent.as_ref().map_or(String::new(), |p| format!(",\"parentSpanId\":{}", quoted(p)));
        let state = s.context.tracestate.as_ref().filter(|s| !s.is_empty()).map_or(String::new(), |t| format!(",\"traceState\":{}", quoted(t)));
        let status = if s.error { ",\"status\":{\"code\":2}" } else { ",\"status\":{\"code\":0}" };
        format!("{{\"traceId\":{},\"spanId\":{}{parent}{state},\"name\":{},\"kind\":{},\"startTimeUnixNano\":\"{}\",\"endTimeUnixNano\":\"{}\",\"attributes\":[{}]{status}}}", quoted(&s.context.trace_id), quoted(&s.context.span_id), quoted(&s.name), s.kind, s.start, s.end, attributes(&s.attributes))
    }).collect::<Vec<_>>().join(",");
    format!("{{\"resourceSpans\":[{{\"resource\":{{\"attributes\":[{resource}]}},\"scopeSpans\":[{{\"scope\":{{\"name\":\"fortis\"}},\"spans\":[{spans}]}}]}}]}}")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(pairs: &[(&str, &str)]) -> Result<Option<Config>, &'static str> {
        Config::read(|k| Ok(pairs.iter().find(|(name, _)| *name == k).map(|(_, v)| v.to_string())), "Shop", "producer")
    }
    #[test]
    fn shared_review_cases() {
        for row in fortis_testkit::read_cases("telemetry/review.json") {
            let value = row.input.get("value").unwrap().as_str().unwrap();
            if row.input.get("kind").unwrap().as_str() == Some("partial") {
                assert_eq!(rejected_spans(value,3),row.expect.as_i64().unwrap() as usize,"{}",row.name);
                continue;
            }
            let actual = if row.input.get("kind").unwrap().as_str() == Some("state") {
                Context::parse("00-abababababababababababababababab-cdcdcdcdcdcdcdcd-01", Some(value)).unwrap().tracestate.unwrap_or_default()
            } else { config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", value)]).unwrap().unwrap().endpoint };
            assert_eq!(actual, row.expect.as_str().unwrap(), "{}", row.name);
        }
    }
    #[test]
    fn invalid_environment_value_is_not_unset() {
        for bad in ["OTEL_EXPORTER_OTLP_HEADERS", "OTEL_EXPORTER_OTLP_ENDPOINT", "OTEL_TRACES_SAMPLER", "OTEL_SERVICE_NAME"] {
            let result = Config::read(|key| if key == bad { Err(BAD_TELEMETRY) } else { Ok(None) }, "App", "producer");
            assert!(matches!(result, Err(BAD_TELEMETRY)), "{bad}");
        }
    }
    fn context(sampled: bool) -> Context {
        Context { trace_id: "1234567890abcdef1234567890abcdef".into(), span_id: "1234567890abcdef".into(), sampled, tracestate: Some("vendor=opaque".into()) }
    }
    fn record() -> Record {
        Record { context: context(true), parent: Some("abcdef1234567890".into()), name: "GET /items/{id}".into(), kind: 2, start: 100, end: 200, error: false,
            attributes: vec![("http.request.method".into(), Attribute::String("GET".into())), ("http.response.status_code".into(), Attribute::Int(200))] }
    }
    fn engine() -> Engine {
        Engine { config: config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:1")]).unwrap().unwrap(),
            state: Mutex::new(State { queue: VecDeque::new(), closing: None, stopped: false, in_flight: 0, in_flight_counted: false, hosts: 1, submitted: 0, completed: 0, force_until: 0 }), wake: Condvar::new() }
    }
    #[test]
    fn a_detached_response_span_restores_context_and_finishes_on_another_thread() {
        let engine = Arc::new(engine());
        let outer = context(false);
        let _scope = activate(Some(outer.clone()));
        CURRENT.with(|s| *s.borrow_mut() = Some(context(true)));
        let span = Span { engine: engine.clone(), record: Some(record()), previous: Some(outer.clone()),
            started: Instant::now(), _thread: std::marker::PhantomData }.detach();
        assert_eq!(capture(), Some(outer));
        assert_eq!(span.context(), Some(context(true)));
        std::thread::spawn(move || {
            assert!(capture().is_none());
            let mut span = span;
            span.attribute("http.response.status_code", Attribute::Int(503));
            span.error("http.timeout");
            span.finish();
            assert!(capture().is_none());
        }).join().unwrap();
        let state = engine.state.lock().unwrap();
        assert_eq!(state.queue.len(), 1);
        let r = &state.queue[0];
        assert!(r.error && r.end >= r.start);
        assert!(r.attributes.contains(&("http.response.status_code".into(), Attribute::Int(503))));
        assert!(r.attributes.contains(&("error.type".into(), Attribute::String("http.timeout".into()))));
    }
    #[test]
    fn traceparent_is_strict_version_zero_lowercase_nonzero_and_carries_state() {
        let good = "00-1234567890abcdef1234567890abcdef-1234567890abcdef-01";
        assert_eq!(Context::parse(good, Some("vendor=opaque")), Some(context(true)));
        assert!(!Context::parse(&good.replace("-01", "-fe"), None).unwrap().sampled);
        for bad in [good.to_uppercase(), good.replacen("00-", "01-", 1), format!("{good}-00"), format!(" {good}"),
                    good.replace("1234567890abcdef1234567890abcdef", &"0".repeat(32)), good.replacen("-1234567890abcdef-", "-0000000000000000-", 1),
                    good.replace("-01", "-gg"), "💥".repeat(14)] {
            assert!(Context::parse(&bad, None).is_none(), "{bad}");
        }
        assert_eq!(context(true).headers(), vec![("traceparent".into(), good.into()), ("tracestate".into(), "vendor=opaque".into())]);
    }
    #[test]
    fn context_and_suppression_restore_even_on_unwind() {
        assert!(current_trace().is_none());
        let _guard = activate(Some(context(true)));
        assert_eq!(capture(), Some(context(true)));
        with_suppressed(|| {
            assert!(suppressed()); assert!(capture().is_none()); assert!(current_trace().is_none());
            with_suppressed(|| assert!(suppressed())); assert!(suppressed());
        });
        assert!(!suppressed());
        let _ = std::panic::catch_unwind(|| with_suppressed(|| panic!("test unwind")));
        assert!(!suppressed());
        { let _nested = activate(None); assert!(capture().is_none()); }
        assert_eq!(current_trace(), Some(context(true).trace_id));
    }
    #[test]
    fn configuration_is_disabled_without_endpoint_and_has_standard_precedence() {
        assert!(config(&[]).unwrap().is_none());
        assert!(config(&[("OTEL_SDK_DISABLED", "TRUE"), ("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc")]).unwrap().is_none());
        assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc")]), Err(BAD_TELEMETRY)));
        let c = config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "https://example.test/base/"), ("OTEL_EXPORTER_OTLP_TIMEOUT", "250")]).unwrap().unwrap();
        assert_eq!(c.endpoint, "https://example.test/base/v1/traces"); assert_eq!(c.timeout, Duration::from_millis(250)); assert_eq!(c.service, "Shop");
        let c = config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "bad"), ("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "http://localhost:10/custom"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc"), ("OTEL_EXPORTER_OTLP_TRACES_PROTOCOL", "http/json"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=hidden1"), ("OTEL_EXPORTER_OTLP_TRACES_HEADERS", "authorization=hidden2"),
            ("OTEL_SERVICE_NAME", "Other")]).unwrap().unwrap();
        assert_eq!(c.endpoint, "http://localhost:10/custom"); assert_eq!(c.headers, vec![("authorization".into(), "hidden2".into())]); assert_eq!(c.service, "Other");
        for (key, value) in [("OTEL_EXPORTER_OTLP_TIMEOUT", "NaN"), ("OTEL_EXPORTER_OTLP_TIMEOUT", "0"), ("OTEL_TRACES_SAMPLER", "wrong")] {
            assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost"), (key, value)]), Err(BAD_TELEMETRY)));
        }
        assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost"), ("OTEL_TRACES_SAMPLER", "traceidratio"), ("OTEL_TRACES_SAMPLER_ARG", "2")]), Err(BAD_TELEMETRY)));
        for endpoint in ["no", "http://user:pass@localhost/", "ftp://localhost/"] {
            assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint)]), Err(BAD_TELEMETRY)));
        }
    }
    #[test]
    fn secret_headers_are_decoded_and_errors_never_quote_the_value() {
        assert_eq!(parse_headers(" Authorization = Bearer%20private%3Dtoken , x-test=a+b ").unwrap(), vec![("Authorization".into(), "Bearer private=token".into()), ("x-test".into(), "a+b".into())]);
        for raw in ["private", "x=private%0d%0aheader", "x=private%xx", "content-length=private", "bad key=private"] {
            assert_eq!(parse_headers(raw).unwrap_err(), BAD_TELEMETRY);
        }
        let c = config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost"), ("OTEL_EXPORTER_OTLP_HEADERS", "Authorization=marked-secret")]).unwrap().unwrap();
        assert!(!payload(&c, &[record()]).contains("marked-secret"));
    }
    #[test]
    fn all_six_samplers_obey_root_probability_and_parent_flags() {
        for (name, root) in [("always_on", true), ("always_off", false), ("traceidratio", false), ("parentbased_always_on", true), ("parentbased_always_off", false), ("parentbased_traceidratio", false)] {
            let sampler = Sampler::parse(name, Some("0"));
            assert_eq!(sampler.sampled(&context(true).trace_id, None), root, "{name}");
            for sampled in [false, true] {
                assert_eq!(sampler.sampled(&context(true).trace_id, Some(&context(sampled))), if name.starts_with("parentbased_") { sampled } else { root }, "{name}");
            }
        }
        let sampler = Sampler::parse("traceidratio", Some("0.5"));
        assert!(sampler.sampled("00000000000000000000000000000001", None));
        assert!(!sampler.sampled("00000000000000007fffffffffffffff", None));
        for arg in ["NaN", "-1", "2", "bad"] { assert_eq!(Sampler::parse("traceidratio", Some(arg)).ratio, 1.0); }
        assert_eq!(Sampler::parse("unknown", None), Sampler::parse("parentbased_always_on", None));
    }
    #[test]
    fn payload_uses_otlp_json_hex_ids_integer_enums_and_string_timestamps() {
        let e = engine(); let mut r = record(); r.error = true;
        let p = payload(&e.config, &[r]);
        assert!(p.contains("\"traceId\":\"1234567890abcdef1234567890abcdef\""));
        assert!(p.contains("\"parentSpanId\":\"abcdef1234567890\""));
        assert!(p.contains("\"startTimeUnixNano\":\"100\",\"endTimeUnixNano\":\"200\""));
        assert!(p.contains("\"kind\":2") && p.contains("\"intValue\":\"200\"") && p.contains("\"status\":{\"code\":2}"));
        assert!(p.contains("\"traceState\":\"vendor=opaque\""));
        assert!(p.contains("service.instance.id") && p.contains("telemetry.sdk.version"));
        assert_eq!(quoted("\"\\\n"), "\"\\\"\\\\\\n\"");
    }
    #[test]
    fn the_resource_names_the_toolchain_and_the_package_version() {
        let mut e = engine();
        let p = payload(&e.config, &[record()]);
        assert!(p.contains(&format!("{{\"key\":\"telemetry.sdk.version\",\"value\":{{\"stringValue\":\"{SDK_VERSION}\"}}}}")));
        assert!(!p.contains("\"0.5.0\"") && !p.contains("service.version"));
        e.config.version = Some("2.3.4".into());
        let p = payload(&e.config, &[record()]);
        let at = |key: &str| p.find(&format!("\"key\":\"{key}\"")).expect(key);
        assert!(p.contains("{\"key\":\"service.version\",\"value\":{\"stringValue\":\"2.3.4\"}}"));
        assert!(at("service.name") < at("service.version") && at("service.version") < at("service.instance.id"));
    }
    #[test]
    fn queue_is_bounded_and_close_has_a_deadline_even_without_worker() {
        let e = engine();
        for _ in 0..QUEUE_CAPACITY + 20 { e.enqueue(record()); }
        assert_eq!(e.state.lock().unwrap().queue.len(), QUEUE_CAPACITY);
        let started = Instant::now(); e.close(Duration::from_millis(1));
        assert!(started.elapsed() < Duration::from_secs(1)); assert!(e.state.lock().unwrap().queue.is_empty());
        e.enqueue(record()); assert!(e.state.lock().unwrap().queue.is_empty());
    }
    #[test]
    fn span_attributes_replace_and_drop_restores_parent_and_queues_only_sampled() {
        let e = Arc::new(engine());
        let _guard = activate(Some(context(false)));
        for sampled in [true, false] {
            let mut r = record(); r.context.sampled = sampled;
            let previous = CURRENT.with(|s| s.replace(Some(r.context.clone())));
            let mut s = Span { engine: e.clone(), record: Some(r), previous, started: Instant::now(), _thread: std::marker::PhantomData };
            s.attribute("http.response.status_code", Attribute::Int(500)); s.error("internal.failure");
            assert!(s.headers()[0].1.ends_with(if sampled { "01" } else { "00" }));
            s.finish(); assert_eq!(capture(), Some(context(false)));
        }
        let state = e.state.lock().unwrap(); assert_eq!(state.queue.len(), 1);
        let r = &state.queue[0]; assert!(r.end >= r.start); assert!(r.error);
        assert_eq!(r.attributes.iter().filter(|(k, _)| k == "http.response.status_code").count(), 1);
        assert!(r.attributes.contains(&("error.type".into(), Attribute::String("internal.failure".into()))));
    }
    #[cfg(feature = "tokens")]
    #[test]
    fn ids_use_os_random_bytes_and_are_nonzero() {
        let a = random_id(16).unwrap(); let b = random_id(16).unwrap();
        assert_ne!(a, b); assert_eq!(a.len(), 32); assert_ne!(a, "0".repeat(32));
        assert_eq!(random_id(8).unwrap().len(), 16);
    }
    #[test]
    fn worker_flushes_to_loopback_and_the_sender_is_not_instrumented() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port(); listener.set_nonblocking(true).unwrap();
        let receiver = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let (mut socket, _) = loop {
                match listener.accept() { Ok(s) => break s, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(1)), Err(e) => panic!("collector did not receive request: {e}") }
            };
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap(); socket.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut head = String::new(); let mut length = 0;
            loop { let mut line = String::new(); reader.read_line(&mut line).unwrap(); if line == "\r\n" { break; } if let Some(n) = line.strip_prefix("Content-Length: ") { length = n.trim().parse::<usize>().unwrap(); } head.push_str(&line); }
            let mut body = vec![0; length]; reader.read_exact(&mut body).unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            (head, String::from_utf8(body).unwrap())
        });
        let mut e = engine(); e.config.endpoint = format!("http://127.0.0.1:{port}/v1/traces");
        let e = Arc::new(e); e.enqueue(record());
        let worker = e.clone(); let sender = std::thread::spawn(move || worker.run());
        e.close(Duration::from_secs(2)); sender.join().unwrap();
        let (head, body) = receiver.join().unwrap();
        assert!(head.starts_with("POST /v1/traces HTTP/1.1\r\n")); assert!(head.contains("Content-Type: application/json")); assert!(!head.to_lowercase().contains("traceparent")); assert!(body.contains("resourceSpans"));
    }
    #[test]
    fn shutdown_does_not_wait_for_a_slow_collectors_inflight_batch() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port(); listener.set_nonblocking(true).unwrap();
        let (accepted, receiver) = mpsc::channel(); let (release, released) = mpsc::channel();
        let collector = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let socket = loop {
                match listener.accept() { Ok((s, _)) => break s, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(1)), Err(e) => panic!("collector accept: {e}") }
            };
            accepted.send(()).unwrap();
            let _ = released.recv_timeout(Duration::from_secs(2)); drop(socket);
        });
        let mut e = engine(); e.config.endpoint = format!("http://127.0.0.1:{port}/v1/traces"); e.config.timeout = Duration::from_secs(1);
        let e = Arc::new(e);
        for _ in 0..BATCH_SIZE { e.enqueue(record()); }
        let worker = e.clone(); let sender = std::thread::spawn(move || worker.run());
        receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        let began = Instant::now(); e.close(Duration::from_millis(1));
        assert!(began.elapsed() < Duration::from_millis(100));
        assert!(e.state.lock().unwrap().in_flight_counted);
        release.send(()).unwrap(); collector.join().unwrap(); sender.join().unwrap();
        assert!(e.state.lock().unwrap().stopped);
    }

    #[test]
    fn intermediate_head_flush_keeps_the_worker_and_context_alive() {
        let e = Arc::new(engine()); e.retain();
        let worker = e.clone(); let sender = std::thread::spawn(move || worker.run());
        e.enqueue(record());
        let _context = activate(Some(context(true)));
        assert!(!e.release());
        e.force_flush(Duration::from_secs(1));
        {
            let state = e.state.lock().unwrap();
            assert_eq!(state.completed, 1);
            assert_eq!(state.hosts, 1);
            assert!(state.closing.is_none() && !state.stopped);
        }
        assert_eq!(capture(), Some(context(true)));
        e.enqueue(record());
        assert!(e.release()); e.close(Duration::from_secs(1)); sender.join().unwrap();
        assert_eq!(e.state.lock().unwrap().completed, 2);
        assert_eq!(capture(), Some(context(true)));
    }
    #[test]
    fn intermediate_flush_timeout_keeps_pending_spans_and_final_flush_keeps_context() {
        let e = engine(); e.retain(); e.enqueue(record());
        assert!(!e.release());
        let began = Instant::now(); e.force_flush(Duration::from_millis(1));
        assert!(began.elapsed() < Duration::from_millis(100));
        let state = e.state.lock().unwrap();
        assert_eq!(state.queue.len(), 1); assert!(state.closing.is_none()); drop(state);
        e.enqueue(record()); assert_eq!(e.state.lock().unwrap().queue.len(), 2);
        let _context = activate(Some(context(false)));
        flush(Duration::ZERO);
        assert_eq!(capture(), Some(context(false)));
        assert!(e.release()); e.close(Duration::ZERO);
    }

    #[test]
    fn numeric_configuration_uses_ascii_decimal_syntax() {
        for key in ["OTEL_EXPORTER_OTLP_TIMEOUT", "OTEL_TRACES_SAMPLER_ARG"] {
            for value in ["1_0", "１", "١", " 1", "1 ", "\t1", "1\n", ".5_0"] {
                assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:1"), ("OTEL_TRACES_SAMPLER", "traceidratio"), (key, value)]), Err(BAD_TELEMETRY)), "{key} {value:?}");
            }
            for value in ["1", "+1", "1.", ".5", "5e-1", "+.5E+0"] {
                assert!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:1"), ("OTEL_TRACES_SAMPLER", "traceidratio"), (key, value)]).is_ok(), "{key} {value:?}");
            }
        }
    }

    #[test]
    fn exporter_timeout_fits_positive_signed_nanoseconds() {
        for value in ["1e30", "1e309", "1e-300", "1e-999", "0.0000009", "9223372036854.776"] {
            assert!(matches!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:1"), ("OTEL_EXPORTER_OTLP_TIMEOUT", value)]), Err(BAD_TELEMETRY)), "{value}");
        }
        for (value, nanos) in [("0.000001", 1), ("0.0000019", 1), ("9e12", 9_000_000_000_000_000_000)] {
            assert_eq!(config(&[("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:1"), ("OTEL_EXPORTER_OTLP_TIMEOUT", value)]).unwrap().unwrap().timeout.as_nanos(), nanos);
        }
    }

}
