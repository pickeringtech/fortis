//! The Rust reference of the v1.0 CRUD service: PROG-NFR-10's pre-registered Rust implementation "using the same
//! libraries and telemetry" as the Fortis service in benchmarks/crud/fortis, built natively. It is written as a Rust
//! programmer would write the service on these crates (a multi-threaded Tokio runtime with its default worker count,
//! hyper's HTTP/1.1 server with keep-alive, rusqlite on Tokio's blocking pool, ring for request IDs), not as a copy of
//! the Fortis runtime. What it must match is the contract in benchmarks/PREREGISTRATION-v1.0.md: the routes, the
//! statuses and bodies, the statements per request, the checks on every stored row it reads, the access record per
//! request, and the telemetry: the host's request metrics and the data kit's database-operation histogram, with the
//! same families, labels, buckets and update points (`metrics.rs`), written to the file `FORTIS_METRICS_FILE` names
//! when the service stops, as the Fortis service's are.
//!
//! Configuration, as the Fortis service reads it: `APP__PORT` (8080), `APP__API_KEY` (required),
//! `APP__DATABASE_PATH` (`crud.db`), relative to `FORTIS_DEV_ROOT` (the working directory when unset). It listens on
//! 127.0.0.1 and stops on SIGTERM or SIGINT.
//!
//!   crud-reference                              serve
//!   crud-reference --probe                      print a connection's effective SQLite settings as JSON, and stop
#![forbid(unsafe_code)]

mod json;
mod metrics;
mod store;

use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use std::convert::Infallible;
use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use metrics::Registry;
use store::{Failure, Store};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

/// The largest request body read (Fortis's default body limit is larger than anything the workload sends).
const BODY_LIMIT: usize = 1 << 20;

struct Service {
    store: Store,
    key: Vec<u8>,
    random: ring::rand::SystemRandom,
    metrics: Arc<Registry>,
}

/// What a request asked for, after routing.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Count,
    Create,
    Read(i64),
    Update(i64),
    Delete(i64),
}

/// A request that matched no route: the route template the access record names, the status and the problem code.
#[derive(Debug, PartialEq, Eq)]
struct Unmatched {
    template: &'static str,
    status: u16,
    code: &'static str,
    allow: Option<&'static str>,
}

const ITEMS: &str = "/items";
const ITEM: &str = "/items/{id}";

fn route(method: &Method, path: &str) -> Result<(Route, &'static str), Unmatched> {
    let not_found = Unmatched { template: "unmatched", status: 404, code: "http.not_found", allow: None };
    let not_allowed = |allow| Unmatched { template: "unmatched", status: 405, code: "http.method_not_allowed", allow: Some(allow) };
    if path == ITEMS {
        return match *method {
            Method::GET => Ok((Route::Count, ITEMS)),
            Method::POST => Ok((Route::Create, ITEMS)),
            _ => Err(not_allowed("GET, POST")),
        };
    }
    let Some(id) = path.strip_prefix("/items/") else { return Err(not_found) };
    // an ID is a positive decimal integer without a sign or leading zeros that fits 64 bits (`Int<1..>`)
    let digits = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !id.starts_with('0');
    let Some(id) = id.parse::<i64>().ok().filter(|_| digits) else { return Err(not_found) };
    match *method {
        Method::GET => Ok((Route::Read(id), ITEM)),
        Method::PUT => Ok((Route::Update(id), ITEM)),
        Method::DELETE => Ok((Route::Delete(id), ITEM)),
        _ => Err(not_allowed("DELETE, GET, PUT")),
    }
}

/// A response before it is sent: the status, the content type and the body, and the failure code the access record
/// names.
struct Answer {
    status: u16,
    body: String,
    problem: Option<&'static str>,
    extra: Vec<(&'static str, &'static str)>,
}

fn json(status: u16, body: String) -> Answer {
    Answer { status, body, problem: None, extra: Vec::new() }
}

