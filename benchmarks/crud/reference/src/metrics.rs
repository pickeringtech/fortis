//! The service's telemetry: the Fortis host's standard request metrics and the data kit's database-operation
//! histogram (fortis-runtime's `metrics.rs`), with the same families, labels, buckets and update points, in a Rust
//! programmer's own storage: static label strings, one mutex over the registry as the host's has. The exposition is
//! the host's text, byte for byte, and goes to the file `FORTIS_METRICS_FILE` names when the service ends, as the
//! Fortis service's does, so that the apparatus can compare the two after the same requests.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

/// The request-duration histogram's upper bounds: the host's server buckets, as written and in nanoseconds.
pub const BUCKETS: [(&str, u128); 11] = [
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

/// The database-operation histogram's upper bounds: the host's client buckets.
pub const CLIENT_BUCKETS: [(&str, u128); 9] = [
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

/// The methods a request is counted under by name; any other is `other`.
pub fn method_label(method: &str) -> &'static str {
    match method {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "other",
    }
}

#[derive(Clone)]
struct Histogram<const N: usize> {
    buckets: [u64; N],
    count: u64,
    sum_ns: u128,
}

impl<const N: usize> Histogram<N> {
    fn new() -> Self {
        Histogram { buckets: [0; N], count: 0, sum_ns: 0 }
    }

    fn observe(&mut self, bounds: &[(&str, u128); N], ns: u128) {
        for (n, (_, bound)) in self.buckets.iter_mut().zip(bounds) {
            if ns <= *bound {
                *n += 1;
            }
        }
        self.count += 1;
        self.sum_ns += ns;
    }
}

#[derive(Default)]
struct State {
    requests: BTreeMap<(&'static str, &'static str, u16), u64>,
    durations: BTreeMap<(&'static str, &'static str), Histogram<11>>,
    in_flight: BTreeMap<&'static str, i64>,
    failures: BTreeMap<(&'static str, &'static str), u64>,
    database: BTreeMap<(&'static str, &'static str), Histogram<9>>,
}

/// The registry: one per service.
#[derive(Default)]
pub struct Registry {
    state: Mutex<State>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A request has been routed: it is in flight under its route template.
    pub fn request_started(&self, route: &'static str) {
        *self.state().in_flight.entry(route).or_insert(0) += 1;
    }

    /// A request has been answered: counted by method, route and status, its duration observed by method and route,
    /// and its failure counted by route and code.
    pub fn request_finished(&self, method: &'static str, route: &'static str, status: u16, ns: u128, failure: Option<&'static str>) {
        let mut s = self.state();
        let f = s.in_flight.entry(route).or_insert(0);
        *f = (*f - 1).max(0);
        *s.requests.entry((method, route, status)).or_insert(0) += 1;
        s.durations.entry((method, route)).or_insert_with(Histogram::new).observe(&BUCKETS, ns);
        if let Some(code) = failure {
            *s.failures.entry((route, code)).or_insert(0) += 1;
        }
    }

    /// One database operation (`CONNECT`, or a statement's operation and table), however it ended.
    pub fn record_db(&self, operation: &'static str, collection: &'static str, ns: u128) {
        self.state().database.entry((operation, collection)).or_insert_with(Histogram::new).observe(&CLIENT_BUCKETS, ns);
    }

    /// A guard that records one database operation when it is dropped, as the data kit's `Operation` does, so that a
    /// refused operation is observed too.
    pub fn operation<'a>(&'a self, operation: &'static str, collection: &'static str) -> Operation<'a> {
        Operation { registry: self, operation, collection, begun: Instant::now() }
    }

    /// The registry in the Prometheus text format, in the host's order.
    pub fn exposition(&self) -> String {
        let s = self.state();
        let mut out = String::new();
        let family = |out: &mut String, name: &str, kind: &str, help: &str| {
            out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
        };
        family(&mut out, "http_requests_total", "counter", "Requests answered, by method, route template and status.");
        for ((m, r, st), n) in &s.requests {
            out.push_str(&format!("http_requests_total{} {n}\n", labels(&[("method", m), ("route", r), ("status", &st.to_string())])));
        }
        let name = "http_request_duration_seconds";
        family(&mut out, name, "histogram", "Time to answer a request, by method and route template.");
        for ((m, r), h) in &s.durations {
            histogram(&mut out, name, &[("method", m), ("route", r)], &BUCKETS, &h.buckets, h.count, h.sum_ns);
        }
        family(&mut out, "http_requests_in_flight", "gauge", "Requests being answered, by route template.");
        for (r, n) in &s.in_flight {
            out.push_str(&format!("http_requests_in_flight{} {n}\n", labels(&[("route", r)])));
        }
        family(&mut out, "http_request_failures_total", "counter", "Requests that failed, by route template and failure code.");
        for ((r, c), n) in &s.failures {
            out.push_str(&format!("http_request_failures_total{} {n}\n", labels(&[("route", r), ("code", c)])));
        }
        if !s.database.is_empty() {
            let name = "db_client_operation_duration_seconds";
            family(&mut out, name, "histogram", "Time for a database operation, by system, operation and collection.");
            for ((o, c), h) in &s.database {
                histogram(&mut out, name, &[("system", "sqlite"), ("operation", o), ("collection", c)], &CLIENT_BUCKETS, &h.buckets, h.count, h.sum_ns);
            }
        }
        out
    }
}

