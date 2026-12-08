//! The host's request records (v0.3 R11; X-909), the port of interpreter/records.py's `request_log`, `access` and
//! `lines`, byte for byte; tests/cases/telemetry/records.json is the arbiter. Each formatter gives the record's two
//! forms: the JSON line written off a terminal (Python's `json.dumps(record, sort_keys=True)`) and the text line
//! written on one.

use crate::failure::text_value;
use crate::metrics::seconds;
use crate::telemetry::json_str;

static AS_TEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Write the host's records (these and the relay's) as their text lines rather than their JSON lines: the VM's
/// `fortis run --vm --format text`, which writes every record as `fortis run` does on a terminal (D-1915). Native code
/// never sets it, and writes JSON lines, as every native record is.
pub fn write_as_text(on: bool) {
    AS_TEXT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A runtime record's JSON line, as the interpreter writes every runtime record (`json.dumps(record, sort_keys=True)`):
/// its keys sorted at every level, `", "` and `": "` between them, and each string by `telemetry::json_str`, so every
/// character outside printable ASCII is a `\u` escape. The VM writes each record it builds through this, so one record
/// is one line with the interpreter's bytes on every backend (LR 10.3; X-1295, D-1962). A diagnostic is not a runtime
/// record: it keeps `fortis_diag::Json::to_line`, the checkers' `ensure_ascii=False` form.
pub fn json_line(j: &fortis_diag::Json) -> String {
    fn write(j: &fortis_diag::Json, out: &mut String) {
        use fortis_diag::Json;
        match j {
            Json::Str(s) => json_str(out, s),
            Json::Arr(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write(x, out);
                }
                out.push(']');
            }
            Json::Obj(fields) => {
                out.push('{');
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    json_str(out, k);
                    out.push_str(": ");
                    write(v, out);
                }
                out.push('}');
            }
            scalar => scalar.write(out),
        }
    }
    let mut out = String::new();
    write(j, &mut out);
    out
}

/// One host record on the diagnostic plane, standard error: its JSON line, or its text line under `write_as_text`, in colour
/// on a terminal (X-1363).
pub fn write(json: &str, text: &str) {
    if AS_TEXT.load(std::sync::atomic::Ordering::Relaxed) {
        use std::io::IsTerminal;
        crate::output::line(crate::output::Stream::Stderr, &fortis_diag::colour::paint(text.into(), std::io::stderr().is_terminal()));
    } else {
        crate::output::line(crate::output::Stream::Stderr, json);
    }
}

fn key(out: &mut String, k: &str) {
    if out.len() > 1 {
        out.push_str(", ");
    }
    json_str(out, k);
    out.push_str(": ");
}

fn text(out: &mut String, k: &str, v: &str) {
    key(out, k);
    json_str(out, v);
}

/// The `log` record a request's `Logger` writes (R11, MM-RID): the statement's record with the request's ID and route
/// template. `fields` in the order the statement names them (the text line keeps it; the JSON line sorts them).
pub fn request_log(level: &str, message: &str, function: &str, fields: &[(&str, &str)], request: &str, route: &str) -> (String, String) {
    let mut j = String::from("{");
    if !fields.is_empty() {
        key(&mut j, "fields");
        let mut sorted: Vec<&(&str, &str)> = fields.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        let mut o = String::from("{");
        for (k, v) in sorted {
            text(&mut o, k, v);
        }
        o.push('}');
        j.push_str(&o);
    }
    text(&mut j, "function", function);
    text(&mut j, "kind", "log");
    text(&mut j, "level", level);
    text(&mut j, "message", message);
    text(&mut j, "request", request);
    text(&mut j, "route", route);
    text(&mut j, "rule", "LANG-13-04");
    if let Some(trace) = crate::tracing::current_trace() { text(&mut j, "trace", &trace); }
    j.push('}');
    // the text escapes every control character of what it writes (X-1228; D-1917): a request's ID may be the client's
    let shown: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {}", text_value(v))).collect();
    let mut t = format!("{}: {}", text_value(level), text_value(message));
    if !shown.is_empty() {
        t.push_str(&format!(" ({})", shown.join(", ")));
    }
    t.push_str(&format!(" [request {} {}]", text_value(request), text_value(route)));
    (j, t)
}

/// The host's access record, one per request (R11): the route is its template, never the raw path, and the duration
/// is decimal seconds, exactly.
pub fn access(request: &str, method: &str, route: &str, status: u16, duration_ns: i128, failure: Option<&str>) -> (String, String) {
    access_from(request, method, route, status, duration_ns, failure, None)
}

/// A served request's client and connection on its access record, as the interpreter's server adds them: the
/// client's address, `https` or `http`, and whether the request's deadline passed.
pub struct Connection<'a> {
    pub client: &'a str,
    pub secure: bool,
    pub timed_out: bool,
}

/// The access record of a request a server read off a connection: `access`'s, with the connection's `client`,
/// `scheme` and (when the deadline passed) `timeout`, every key in its sorted place, so the line is the interpreter's
/// (X-1295; D-1963).
pub fn access_from(request: &str, method: &str, route: &str, status: u16, duration_ns: i128, failure: Option<&str>, connection: Option<Connection<'_>>) -> (String, String) {
    let duration = seconds(duration_ns);
    let mut j = String::from("{");
    if let Some(c) = &connection {
        text(&mut j, "client", c.client);
    }
    text(&mut j, "duration", &duration);
    if let Some(f) = failure {
        text(&mut j, "failure", f);
    }
    text(&mut j, "kind", "access");
    text(&mut j, "method", method);
    text(&mut j, "request", request);
    text(&mut j, "route", route);
    text(&mut j, "rule", "PLAT-04-06");
    if let Some(c) = &connection {
        text(&mut j, "scheme", if c.secure { "https" } else { "http" });
    }
    key(&mut j, "status");
    j.push_str(&status.to_string());
    if let Some(c) = &connection {
        if c.timed_out {
            key(&mut j, "timeout");
            j.push_str("true");
        }
    }
    if let Some(trace) = crate::tracing::current_trace() { text(&mut j, "trace", &trace); }
    j.push('}');
    let failed = failure.map(|f| format!(" failed {}", text_value(f))).unwrap_or_default();
    let t = format!("access: {} {} {status} in {duration}s{failed} [request {}]", text_value(method), text_value(route), text_value(request));
    (j, t)
}

#[cfg(test)]
mod tests {
    #[test]
    fn correlation_is_scoped_to_the_request_context() {
        let context = crate::tracing::Context::parse("00-1234567890abcdef1234567890abcdef-1234567890abcdef-01", None).unwrap();
        {
            let _context = crate::tracing::activate(Some(context));
            let (access, _) = super::access("r", "GET", "/t", 200, 0, None);
            let (log, _) = super::request_log("info", "done", "f", &[], "r", "/t");
            for record in [access, log] { assert!(record.contains("\"trace\": \"1234567890abcdef1234567890abcdef\"")); }
        }
        assert!(!super::access("r", "GET", "/t", 200, 0, None).0.contains("\"trace\""));
        assert!(!super::request_log("info", "done", "f", &[], "r", "/t").0.contains("\"trace\""));
    }
}
