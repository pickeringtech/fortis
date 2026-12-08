//! A runtime record's text (PROG-DIA-07): the line a person reads on a terminal, rendered from the record and carrying
//! nothing it does not. It is the port of interpreter/records.py `render`, kind for kind and word for word, so that
//! `fortis run --vm`, `fortisc vm --program` and `fortisc test` write the text `fortis run` and `fortis test` write
//! (X-1217, X-1227; D-1915). tests/cases/runtime/record_text.json is the arbiter on both sides.
//!
//! Every text a program supplies (a payload value, a message, a note, a log's or an observation's field value, a test's
//! name, case and evidence, a snapshot's changed lines) is written through `text_value`, so one record's text never
//! breaks a line, starts another record's line or drives the terminal (LR 10.3, 13; X-1228; D-1917). The JSON record
//! keeps the characters themselves.

use fortis_diag::Json;
use fortis_runtime::failure::{failure_text, text_value};

/// A value as a record's text shows it: a string as its own content, anything else as its JSON.
fn plain(j: &Json) -> String {
    match j {
        Json::Str(x) => x.clone(),
        other => other.to_line(),
    }
}

/// A named field list (a payload, a log's or an observation's fields) in its text order (`order`, LR 10.3, 13; X-1227):
/// the keys `order` names, then any it does not, in the record's sorted order. Without an order, the record's order.
fn ordered(obj: Option<&Json>, order: Option<&[String]>) -> Vec<(String, String)> {
    let Some(Json::Obj(fields)) = obj else { return vec![] };
    let mut out: Vec<(String, String)> = Vec::with_capacity(fields.len());
    if let Some(keys) = order {
        for k in keys {
            if let Some(v) = fields.get(k) {
                if !out.iter().any(|(seen, _)| seen == k) {
                    out.push((k.clone(), plain(v)));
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

/// The conformance harness's line for one of the VM's flat records (`fortisc vm`'s `record: k=v; k=v`): each entry as
/// `key=value`, the value through `text_value`, so a value a program supplies never breaks the line or forges another
/// (D-1916), and a log's `fields` as its JSON object in the order its statement writes them (`field_order`, X-1227).
/// Entries the harness keeps for itself (`__test_json`) are left out.
pub fn harness_line(rec: &crate::machine::Record) -> String {
    let order: Option<Vec<&str>> = rec.iter().find(|(k, _)| k == "field_order").map(|(_, v)| v.split(',').filter(|k| !k.is_empty()).collect());
    let entries: Vec<String> = rec
        .iter()
        .filter(|(k, _)| !k.starts_with("__"))
        .map(|(k, v)| {
            let value = match (k.as_str(), &order, Json::parse(v)) {
                ("fields", Some(order), Ok(Json::Obj(fields))) => {
                    let mut keys: Vec<&str> = order.iter().copied().filter(|k| fields.contains_key(*k)).collect();
                    keys.extend(fields.keys().map(String::as_str).filter(|k| !order.contains(k)));
                    let shown: Vec<String> = keys.iter().map(|k| format!("{}: {}", Json::str(*k).to_line(), fields[*k].to_line())).collect();
                    format!("{{{}}}", shown.join(", "))
                }
                _ => v.clone(),
            };
            format!("{k}={}", text_value(&value))
        })
        .collect();
    entries.join("; ")
}

/// The text of one runtime record. `order` is the text order of its named fields (`fortis_vm::text_order`): a
/// failure's payload as its error declares them, a log's fields as its statement writes them, an observation's as the
/// activation captured them or the `record` statement names them. A kind this renderer does not know is written as
/// its JSON line, so nothing is lost.
pub fn record_text(r: &Json, order: Option<&[String]>) -> String {
    let s = |k: &str| r.get(k).map(plain).unwrap_or_default();
    // a program's text, escaped (X-1228)
    let t = |k: &str| text_value(&s(k)).into_owned();
    let shown = |key: &str, sep: &str| {
        ordered(r.get(key), order).into_iter().map(|(k, v)| format!("{k}{sep}{}", text_value(&v))).collect::<Vec<_>>().join(", ")
    };
    match s("kind").as_str() {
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
            let place = if r.get("request").is_some() { format!(" [request {} {}]", t("request"), t("route")) } else { String::new() };
            format!("{}: {}{fields}{place}", t("level"), t("message"))
        }
        "access" => {
            let failed = if r.get("failure").is_some() { format!(" failed {}", t("failure")) } else { String::new() };
            format!("access: {} {} {} in {}s{failed} [request {}]", t("method"), t("route"), s("status"), t("duration"), t("request"))
        }
        "defect" => format!("defect {} terminated task {}", t("class"), t("task")),
        "buffer-overflow" => format!("observation buffer overflow: bound {}, {} record(s) dropped", s("bound"), s("dropped")),
        "task-lifecycle" => format!("task {}: {}", t("function"), t("state")),
        "task-completion" => format!("task {} completed: {}", t("task"), t("outcome")),
        "test-result" => {
            let case = if s("case").is_empty() { String::new() } else { format!(" / {}", t("case")) };
            let ev = r.get("evidence");
            let evidence = |k: &str| ev.and_then(|e| e.get(k)).map(|v| text_value(&plain(v)).into_owned()).unwrap_or_default();
            let detail = match ev.and_then(|e| e.get("actual")) {
                Some(_) => {
                    let line = match ev.and_then(|e| e.get("line")) {
                        Some(l) => format!(" (line {})", plain(l)),
                        None => String::new(),
                    };
                    format!(": expected {}, actual {}{line}", evidence("expected"), evidence("actual"))
                }
                None => String::new(),
            };
            // a snapshot's changed lines (14, X-861), each on its own line
            let changes: String = match ev.and_then(|e| e.get("diff")) {
                Some(Json::Arr(lines)) => lines.iter().map(|l| format!("\n  {}", text_value(&plain(l)))).collect(),
                _ => String::new(),
            };
            format!("{} {}{case}{detail}{changes}", s("status").to_uppercase(), t("test"))
        }
        "property-failure" => {
            // each input in the order its property declares its parameters, as the interpreter writes it (D-1960)
            let input = |k: &str| r.get(k).map(|v| input_text(r.get("domain"), v)).unwrap_or_default();
            format!(
                "  minimal failing input ({} seed {}, {} shrinks from {}): {}\n  replay: {}",
                t("mode"),
                t("seed"),
                s("shrinks"),
                input("original"),
                input("minimal"),
                t("replay")
            )
        }
        _ => r.to_line(),
    }
}

/// A property's input as its record's text shows it (Programme 8.2; X-1295, D-1960): the value's JSON with each
/// object's keys in the order the input was made, which its domain gives: a record's or a class's fields as the
/// domain lists them (the property's parameters, for the whole input), an enum value's `variant` before its `fields`.
/// A key the domain does not name follows, sorted. Every string is written as every runtime record's JSON writes it
/// (`fortis_runtime::telemetry::json_str`), so no input breaks the record's line. The interpreter's
/// `records.input_text` is the same rule.
pub fn input_text(domain: Option<&Json>, value: &Json) -> String {
    let mut out = String::new();
    write_input(domain, value, &mut out);
    out
}

fn write_input(domain: Option<&Json>, value: &Json, out: &mut String) {
    let kind = domain.and_then(|d| d.get("kind")).and_then(Json::as_str).unwrap_or("");
    let sub = |key: &str| domain.and_then(|d| d.get(key));
    // a domain's `[name, domain]` pairs: a record's fields, an enum's variants
    let pairs = |key: &str| -> Vec<(String, Option<&Json>)> {
        match sub(key) {
            Some(Json::Arr(items)) => items
                .iter()
                .filter_map(|p| match p {
                    Json::Arr(pair) => pair.first().and_then(Json::as_str).map(|n| (n.to_string(), pair.get(1))),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        }
    };
    match (kind, value) {
        // a newtype's value and a present optional's are their own domain's
        ("newtype", v) => write_input(sub("value"), v, out),
        ("optional", v) if *v != Json::Null => write_input(sub("item"), v, out),
        (_, Json::Arr(items)) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match (kind, x) {
                    // a map is a list of `[key, value]` pairs
                    ("map", Json::Arr(pair)) => {
                        out.push('[');
                        for (j, y) in pair.iter().enumerate() {
                            if j > 0 {
                                out.push_str(", ");
                            }
                            write_input(sub(if j == 0 { "key" } else { "value" }), y, out);
                        }
                        out.push(']');
                    }
                    _ => write_input(sub("item"), x, out),
                }
            }
            out.push(']');
        }
        (_, Json::Obj(fields)) => {
            let mut keys: Vec<(String, Option<&Json>)> = match kind {
                "record" | "class" => pairs("fields"),
                "enum" => {
                    let variant = fields.get("variant").and_then(Json::as_str).unwrap_or("");
                    let shape = pairs("variants").into_iter().find(|(n, _)| n == variant).and_then(|(_, d)| d);
                    vec![("variant".to_string(), None), ("fields".to_string(), shape)]
                }
                _ => vec![],
            };
            keys.retain(|(k, _)| fields.contains_key(k));
            for k in fields.keys() {
                if !keys.iter().any(|(seen, _)| seen == k) {
                    keys.push((k.clone(), None));
                }
            }
            out.push('{');
            for (i, (k, d)) in keys.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fortis_runtime::telemetry::json_str(out, k);
                out.push_str(": ");
                match (kind, k.as_str(), &fields[k]) {
                    // a tuple is `{"tuple": [items]}`, each item its own domain's
                    ("tuple", "tuple", Json::Arr(items)) => {
                        let shapes: Vec<&Json> = match sub("items") {
                            Some(Json::Arr(s)) => s.iter().collect(),
                            _ => vec![],
                        };
                        out.push('[');
                        for (j, x) in items.iter().enumerate() {
                            if j > 0 {
                                out.push_str(", ");
                            }
                            write_input(shapes.get(j).copied(), x, out);
                        }
                        out.push(']');
                    }
                    (_, _, v) => write_input(*d, v, out),
                }
            }
            out.push('}');
        }
        (_, v) => out.push_str(&fortis_runtime::records::json_line(v)),
    }
}
