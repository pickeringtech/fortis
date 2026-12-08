//! The in-process metric registry (v0.3 R10, R12; X-908), the port of interpreter/metrics.py, byte for byte, which
//! the VM and native code share; tests/cases/telemetry/metrics.json is the arbiter.
//!
//! It counts each `record` of a counted schema (an `observation` whose fields all have finite domains) under its
//! labels, and keeps the host's standard request metrics, which the server feeds. `exposition()` renders everything
//! in the Prometheus text format (0.0.4), in one fixed order, for `/metrics`; the development adapters also write it
//! to the file FORTIS_METRICS_FILE names when the program ends.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

/// The latency buckets' upper bounds, as Prometheus writes them and in nanoseconds.
pub const BUCKETS: [(&str, i128); 11] = [
    ("0.005", 5_000_000),
    ("0.01", 10_000_000),
    ("0.025", 25_000_000),
    ("0.05", 50_000_000),
    ("0.1", 100_000_000),
    ("0.25", 250_000_000),
    ("0.5", 500_000_000),
    ("1", 1_000_000_000),
    ("2.5", 2_500_000_000),
    ("5", 5_000_000_000),
    ("10", 10_000_000_000),
];

/// Client-operation buckets (v0.5 R4), distinct from the existing server buckets.
pub const CLIENT_BUCKETS: [(&str, i128); 9] = [
    ("0.001", 1_000_000),
    ("0.005", 5_000_000),
    ("0.01", 10_000_000),
    ("0.05", 50_000_000),
    ("0.1", 100_000_000),
    ("0.5", 500_000_000),
    ("1", 1_000_000_000),
    ("5", 5_000_000_000),
    ("10", 10_000_000_000),
];
const CLIENT_FAMILIES: [(&str, &str, [&str; 3]); 2] = [
    (
        "db_client_operation_duration_seconds",
        "Time for a database operation, by system, operation and collection.",
        ["system", "operation", "collection"],
    ),
    (
        "http_client_request_duration_seconds",
        "Time for an HTTP client request, by method, server address and status.",
        ["method", "server_address", "status"],
    ),
];
type ClientHistograms = BTreeMap<(String, String, String), (Vec<u64>, u64, i128)>;

/// The methods a request is counted under by name (D-1110, X-946): those the kit routes, with `HEAD` and `OPTIONS`.
pub const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// The `method` label of a request: its method when it is one of `METHODS`, else `other`, so that a client cannot add
/// series without bound by writing ever new methods (PLAT-08-04; R12's bounded labels).
pub fn method_label(method: &str) -> &str {
    if METHODS.contains(&method) {
        method
    } else {
        "other"
    }
}

const HTTP: [(&str, &str, &str); 4] = [
    (
        "http_requests_total",
        "counter",
        "Requests answered, by method, route template and status.",
    ),
    (
        "http_request_duration_seconds",
        "histogram",
        "Time to answer a request, by method and route template.",
    ),
    (
        "http_requests_in_flight",
        "gauge",
        "Requests being answered, by route template.",
    ),
    (
        "http_request_failures_total",
        "counter",
        "Requests that failed, by route template and failure code.",
    ),
];

/// `OrderPlaced` -> `order_placed`: an underscore before each capital that follows a lower-case letter or a digit,
/// then lower case (as the configuration keys, X-905).
pub fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if c.is_ascii_uppercase()
            && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
        prev = Some(c);
    }
    out
}

