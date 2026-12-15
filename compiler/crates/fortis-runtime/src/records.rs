//! The host's request records (v0.3 R11; X-909), the port of interpreter/records.py's `request_log`, `access` and
//! `lines`, byte for byte; tests/cases/telemetry/records.json is the arbiter. Each formatter gives the record's two
//! forms: the JSON line written off a terminal (the interpreter's `records.json_line`, compact) and the text line
//! written on one.

use crate::failure::text_value;
use crate::metrics::seconds;
use crate::telemetry::json_str;

static AS_TEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Write the host's records (these and the relay's) as their text lines rather than their JSON lines: the VM's
/// `fortis run --vm --format text`, which writes every record as `fortis run` does on a terminal (D-1915), and a native
/// program whose standard error is a terminal, which writes its own records so too (LR 4.6, 13; X-1365, D-2348).
pub fn write_as_text(on: bool) {
    AS_TEXT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the run writes its records as text (`write_as_text`).
pub fn as_text() -> bool {
    AS_TEXT.load(std::sync::atomic::Ordering::Relaxed)
}

/// A record's text as standard error shows it: in colour on a terminal (X-1363).
fn painted(text: String) -> String {
    use std::io::IsTerminal;
    fortis_diag::colour::paint(text, std::io::stderr().is_terminal())
}

/// A native record's JSON line as its run writes it: the line itself, or under `write_as_text` the record's text, its
/// named fields in `order`. The text is rendered from the line alone, so it shows nothing the JSON record hides, and a
/// kind with no text keeps its line.
pub fn shown(json: String, order: &[&str]) -> String {
    if !as_text() {
        return json;
    }
    match fortis_diag::Json::parse(&json).ok().and_then(|r| crate::record_text::record_text(&r, Some(order))) {
        Some(text) => painted(text),
        None => json,
    }
}

/// A runtime record's JSON line, as the interpreter writes every runtime record (`records.json_line`, Python's
/// `json.dumps(record, sort_keys=True, separators=(",", ":"))`): its keys sorted at every level, compact, no space
/// after `,` and `:` (the owner's decision of 27 November 2026), and each string by `telemetry::json_str`, so every
/// character outside printable ASCII is a `\u` escape. The VM writes each record it builds through this, so one record
/// is one line with the interpreter's bytes on every backend (LR 10.3; X-1295, D-1962). A diagnostic is not a runtime
/// record: it keeps `fortis_diag::Record::to_json_line`, the checkers' `ensure_ascii=False` form.
pub fn json_line(j: &fortis_diag::Json) -> String {
    ascii_line(j, true)
}

fn ascii_line(j: &fortis_diag::Json, compact: bool) -> String {
    fn write(j: &fortis_diag::Json, out: &mut String, comma: &str, colon: &str) {
        use fortis_diag::Json;
        match j {
            Json::Str(s) => json_str(out, s),
            Json::Arr(items) => {
                out.push('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(comma);
                    }
                    write(x, out, comma, colon);
                }
                out.push(']');
            }
            Json::Obj(fields) => {
                out.push('{');
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(comma);
                    }
                    json_str(out, k);
                    out.push_str(colon);
                    write(v, out, comma, colon);
                }
                out.push('}');
            }
            scalar => scalar.write(out),
        }
    }
    let mut out = String::new();
    let (comma, colon) = if compact { (",", ":") } else { (", ", ": ") };
    write(j, &mut out, comma, colon);
    out
}

/// One host record on the diagnostic plane, standard error: its JSON line, or its text line under `write_as_text`, in colour
/// on a terminal (X-1363).
pub fn write(json: &str, text: &str) {
    if as_text() {
        crate::output::line(crate::output::Stream::Stderr, &painted(text.into()));
    } else {
        crate::output::line(crate::output::Stream::Stderr, json);
    }
}