fn title(status: u16) -> &'static str {
    match status {
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Content",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// An RFC 9457 problem, as the Fortis host writes one: `type`, `title`, `status`, `code`, `requestId`, then the
/// parameter a 422 names.
fn problem(status: u16, code: &'static str, request: &str, parameter: Option<&str>) -> Answer {
    let mut body = format!("{{\"type\":\"about:blank\",\"title\":\"{}\",\"status\":{status},\"code\":\"{code}\",\"requestId\":\"{request}\"", title(status));
    if let Some(p) = parameter {
        body.push_str(",\"parameter\":");
        json::push_str(&mut body, p);
    }
    body.push('}');
    Answer { status, body, problem: Some(code), extra: Vec::new() }
}

/// Sixteen bytes as 32 lower-case hexadecimal digits.
fn hex(bytes: &[u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for x in bytes {
        s.push(DIGITS[usize::from(x >> 4)] as char);
        s.push(DIGITS[usize::from(x & 15)] as char);
    }
    s
}

impl Service {
    fn request_id(&self) -> String {
        use ring::rand::SecureRandom;
        let mut b = [0u8; 16];
        let _ = self.random.fill(&mut b);
        hex(&b)
    }

    /// The API key in `X-Api-Key`, compared without stopping at the first difference.
    fn authenticated(&self, req: &Request<Incoming>) -> Result<(), &'static str> {
        let Some(given) = req.headers().get("x-api-key") else { return Err("auth.missing") };
        let given = given.as_bytes();
        // every byte is compared, whatever the first difference
        if given.len() == self.key.len() && given.iter().zip(&self.key).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0 {
            Ok(())
        } else {
            Err("auth.unknown_key")
        }
    }

    async fn answer(self: Arc<Self>, req: Request<Incoming>) -> Result<Response<Full>, Infallible> {
        let started = Instant::now();
        let request = self.request_id();
        let method = req.method().clone();
        let routed = route(&method, req.uri().path());
        self.metrics.request_started(match &routed {
            Ok((_, t)) => *t,
            Err(u) => u.template,
        });
        let (answer, template) = match routed {
            Err(u) => {
                let mut a = problem(u.status, u.code, &request, None);
                if let Some(allow) = u.allow {
                    a.extra.push(("allow", allow));
                }
                (a, u.template)
            }
            Ok((r, template)) => match self.authenticated(&req) {
                Err(reason) => {
                    log_refusal(reason, &request, template);
                    let mut a = problem(401, "http.unauthorized", &request, None);
                    a.extra.push(("www-authenticate", "Bearer"));
                    (a, template)
                }
                Ok(()) => (self.clone().handle(r, req, &request).await, template),
            },
        };
        let elapsed = started.elapsed();
        self.metrics.request_finished(metrics::method_label(method.as_str()), template, answer.status, elapsed.as_nanos(), answer.problem);
        access(&request, method.as_str(), template, answer.status, elapsed, answer.problem);
        let mut response = Response::new(Full(Some(Bytes::from(answer.body))));
        *response.status_mut() = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = response.headers_mut();
        let kind = if answer.problem.is_some() { "application/problem+json" } else { "application/json" };
        headers.insert("content-type", kind.parse().expect("a static header value"));
        for (k, v) in answer.extra {
            headers.insert(k, v.parse().expect("a static header value"));
        }
        headers.insert("x-request-id", request.parse().expect("hexadecimal"));
        Ok(response)
    }

    async fn handle(self: Arc<Self>, r: Route, req: Request<Incoming>, request: &str) -> Answer {
        let body = match r {
            Route::Create | Route::Update(_) => match read_body(req.into_body()).await {
                Some(b) => match json::item_body(&b) {
                    Ok(body) => Some(body),
                    Err(refusal) => return problem(422, refusal.code(), request, Some("item")),
                },
                None => return problem(422, "codec.invalid", request, Some("item")),
            },
            _ => None,
        };
        let store = self.store.clone();
        // SQLite blocks, so it runs on Tokio's blocking pool, not on a worker that serves connections
        let done = tokio::task::spawn_blocking(move || -> Result<Result<(u16, String), i64>, Failure> {
            Ok(match (r, body) {
                (Route::Count, _) => Ok((200, format!("{{\"count\":{}}}", store.count()?))),
                (Route::Read(id), _) => store.read(id)?.map(|(i, n, s)| (200, json::item(i, &n, s))).ok_or(id),
                (Route::Create, Some(b)) => {
                    let (i, n, s) = store.create(&b.name, b.stock)?;
                    Ok((201, json::item(i, &n, s)))
                }
                (Route::Update(id), Some(b)) => store.update(id, b.name, b.stock)?.map(|(i, n, s)| (200, json::item(i, &n, s))).ok_or(id),
                (Route::Delete(id), _) => if store.delete(id)? { Ok((200, format!("{{\"id\":{id}}}"))) } else { Err(id) },
                _ => Err(0),
            })
        })
        .await;
        match done {
            Ok(Ok(Ok((status, body)))) => json(status, body),
            Ok(Ok(Err(_missing))) => problem(404, "crud.no_such_item", request, None),
            Ok(Err(failure)) => {
                if let Failure::BadRow(detail) = &failure {
                    log_bad_row(detail);
                }
                problem(failure.status(), failure.code(), request, None)
            }
            Err(_) => problem(500, "internal", request, None),
        }
    }

}

/// Decimal seconds, exactly, without trailing zeros: the access record's `duration`.
fn seconds(d: Duration) -> String {
    let (whole, frac) = (d.as_secs(), d.subsec_nanos());
    if frac == 0 {
        whole.to_string()
    } else {
        let f = format!("{frac:09}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    }
}

fn access_record(request: &str, method: &str, route: &str, status: u16, elapsed: Duration, failure: Option<&str>) -> String {
    let mut line = format!("{{\"duration\": \"{}\", ", seconds(elapsed));
    if let Some(f) = failure {
        line.push_str(&format!("\"failure\": \"{f}\", "));
    }
    line.push_str("\"kind\": \"access\", \"method\": ");
    json::push_str(&mut line, method);
    line.push_str(&format!(", \"request\": \"{request}\", \"route\": \"{route}\", \"rule\": \"PLAT-04-06\", \"status\": {status},\"client\":\"127.0.0.1\",\"scheme\":\"http\" }}\n"));
    line
}

/// The access record, one JSON line on standard error per request, as the Fortis host writes it.
fn access(request: &str, method: &str, route: &str, status: u16, elapsed: Duration, failure: Option<&str>) {
    let line = access_record(request, method, route, status, elapsed, failure);
    let _ = io::stderr().lock().write_all(line.as_bytes());
}

/// The record a stored row outside the model's refinements writes (the Fortis service's runtime failure, with the
/// fields every implementation shares: its kind, code, detail and rule).
fn log_bad_row(detail: &str) {
    let mut line = String::from("{\"code\": \"refinement.out_of_range\", \"kind\": \"runtime-failure\", \"payload\": {\"detail\": ");
    json::push_str(&mut line, detail);
    line.push_str("}, \"rule\": \"LANG-10-06\"}\n");
    let _ = io::stderr().lock().write_all(line.as_bytes());
}

/// The warning a refused authentication writes before its access record.
fn log_refusal(reason: &str, request: &str, route: &str) {
    let line = format!("{{\"fields\": {{\"reason\": \"{reason}\"}}, \"function\": \"host\", \"kind\": \"log\", \"level\": \"warn\", \"message\": \"authentication refused\", \"request\": \"{request}\", \"route\": \"{route}\", \"rule\": \"LANG-13-04\"}}\n");
    let _ = io::stderr().lock().write_all(line.as_bytes());
}

/// The whole request body, or `None` when it fails or passes the limit.
async fn read_body(mut body: Incoming) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        if let Ok(data) = frame.ok()?.into_data() {
            out.extend_from_slice(&data);
            if out.len() > BODY_LIMIT {
                return None;
            }
        }
    }
    Some(out)
}

/// A whole response body, sent as one frame.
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

/// A Tokio stream as hyper's I/O (what hyper-util's `TokioIo` does, without its `unsafe`).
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

/// hyper's timer on Tokio's, for the header read timeout.
#[derive(Clone, Copy)]
struct Timer;

struct Sleep(Pin<Box<tokio::time::Sleep>>);

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.0.as_mut().poll(cx)
    }
}

