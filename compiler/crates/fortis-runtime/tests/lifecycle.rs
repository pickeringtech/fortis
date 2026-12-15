//! Platform 2.3 (v0.3 R1, R3; X-886, X-899): the host's lifecycle on event rows: admission to the bounded pool, the
//! phase `/ready` reads, the shutdown deadline's report, the 503 problem and the route label.
//! `tests/python/http_kit/test_lifecycle.py` reads the same table. The `label` events match against one route,
//! `GET /orders/{id}` with `id: Int<1..>`.
use fortis_runtime::dispatch::{label, Domain, Kind, Phase, Route, Segment};
use fortis_runtime::lifecycle::*;
use fortis_testkit::Json;

fn text(j: &Json) -> String {
    j.as_str().unwrap().to_string()
}

fn int(j: &Json) -> i64 {
    match j {
        Json::Int(v) => *v,
        _ => panic!("not an integer: {j:?}"),
    }
}

fn routes() -> Vec<Route> {
    vec![Route {
            limits: Default::default(), page: false, upload: false,
        method: "GET".into(),
        template: "/orders/{id}".into(),
        segments: vec![Segment::Literal("orders".into()), Segment::Param("id".into(), Domain::Int(Some(1), None))],
        kind: Kind::Handler,
        params: vec![],
        status: 200,
        responses: vec![],
        failures: vec![],
        auth: false,
        scopes: vec![],
    }]
}

fn phase(p: Phase) -> &'static str {
    match p {
        Phase::Starting => "starting",
        Phase::Serving => "serving",
        Phase::Stopping => "stopping",
    }
}

fn pairs(v: &[(String, String)]) -> Json {
    Json::Arr(v.iter().map(|(a, b)| Json::Arr(vec![Json::str(a), Json::str(b)])).collect())
}

fn check(input: &Json, expect: &Json) {
    let mut l = Lifecycle::new(int(input.get("capacity").unwrap()) as usize);
    let mut results = Vec::new();
    for e in input.get("events").unwrap().as_arr().unwrap() {
        let e = e.as_arr().unwrap();
        let r = match text(&e[0]).as_str() {
            "begin" => {
                l.begin();
                Json::Null
            }
            "admit" => match l.admit(&text(&e[1]), &text(&e[2])) {
                Ok(t) => Json::Int(t as i64),
                Err(code) => Json::str(code),
            },
            "finish" => {
                l.finish(int(&e[1]) as u64);
                Json::Null
            }
            "stop" => Json::Bool(l.stop()),
            "in_flight" => Json::Int(l.in_flight() as i64),
            "exit" => Json::Int(l.exit_code() as i64),
            "workers" => Json::Int(workers(int(&e[1]) as usize) as i64),
            "capacity" => Json::Int(capacity(int(&e[1]) as usize) as i64),
            "max_connections" => Json::Int(max_connections(int(&e[1]) as usize) as i64),
            "unavailable" => {
                let r = unavailable(&text(&e[1]), &text(&e[2]));
                Json::obj([
                    ("status", Json::Int(r.status as i64)),
                    ("headers", pairs(&r.headers)),
                    ("body", Json::str(&r.body)),
                ])
            }
            "still_running" => Json::parse(&still_running(&text(&e[1]), &text(&e[2])).0).unwrap(),
            "label" => Json::str(&label(&routes(), &text(&e[1]), &text(&e[2]))),
            other => panic!("unknown event {other}"),
        };
        results.push(r);
    }
    assert_eq!(Json::Arr(results), *expect.get("results").unwrap());
    assert_eq!(phase(l.phase()), text(expect.get("phase").unwrap()));
    assert_eq!(pairs(&l.unfinished()), *expect.get("unfinished").unwrap());
}

fortis_testkit::case_tests!("http/lifecycle.json", check;
    admits_while_serving_and_finishes_by_ticket,
    past_capacity_a_request_is_overloaded,
    a_stop_ends_intake_once_and_waits_for_the_requests_in_flight,
    at_the_deadline_the_requests_still_running_are_named_in_arrival_order,
    a_request_before_the_port_is_bound_is_refused,
    a_host_stopped_before_it_began_stays_stopping,
    a_repeated_request_id_is_two_requests,
    the_pool_has_at_least_four_workers_and_sixteen_places_each_in_its_queue,
    a_host_holds_twice_its_capacity_in_connections_and_never_fewer_than_256,
    a_request_not_admitted_gets_a_503_problem,
    a_request_still_running_at_the_deadline_is_one_error_record,
    the_label_is_the_matching_template_or_unmatched,
);