/// A key of a record's JSON line, compact as `json_line` writes it.
fn key(out: &mut String, k: &str) {
    if out.len() > 1 {
        out.push(',');
    }
    json_str(out, k);
    out.push(':');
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

/// A `log` record the host writes of its own, outside any request (an issuer's key set that could not be fetched
/// again, X-1417): `request_log`'s record without the request's ID and route.
pub fn host_log(level: &str, message: &str, function: &str, fields: &[(&str, &str)]) -> (String, String) {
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
    text(&mut j, "rule", "LANG-13-04");
    if let Some(trace) = crate::tracing::current_trace() { text(&mut j, "trace", &trace); }
    j.push('}');
    let shown: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {}", text_value(v))).collect();
    let mut t = format!("{}: {}", text_value(level), text_value(message));
    if !shown.is_empty() {
        t.push_str(&format!(" ({})", shown.join(", ")));
    }
    (j, t)
}

/// The host's access record, one per request (R11): the route is its template, never the raw path, and the duration
/// is decimal seconds, exactly.
pub fn access(request: &str, method: &str, route: &str, status: u16, duration_ns: i128, failure: Option<&str>) -> (String, String) {
    access_from(request, method, route, status, duration_ns, failure, None)
}

/// The host's `job` record, one per run's attempt when it ends and one per skipped occurrence (Platform 5.5; X-1410), as
/// interpreter/records.py `job` writes it: a payload is never written, as a request's body never is.
#[allow(clippy::too_many_arguments)]
pub fn job(name: &str, trigger: &str, outcome: &str, run: Option<&str>, attempt: Option<i64>, duration_ns: Option<i128>, failure: Option<&str>, retry_ns: Option<i128>) -> (String, String) {
    let duration = duration_ns.map(|d| seconds(d.max(0)));
    let retry = retry_ns.map(|d| seconds(d.max(0)));
    let mut j = String::from("{");
    if let Some(a) = attempt {
        key(&mut j, "attempt");
        j.push_str(&a.to_string());
    }
    if let Some(d) = &duration {
        text(&mut j, "duration", d);
    }
    if let Some(f) = failure {
        text(&mut j, "failure", f);
    }
    text(&mut j, "job", name);
    text(&mut j, "kind", "job");
    text(&mut j, "outcome", outcome);
    if let Some(r) = &retry {
        text(&mut j, "retry", r);
    }
    text(&mut j, "rule", "PLAT-05-06");
    if let Some(r) = run {
        text(&mut j, "run", r);
    }
    if let Some(trace) = crate::tracing::current_trace() { text(&mut j, "trace", &trace); }
    text(&mut j, "trigger", trigger);
    j.push('}');
    let t = if outcome == "skipped" {
        format!("job: {} skipped", text_value(name))
    } else {
        let retry = retry.map(|r| format!(" in {r}s")).unwrap_or_default();
        let failed = failure.map(|f| format!(" failed {}", text_value(f))).unwrap_or_default();
        format!("job: {} attempt {} {}{retry} after {}s{failed} [run {}]", text_value(name), attempt.unwrap_or(1), text_value(outcome),
            duration.unwrap_or_default(), text_value(run.unwrap_or("")))
    };
    (j, t)
}

/// The `log` record a run's `Logger` writes (`run.log.info(...)`; Platform 5.5, 6.6), and the host's own records about
/// a job (`job.dropped`, a run still running at the deadline): the statement's record with the job's name and the
/// run's ID, as a request's logger adds its ID and route. `fields` in the order the statement names them.
pub fn job_log(level: &str, message: &str, function: &str, fields: &[(&str, &str)], name: &str, run: Option<&str>) -> (String, String) {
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
    text(&mut j, "job", name);
    text(&mut j, "kind", "log");
    text(&mut j, "level", level);
    text(&mut j, "message", message);
    text(&mut j, "rule", "LANG-13-04");
    if let Some(r) = run {
        text(&mut j, "run", r);
    }
    if let Some(trace) = crate::tracing::current_trace() { text(&mut j, "trace", &trace); }
    j.push('}');
    let shown: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {}", text_value(v))).collect();
    let mut t = format!("{}: {}", text_value(level), text_value(message));
    if !shown.is_empty() {
        t.push_str(&format!(" ({})", shown.join(", ")));
    }
    t.push_str(&format!(" [job {}", text_value(name)));
    if let Some(r) = run {
        t.push_str(&format!(" run {}", text_value(r)));
    }
    t.push(']');
    (j, t)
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
            for record in [access, log] { assert!(record.contains("\"trace\":\"1234567890abcdef1234567890abcdef\"")); }
        }
        assert!(!super::access("r", "GET", "/t", 200, 0, None).0.contains("\"trace\""));
        assert!(!super::request_log("info", "done", "f", &[], "r", "/t").0.contains("\"trace\""));
    }
}