impl hyper::rt::Sleep for Sleep {}

impl hyper::rt::Timer for Timer {
    fn sleep(&self, d: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(Sleep(Box::pin(tokio::time::sleep(d))))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(Sleep(Box::pin(tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)))))
    }
}

struct Config {
    port: u16,
    key: String,
    database: PathBuf,
}

fn config(var: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
    let port = match var("APP__PORT") {
        Some(p) => p.parse::<u16>().ok().filter(|p| *p >= 1).ok_or_else(|| format!("APP__PORT is not a port: {p}"))?,
        None => 8080,
    };
    let key = var("APP__API_KEY").filter(|k| !k.is_empty()).ok_or("APP__API_KEY is required")?;
    let root = PathBuf::from(var("FORTIS_DEV_ROOT").unwrap_or_else(|| ".".into()));
    let database = root.join(var("APP__DATABASE_PATH").unwrap_or_else(|| "crud.db".into()));
    Ok(Config { port, key, database })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match config(|k| std::env::var(k).ok()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("crud-reference: {e}");
            std::process::exit(2);
        }
    };
    let registry = Arc::new(Registry::new());
    let store = match Store::open(&config.database, registry.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("crud-reference: cannot open {}: {}", config.database.display(), e.code());
            std::process::exit(1);
        }
    };
    if args.first().map(String::as_str) == Some("--probe") {
        match store.probe() {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("crud-reference: probe: {}", e.code());
                std::process::exit(1);
            }
        }
        return;
    }
    let service = Arc::new(Service { store, key: config.key.into_bytes(), random: ring::rand::SystemRandom::new(), metrics: registry.clone() });
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a Tokio runtime");
    let served = runtime.block_on(serve(service, config.port));
    runtime.shutdown_timeout(Duration::from_secs(1));
    // the registry's exposition, however the service stops, as the Fortis host writes its own (X-908)
    if let Some(path) = std::env::var_os("FORTIS_METRICS_FILE").filter(|p| !p.is_empty()) {
        let _ = std::fs::write(path, registry.exposition());
    }
    if let Err(e) = served {
        eprintln!("crud-reference: {e}");
        std::process::exit(1);
    }
}

