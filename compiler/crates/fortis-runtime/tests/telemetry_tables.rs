//! The metric registry's exposition (R10, R12; X-908) and the request records (R11; X-909) over the shared case
//! tables interpreter/metrics.py and interpreter/records.py also pass: tests/cases/telemetry/metrics.json and
//! records.json.
use fortis_runtime::metrics::{run, Event};
use fortis_runtime::records::{access_from, job, job_log, request_log};
use fortis_testkit::Json;

fn s(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap().to_string()
}

fn check_metrics(input: &Json, expect: &Json) {
    let events: Vec<Event> = input
        .get("events")
        .and_then(Json::as_arr)
        .unwrap()
        .iter()
        .map(|e| {
            if let Some(schema) = e.get("record").and_then(Json::as_str) {
                let fields = e
                    .get("fields")
                    .and_then(Json::as_arr)
                    .unwrap()
                    .iter()
                    .map(|p| {
                        let p = p.as_arr().unwrap();
                        (
                            p[0].as_str().unwrap().to_string(),
                            p[1].as_str().unwrap().to_string(),
                        )
                    });
                Event::Record {
                    schema: schema.to_string(),
                    fields: fields.collect(),
                }
            } else if let Some(route) = e.get("start").and_then(Json::as_str) {
                Event::Start(route.to_string())
            } else if let Some(f) = e.get("db") {
                Event::Database {
                    operation: s(f, "operation"),
                    collection: s(f, "collection"),
                    duration_ns: f.get("duration_ns").and_then(Json::as_i64).unwrap() as i128,
                }
            } else if let Some(f) = e.get("client") {
                Event::Client {
                    method: s(f, "method"),
                    host: s(f, "host"),
                    status: s(f, "status"),
                    duration_ns: f.get("duration_ns").and_then(Json::as_i64).unwrap() as i128,
                }
            } else if let Some(f) = e.get("connection") {
                use fortis_runtime::pool::Event as Change;
                Event::Connection {
                    host: s(f, "host"),
                    event: match s(f, "event").as_str() {
                        "opened" => Change::Opened,
                        "reused" => Change::Reused,
                        "idled" => Change::Idled,
                        "closed" => Change::Closed,
                        "closed_idle" => Change::ClosedIdle,
                        other => panic!("no connection event {other}"),
                    },
                }
            } else if let Some(f) = e.get("mail") {
                Event::Mail {
                    host: s(f, "host"),
                    outcome: s(f, "outcome"),
                    duration_ns: f.get("duration_ns").and_then(Json::as_i64).unwrap() as i128,
                }
            } else if let Some(enabled) = e.get("tracing").and_then(Json::as_bool) {
                Event::Tracing(enabled)
            } else if let Some(count) = e.get("dropped").and_then(Json::as_i64) {
                Event::Dropped(count as u64)
            } else if let Some(names) = e.get("jobs").and_then(Json::as_arr) {
                Event::Jobs(names.iter().map(|n| n.as_str().unwrap().to_string()).collect())
            } else if let Some(j) = e.get("job") {
                Event::Job {
                    name: s(j, "name"),
                    outcome: s(j, "outcome"),
                    duration_ns: j.get("duration_ns").and_then(Json::as_i64).map(|d| d as i128),
                }
            } else if let Some(g) = e.get("job_gauges") {
                Event::JobGauges {
                    name: s(g, "name"),
                    waiting: g.get("waiting").and_then(Json::as_i64).unwrap(),
                    running: g.get("running").and_then(Json::as_i64).unwrap(),
                }
            } else if let Some(f) = e.get("serving") {
                Event::Serving {
                    ready: f.get("ready").and_then(Json::as_bool).unwrap(),
                    started_ns: f.get("started_ns").and_then(Json::as_i64).unwrap() as i128,
                }
            } else {
                let f = e.get("finish").unwrap();
                Event::Finish {
                    method: s(f, "method"),
                    route: s(f, "route"),
                    status: f.get("status").and_then(Json::as_i64).unwrap() as u16,
                    duration_ns: f.get("duration_ns").and_then(Json::as_i64).unwrap() as i128,
                    failure: f.get("failure").and_then(Json::as_str).map(str::to_string),
                }
            }
        })
        .collect();
    let actual = run(&events);
    assert_eq!(actual, s(expect, "text"));
}