/// Records one database operation when dropped.
pub struct Operation<'a> {
    registry: &'a Registry,
    operation: &'static str,
    collection: &'static str,
    begun: Instant,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        self.registry.record_db(self.operation, self.collection, self.begun.elapsed().as_nanos());
    }
}

fn histogram<const N: usize>(out: &mut String, name: &str, pairs: &[(&str, &str)], bounds: &[(&str, u128); N], buckets: &[u64; N], count: u64, sum_ns: u128) {
    for ((le, _), n) in bounds.iter().zip(buckets) {
        let mut with = pairs.to_vec();
        with.push(("le", le));
        out.push_str(&format!("{name}_bucket{} {n}\n", labels(&with)));
    }
    let mut with = pairs.to_vec();
    with.push(("le", "+Inf"));
    out.push_str(&format!("{name}_bucket{} {count}\n", labels(&with)));
    out.push_str(&format!("{name}_sum{} {}\n", labels(pairs), seconds(sum_ns)));
    out.push_str(&format!("{name}_count{} {count}\n", labels(pairs)));
}

fn labels(pairs: &[(&str, &str)]) -> String {
    let parts: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}=\"{}\"", escape(v))).collect();
    format!("{{{}}}", parts.join(","))
}

/// A label value in the text format: backslash, double quote and line feed escaped.
fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// Whole nanoseconds as decimal seconds, exactly, without trailing zeros.
pub fn seconds(ns: u128) -> String {
    let (whole, frac) = (ns / 1_000_000_000, ns % 1_000_000_000);
    if frac == 0 {
        whole.to_string()
    } else {
        let f = format!("{frac:09}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exposition_is_the_hosts() {
        let r = Registry::new();
        r.request_started("/items");
        r.record_db("CONNECT", "", 300_000);
        r.record_db("SELECT", "", 2_000_000);
        r.request_finished("GET", "/items", 200, 3_000_000, None);
        r.request_started("unmatched");
        r.request_finished("PATCH", "unmatched", 405, 60_000, Some("http.method_not_allowed"));
        let text = r.exposition();
        assert!(text.starts_with("# HELP http_requests_total Requests answered, by method, route template and status.\n# TYPE http_requests_total counter\nhttp_requests_total{method=\"GET\",route=\"/items\",status=\"200\"} 1\nhttp_requests_total{method=\"PATCH\",route=\"unmatched\",status=\"405\"} 1\n"), "{text}");
        assert!(text.contains("http_request_duration_seconds_bucket{method=\"GET\",route=\"/items\",le=\"0.005\"} 1\n"));
        assert!(text.contains("http_request_duration_seconds_sum{method=\"GET\",route=\"/items\"} 0.003\nhttp_request_duration_seconds_count{method=\"GET\",route=\"/items\"} 1\n"));
        assert!(text.contains("# TYPE http_requests_in_flight gauge\nhttp_requests_in_flight{route=\"/items\"} 0\nhttp_requests_in_flight{route=\"unmatched\"} 0\n"));
        assert!(text.contains("http_request_failures_total{route=\"unmatched\",code=\"http.method_not_allowed\"} 1\n"));
        assert!(text.contains("db_client_operation_duration_seconds_bucket{system=\"sqlite\",operation=\"CONNECT\",collection=\"\",le=\"0.001\"} 1\n"));
        assert!(text.contains("db_client_operation_duration_seconds_bucket{system=\"sqlite\",operation=\"SELECT\",collection=\"\",le=\"0.001\"} 0\n"));
        assert!(text.ends_with("db_client_operation_duration_seconds_count{system=\"sqlite\",operation=\"SELECT\",collection=\"\"} 1\n"));
        // the database family is left out until an operation is observed, as the host's is
        assert!(!Registry::new().exposition().contains("db_client"));
    }

    #[test]
    fn methods_outside_the_host_list_are_other() {
        assert_eq!((method_label("GET"), method_label("OPTIONS"), method_label("BREW")), ("GET", "OPTIONS", "other"));
    }

    #[test]
    fn seconds_are_exact() {
        assert_eq!((seconds(12_000_000), seconds(3_000_000_000), seconds(0), seconds(218_910)), ("0.012".into(), "3".into(), "0".into(), "0.00021891".into()));
    }
}