/// A label value in the text format: backslash, double quote and line feed escaped.
pub fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// A whole number of nanoseconds as decimal seconds, exactly: 12000000 -> 0.012, 3000000000 -> 3.
pub fn seconds(ns: i128) -> String {
    let (whole, frac) = (ns.div_euclid(1_000_000_000), ns.rem_euclid(1_000_000_000));
    if frac == 0 {
        whole.to_string()
    } else {
        let f = format!("{frac:09}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    }
}

fn labels(pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", escape(v)))
        .collect();
    format!("{{{}}}", parts.join(","))
}

#[derive(Default)]
struct State {
    /// metric name -> (label names, label values -> count)
    counters: BTreeMap<String, (Vec<String>, BTreeMap<Vec<String>, u64>)>,
    requests: BTreeMap<(String, String, String), u64>,
    /// (method, route) -> each bucket's count (cumulative), the count, the sum in nanoseconds
    durations: BTreeMap<(String, String), (Vec<u64>, u64, i128)>,
    in_flight: BTreeMap<String, i64>,
    failures: BTreeMap<(String, String), u64>,
    database: ClientHistograms,
    client: ClientHistograms,
    server_addresses: BTreeSet<String>,
    tracing: bool,
    dropped: u64,
}

/// A metric registry: the process has one (`registry()`); a test or the table makes its own.
#[derive(Default)]
pub struct Registry {
    state: Mutex<State>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// One `record` of a counted schema: its fields, in declaration order, with their label texts.
    pub fn count(&self, schema: &str, fields: &[(&str, &str)]) {
        let name = snake(schema) + "_total";
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = s.counters.entry(name).or_insert_with(|| {
            (
                fields.iter().map(|(k, _)| snake(k)).collect(),
                BTreeMap::new(),
            )
        });
        let key: Vec<String> = fields.iter().map(|(_, v)| v.to_string()).collect();
        *entry.1.entry(key).or_insert(0) += 1;
    }

    /// Forget every series: the VM runs several programs in one process, each with its own registry's view.
    pub fn reset(&self) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::default();
    }

    pub fn request_started(&self, route: &str) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *s.in_flight.entry(route.to_string()).or_insert(0) += 1;
    }

    pub fn request_finished(
        &self,
        method: &str,
        route: &str,
        status: u16,
        duration_ns: i128,
        failure: Option<&str>,
    ) {
        let method = method_label(method);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let f = s.in_flight.entry(route.to_string()).or_insert(0);
        *f = (*f - 1).max(0);
        *s.requests
            .entry((method.to_string(), route.to_string(), status.to_string()))
            .or_insert(0) += 1;
        let h = s
            .durations
            .entry((method.to_string(), route.to_string()))
            .or_insert_with(|| (vec![0; BUCKETS.len()], 0, 0));
        for (i, (_, bound)) in BUCKETS.iter().enumerate() {
            if duration_ns <= *bound {
                h.0[i] += 1;
            }
        }
        h.1 += 1;
        h.2 += duration_ns.max(0);
        if let Some(code) = failure {
            *s.failures
                .entry((route.to_string(), code.to_string()))
                .or_insert(0) += 1;
        }
    }

    fn observe(series: &mut ClientHistograms, key: (String, String, String), duration_ns: i128) {
        let h = series
            .entry(key)
            .or_insert_with(|| (vec![0; CLIENT_BUCKETS.len()], 0, 0));
        for (i, (_, bound)) in CLIENT_BUCKETS.iter().enumerate() {
            if duration_ns <= *bound {
                h.0[i] += 1;
            }
        }
        h.1 += 1;
        h.2 += duration_ns.max(0);
    }

    /// One completed data-kit operation: declaration names, never SQL or parameters.
    pub fn record_db(&self, operation: &str, collection: &str, duration_ns: i128) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::observe(
            &mut s.database,
            ("sqlite".into(), operation.into(), collection.into()),
            duration_ns,
        );
    }

    /// One completed client call; retain the first 64 host values, and group later values as `other`.
    pub fn record_client(&self, method: &str, host: &str, status: &str, duration_ns: i128) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let host = if s.server_addresses.contains(host) {
            host
        } else if s.server_addresses.len() < 64 {
            s.server_addresses.insert(host.into());
            host
        } else {
            "other"
        };
        Self::observe(
            &mut s.client,
            (method_label(method).into(), host.into(), status.into()),
            duration_ns,
        );
    }

    pub fn set_tracing(&self, enabled: bool) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).tracing = enabled;
    }

    pub fn spans_dropped(&self, count: u64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.dropped = s.dropped.saturating_add(count);
    }

    pub fn exposition(&self) -> String {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<String> = Vec::new();
        let family = |out: &mut Vec<String>, (name, kind, help): (&str, &str, &str)| {
            out.push(format!("# HELP {name} {help}"));
            out.push(format!("# TYPE {name} {kind}"));
        };
        let name = HTTP[0].0;
        family(&mut out, HTTP[0]);
        for ((m, r, st), n) in &s.requests {
            out.push(format!(
                "{name}{} {n}",
                labels(&[("method", m), ("route", r), ("status", st)])
            ));
        }
        let name = HTTP[1].0;
        family(&mut out, HTTP[1]);
        for ((m, r), (buckets, count, sum)) in &s.durations {
            for (i, (le, _)) in BUCKETS.iter().enumerate() {
                out.push(format!(
                    "{name}_bucket{} {}",
                    labels(&[("method", m), ("route", r), ("le", le)]),
                    buckets[i]
                ));
            }
            out.push(format!(
                "{name}_bucket{} {count}",
                labels(&[("method", m), ("route", r), ("le", "+Inf")])
            ));
            out.push(format!(
                "{name}_sum{} {}",
                labels(&[("method", m), ("route", r)]),
                seconds(*sum)
            ));
            out.push(format!(
                "{name}_count{} {count}",
                labels(&[("method", m), ("route", r)])
            ));
        }
        let name = HTTP[2].0;
        family(&mut out, HTTP[2]);
        for (r, n) in &s.in_flight {
            out.push(format!("{name}{} {n}", labels(&[("route", r)])));
        }
        let name = HTTP[3].0;
        family(&mut out, HTTP[3]);
        for ((r, c), n) in &s.failures {
            out.push(format!(
                "{name}{} {n}",
                labels(&[("route", r), ("code", c)])
            ));
        }
        for (name, (names, series)) in &s.counters {
            out.push(format!("# HELP {name} Events recorded."));
            out.push(format!("# TYPE {name} counter"));
            for (key, n) in series {
                let pairs: Vec<(&str, &str)> = names
                    .iter()
                    .map(String::as_str)
                    .zip(key.iter().map(String::as_str))
                    .collect();
                out.push(format!("{name}{} {n}", labels(&pairs)));
            }
        }
        for ((name, help, names), series) in CLIENT_FAMILIES.iter().zip([&s.database, &s.client]) {
            if series.is_empty() {
                continue;
            }
            family(&mut out, (name, "histogram", help));
            for ((a, b, c), (buckets, count, sum)) in series {
                let pairs = [
                    (names[0], a.as_str()),
                    (names[1], b.as_str()),
                    (names[2], c.as_str()),
                ];
                for (i, (le, _)) in CLIENT_BUCKETS.iter().enumerate() {
                    let mut bucket_pairs = pairs.to_vec();
                    bucket_pairs.push(("le", le));
                    out.push(format!(
                        "{name}_bucket{} {}",
                        labels(&bucket_pairs),
                        buckets[i]
                    ));
                }
                let mut infinite = pairs.to_vec();
                infinite.push(("le", "+Inf"));
                out.push(format!("{name}_bucket{} {count}", labels(&infinite)));
                out.push(format!("{name}_sum{} {}", labels(&pairs), seconds(*sum)));
                out.push(format!("{name}_count{} {count}", labels(&pairs)));
            }
        }
        if s.tracing {
            family(
                &mut out,
                (
                    "telemetry_spans_dropped_total",
                    "counter",
                    "Spans dropped before export.",
                ),
            );
            out.push(format!("telemetry_spans_dropped_total {}", s.dropped));
        }
        out.join("\n") + "\n"
    }
}