fn check_records(input: &Json, expect: &Json) {
    let fields_of = |input: &Json| -> Vec<(String, String)> {
        match input.get("fields") {
            Some(Json::Obj(m)) => m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect(),
            _ => vec![],
        }
    };
    let (json, text) = if s(input, "record") == "job" {
        // a run's record (Platform 5.5; X-1410)
        let opt = |k: &str| input.get(k).and_then(Json::as_i64);
        job(&s(input, "name"), &s(input, "trigger"), &s(input, "outcome"), input.get("run").and_then(Json::as_str), opt("attempt"),
            opt("duration_ns").map(|d| d as i128), input.get("failure").and_then(Json::as_str), opt("retry_ns").map(|d| d as i128))
    } else if s(input, "record") == "job_log" {
        let fields = fields_of(input);
        let fs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        job_log(&s(input, "level"), &s(input, "message"), &s(input, "function"), &fs, &s(input, "name"), input.get("run").and_then(Json::as_str))
    } else if s(input, "record") == "access" {
        access_from(
            &s(input, "request"),
            &s(input, "method"),
            &s(input, "route"),
            input.get("status").and_then(Json::as_i64).unwrap() as u16,
            input.get("duration_ns").and_then(Json::as_i64).unwrap() as i128,
            input.get("failure").and_then(Json::as_str),
            // a served request's connection, in its sorted places (X-1295; D-1963)
            input.get("connection").map(|c| fortis_runtime::records::Connection {
                client: c.get("client").and_then(Json::as_str).unwrap(),
                secure: c.get("secure") == Some(&Json::Bool(true)),
                timed_out: c.get("timed_out") == Some(&Json::Bool(true)),
            }),
        )
    } else {
        // the table's fields are an object, which the reader keeps sorted; the order a statement names them in only
        // shows in the text line, and these rows name them in sorted order
        let fields: Vec<(String, String)> = match input.get("fields") {
            Some(Json::Obj(m)) => m
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                .collect(),
            _ => vec![],
        };
        let fs: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        request_log(
            &s(input, "level"),
            &s(input, "message"),
            &s(input, "function"),
            &fs,
            &s(input, "request"),
            &s(input, "route"),
        )
    };
    assert_eq!(json, s(expect, "json"));
    assert_eq!(text, s(expect, "text"));
}

mod metrics_table {
    use super::*;
    fortis_testkit::case_tests!("telemetry/metrics.json", check_metrics;
        empty_registry,
        one_counter,
        counter_series_sorted,
        counter_label_names_snake,
        counter_without_fields,
        counters_sorted_by_name,
        label_value_escaped,
        one_request,
        histogram_buckets,
        sum_exact_seconds,
        in_flight_counts,
        in_flight_never_negative,
        failures_by_code,
        requests_sorted,
        everything_in_order,
        an_unknown_method_counts_as_other,
        jobs_absent_without_a_head_listing_them,
        jobs_families_after_the_http_failures,
        jobs_unlisted_name_is_not_counted,
        served_ends_with_its_two_gauges,
        served_not_ready_after_the_dropped_spans
    );
}

mod records_table {
    use super::*;
    fortis_testkit::case_tests!("telemetry/records.json", check_records;
        access_ok,
        access_failed,
        access_whole_seconds,
        access_escaped_id,
        request_log_plain,
        request_log_fields,
        request_log_unicode,
        request_log_escaped,
        access_escaped_control,
        access_served,
        access_served_timed_out,
        job_succeeded,
        job_retrying,
        job_failed,
        job_skipped,
        job_escaped_name,
        job_log_plain,
        job_log_dropped,
        job_log_still_running
    );
}

mod histograms_table {
    use super::*;
    fortis_testkit::case_tests!("telemetry/histograms.json", check_metrics;
        database_boundaries, client_errors_and_escaping, family_order, tracing_zero_and_drops, mail_after_the_clients, mail_after_the_connections,
        connections_by_state_after_the_client_histogram, connections_closed_and_never_negative, connections_before_the_dropped_spans
    );

    #[test]
    fn host_cap_keeps_first_64_and_known_hosts() {
        let r = fortis_runtime::metrics::Registry::new();
        for i in 0..66 {
            r.record_client("GET", &format!("host{i}"), "200", 1);
        }
        r.record_client("GET", "host0", "200", 1);
        let text = r.exposition();
        assert!(text.contains("server_address=\"host0\",status=\"200\"} 2"));
        assert!(text.contains("server_address=\"other\",status=\"200\"} 2"));
        assert!(!text.contains("server_address=\"host64\""));
        assert_eq!(
            text.matches("http_client_request_duration_seconds_count{")
                .count(),
            65
        );
    }

    #[test]
    fn reset_removes_histograms_tracing_and_host_cap() {
        let r = fortis_runtime::metrics::Registry::new();
        r.record_db("select", "orders", 100);
        for i in 0..64 {
            r.record_client("GET", &format!("host{i}"), "error", 100);
        }
        r.set_tracing(true);
        r.spans_dropped(3);
        r.reset();
        assert_eq!(r.exposition(), run(&[]));
        r.record_client("GET", "fresh", "200", 1);
        assert!(r.exposition().contains("server_address=\"fresh\""));
    }

    #[test]
    fn drops_visible_only_while_tracing_enabled() {
        let r = fortis_runtime::metrics::Registry::new();
        r.spans_dropped(3);
        assert!(!r.exposition().contains("telemetry_spans_dropped"));
        r.set_tracing(true);
        assert!(r.exposition().contains("telemetry_spans_dropped_total 3"));
        r.set_tracing(false);
        assert!(!r.exposition().contains("telemetry_spans_dropped"));
    }
}
