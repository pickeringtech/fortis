//! A runtime record's text (PROG-DIA-07): the line a person reads on a terminal, rendered from the record and carrying
//! nothing it does not. It is the port of interpreter/records.py `render` for the records a running program writes, kind
//! for kind and word for word; the VM and native code share it (X-1285, X-1365; D-1915, D-2348), and
//! `fortis_vm::render` adds the test runner's records. tests/cases/runtime/record_text.json is the arbiter.
//!
//! Every text a program supplies (a payload value, a message, a note, a log's or an observation's field value) is written
//! through `text_value`, so one record's text never breaks a line, starts another record's line or drives the terminal
//! (LR 10.3, 13; X-1228; D-1917). The JSON record keeps the characters themselves.

use crate::failure::{failure_text, text_value};
use fortis_diag::Json;

/// A value as a record's text shows it: a string as its own content, anything else as its JSON.
pub fn plain(j: &Json) -> String {
    match j {
        Json::Str(x) => x.clone(),
        other => other.to_line(),
    }
}

/// A named field list (a payload, a log's or an observation's fields) in its text order (`order`, LR 10.3, 13; X-1227):
/// the keys `order` names, then any it does not, in the record's sorted order. Without an order, the record's order.
fn ordered<K: AsRef<str>>(obj: Option<&Json>, order: Option<&[K]>) -> Vec<(String, String)> {
    let Some(Json::Obj(fields)) = obj else { return vec![] };
    let mut out: Vec<(String, String)> = Vec::with_capacity(fields.len());
    if let Some(keys) = order {
        for k in keys.iter().map(AsRef::as_ref) {
            if let Some(v) = fields.get(k) {
                if !out.iter().any(|(seen, _)| seen == k) {
                    out.push((k.to_string(), plain(v)));
                }
            }
        }
    }
    for (k, v) in fields {
        if !out.iter().any(|(seen, _)| seen == k) {
            out.push((k.clone(), plain(v)));
        }
    }
    out
}

/// The text of one runtime record. `order` is the text order of its named fields (`fortis_vm::text_order`): a
/// failure's payload as its error declares them, a log's fields as its statement writes them, an observation's as the
/// activation captured them or the `record` statement names them. None for a kind a running program does not write.
pub fn record_text<K: AsRef<str>>(r: &Json, order: Option<&[K]>) -> Option<String> {
    let s = |k: &str| r.get(k).map(plain).unwrap_or_default();
    // a program's text, escaped (X-1228)
    let t = |k: &str| text_value(&s(k)).into_owned();
    let shown = |key: &str, sep: &str| {
        ordered(r.get(key), order).into_iter().map(|(k, v)| format!("{k}{sep}{}", text_value(&v))).collect::<Vec<_>>().join(", ")
    };
    Some(match s("kind").as_str() {
        "audit" => format!("audit {} {} at {}", t("event"), t("secret"), t("at")),
        "runtime-failure" => {
            let origin = |k: &str| r.get("origin").and_then(|o| o.get(k)).map(plain).unwrap_or_default();
            let line = match r.get("origin").and_then(|o| o.get("line")) {
                Some(Json::Int(n)) if *n > 0 => *n as u32,
                _ => 0,
            };
            let pay = ordered(r.get("payload"), order);
            let notes: Vec<String> = match r.get("annotations") {
                Some(Json::Arr(a)) => a.iter().map(plain).collect(),
                _ => vec![],
            };
            // failure_text escapes the payload's values, the message and the notes itself (D-1759)
            failure_text(&s("code"), &origin("function"), Some((&origin("file"), line)), &pay, &s("message"), &notes)
        }
        "observation-frame" => {
            let fields = shown("fields", "=");
            format!("frame {} of {} [{}]", t("schema"), t("function"), t("outcome")) + &if fields.is_empty() { String::new() } else { format!(": {fields}") }
        }
        "observation-event" => {
            let fields = shown("fields", "=");
            format!("event {}", t("schema")) + &if fields.is_empty() { String::new() } else { format!(": {fields}") }
        }
        "log" => {
            let fields = shown("fields", ": ");
            let fields = if fields.is_empty() { fields } else { format!(" ({fields})") };
            let place = if r.get("request").is_some() {
                format!(" [request {} {}]", t("request"), t("route"))
            } else if r.get("job").is_some() {
                format!(" [job {}{}]", t("job"), if r.get("run").is_some() { format!(" run {}", t("run")) } else { String::new() })
            } else {
                String::new()
            };
            format!("{}: {}{fields}{place}", t("level"), t("message"))
        }
        // a run's record (Platform 5.5; X-1410), as records::job writes its text
        "job" if s("outcome") == "skipped" => format!("job: {} skipped", t("job")),
        "job" => {
            let retry = if r.get("retry").is_some() { format!(" in {}s", t("retry")) } else { String::new() };
            let failed = if r.get("failure").is_some() { format!(" failed {}", t("failure")) } else { String::new() };
            format!("job: {} attempt {} {}{retry} after {}s{failed} [run {}]", t("job"), s("attempt"), t("outcome"), t("duration"), t("run"))
        }
        "defect" => format!("defect {} terminated task {}", t("class"), t("task")),
        "buffer-overflow" => format!("observation buffer overflow: bound {}, {} record(s) dropped", s("bound"), s("dropped")),
        "task-lifecycle" => format!("task {}: {}", t("function"), t("state")),
        "task-completion" => format!("task {} completed: {}", t("task"), t("outcome")),
        _ => return None,
    })
}