async fn serve(service: Arc<Service>, port: u16) -> io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    loop {
        // the next connection, or a signal to stop (Tokio's `select!` needs its macros crate, which is not vendored)
        let accepted = std::future::poll_fn(|cx| {
            if term.poll_recv(cx).is_ready() || int.poll_recv(cx).is_ready() {
                return Poll::Ready(None);
            }
            listener.poll_accept(cx).map(Some)
        })
        .await;
        let Some(accepted) = accepted else { return Ok(()) };
        let Ok((stream, _)) = accepted else { continue };
        let _ = stream.set_nodelay(true);
        let s = service.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| s.clone().answer(req));
            let _ = http1::Builder::new().timer(Timer).keep_alive(true).serve_connection(Io(stream), svc).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_match_the_fortis_service() {
        assert_eq!(route(&Method::GET, "/items"), Ok((Route::Count, ITEMS)));
        assert_eq!(route(&Method::POST, "/items"), Ok((Route::Create, ITEMS)));
        assert_eq!(route(&Method::GET, "/items/12"), Ok((Route::Read(12), ITEM)));
        assert_eq!(route(&Method::PUT, "/items/9223372036854775807"), Ok((Route::Update(i64::MAX), ITEM)));
        assert_eq!(route(&Method::DELETE, "/items/3"), Ok((Route::Delete(3), ITEM)));
        for path in ["/items/0", "/items/abc", "/items/-1", "/items/+1", "/items/01", "/items/9223372036854775808", "/nothing", "/Items/1", "/items/"] {
            assert_eq!(route(&Method::GET, path).unwrap_err().code, "http.not_found", "{path}");
        }
        let refused = route(&Method::PATCH, "/items/1").unwrap_err();
        assert_eq!((refused.status, refused.allow), (405, Some("DELETE, GET, PUT")));
    }

    #[test]
    fn problems_are_written_in_the_hosts_field_order() {
        let p = problem(404, "crud.no_such_item", "ab", None);
        assert_eq!(p.body, r#"{"type":"about:blank","title":"Not Found","status":404,"code":"crud.no_such_item","requestId":"ab"}"#);
        let p = problem(422, "codec.invalid", "ab", Some("item"));
        assert_eq!(p.body, r#"{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"codec.invalid","requestId":"ab","parameter":"item"}"#);
        assert_eq!(p.problem, Some("codec.invalid"));
    }

    #[test]
    fn access_records_match_the_hosts() {
        assert_eq!(seconds(Duration::from_nanos(218_910)), "0.00021891");
        assert_eq!(seconds(Duration::from_secs(2)), "2");
        assert_eq!(
            access_record("ab", "GET", "/items", 200, Duration::from_nanos(2_407_572), None),
            "{\"duration\": \"0.002407572\", \"kind\": \"access\", \"method\": \"GET\", \"request\": \"ab\", \"route\": \"/items\", \"rule\": \"PLAT-04-06\", \"status\": 200,\"client\":\"127.0.0.1\",\"scheme\":\"http\" }\n"
        );
        assert!(access_record("ab", "GET", "/items/{id}", 404, Duration::ZERO, Some("crud.no_such_item")).starts_with("{\"duration\": \"0\", \"failure\": \"crud.no_such_item\", \"kind\""));
    }

    #[test]
    fn request_ids_are_32_hexadecimal_digits() {
        let mut b = [0u8; 16];
        b[0] = 0xab;
        b[15] = 0x0f;
        assert_eq!(hex(&b), "ab00000000000000000000000000000f");
        assert_eq!(hex(&[0xff; 16]), "f".repeat(32));
    }

    #[test]
    fn configuration_reads_the_fortis_variables() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let c = config(env(&[("APP__API_KEY", "k"), ("APP__PORT", "9000"), ("FORTIS_DEV_ROOT", "root"), ("APP__DATABASE_PATH", "x.db")])).unwrap();
        assert_eq!((c.port, c.key.as_str(), c.database), (9000, "k", PathBuf::from("root/x.db")));
        let c = config(env(&[("APP__API_KEY", "k")])).unwrap();
        assert_eq!((c.port, c.database), (8080, PathBuf::from("./crud.db")));
        assert!(config(env(&[])).is_err());
        assert!(config(env(&[("APP__API_KEY", "k"), ("APP__PORT", "0")])).is_err());
    }
}