impl AsRef<Registry> for Registry {
    fn as_ref(&self) -> &Registry {
        self
    }
}

/// The process's registry.
pub fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(Registry::new)
}

/// The development adapters' view of the registry (X-908): when the program ends, however it ends, its exposition
/// goes to the file FORTIS_METRICS_FILE names, when it is set.
pub fn write_file() {
    if let Some(path) = std::env::var_os("FORTIS_METRICS_FILE") {
        if !path.is_empty() {
            let _ = std::fs::write(path, registry().exposition());
        }
    }
}

/// Writes the exposition file when dropped, so every way a run ends (a result, a failure, an unwinding) writes it.
pub struct WriteAtEnd;

impl Drop for WriteAtEnd {
    fn drop(&mut self) {
        write_file();
    }
}

/// One event of the shared table (interpreter/metrics.py `run`).
pub enum Event {
    Record {
        schema: String,
        fields: Vec<(String, String)>,
    },
    Start(String),
    Database {
        operation: String,
        collection: String,
        duration_ns: i128,
    },
    Client {
        method: String,
        host: String,
        status: String,
        duration_ns: i128,
    },
    Tracing(bool),
    Dropped(u64),
    Finish {
        method: String,
        route: String,
        status: u16,
        duration_ns: i128,
        failure: Option<String>,
    },
}

/// The exposition after `events`, for the shared table.
pub fn run(events: &[Event]) -> String {
    let r = Registry::new();
    for e in events {
        match e {
            Event::Record { schema, fields } => {
                let fs: Vec<(&str, &str)> = fields
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                r.count(schema, &fs);
            }
            Event::Start(route) => r.request_started(route),
            Event::Database {
                operation,
                collection,
                duration_ns,
            } => r.record_db(operation, collection, *duration_ns),
            Event::Client {
                method,
                host,
                status,
                duration_ns,
            } => r.record_client(method, host, status, *duration_ns),
            Event::Tracing(enabled) => r.set_tracing(*enabled),
            Event::Dropped(count) => r.spans_dropped(*count),
            Event::Finish {
                method,
                route,
                status,
                duration_ns,
                failure,
            } => r.request_finished(method, route, *status, *duration_ns, failure.as_deref()),
        }
    }
    r.exposition()
}
