use fortis_diag::Json;
use fortis_runtime::testing as p;

#[test]
fn shared_protocol_cases() {
    let rows = Json::parse(include_str!(
        "../../../../tests/cases/testing/protocol.json"
    ))
    .unwrap();
    for row in rows.as_arr().unwrap() {
        let x = row.get("input").unwrap();
        let d = x.get("domain").unwrap();
        let got = match x.get("op").unwrap().as_str().unwrap() {
            "generate" => p::generate(
                d,
                &mut p::Rng(x.get("seed").unwrap().as_i64().unwrap() as u64),
            )
            .unwrap(),
            "shrink" => Json::Arr(p::shrinks(d, x.get("value").unwrap())),
            _ => Json::Bool(p::valid(d, x.get("value").unwrap())),
        };
        assert_eq!(
            &got,
            row.get("expect").unwrap(),
            "{}",
            row.get("name").unwrap().to_line()
        );
    }
}

#[test]
fn splitmix_vector() {
    assert_eq!(p::Rng(0).next(), 0xe220a8397b1dcdaf);
}

#[test]
fn seeded_integer_properties() {
    let d = Json::parse(r#"{"kind":"int","lo":"-1000","hi":"1000"}"#).unwrap();
    for seed in 0..200 {
        let v = p::generate(&d, &mut p::Rng(seed)).unwrap();
        assert!(p::valid(&d, &v));
        for c in p::shrinks(&d, &v) {
            assert!(p::valid(&d, &c));
            assert!(c.as_i64().unwrap().abs() < v.as_i64().unwrap().abs());
        }
    }
}

#[test]
fn retain_failure_site_and_report_budget() {
    let d = Json::parse(r#"{"kind":"int","lo":"0","hi":"100"}"#).unwrap();
    let run = |v: &Json| {
        (
            "fail".to_string(),
            Json::obj([(
                "line",
                Json::Int(if v.as_i64().unwrap() < 10 { 2 } else { 3 }),
            )]),
        )
    };
    let r = p::minimise(&d, &Json::Int(77), 2000, run);
    assert_eq!(r.minimal, Json::Int(10));
    assert!(!r.budget_ended);
    let r = p::minimise(&d, &Json::Int(77), 0, run);
    assert!(r.budget_ended);
}

#[test]
fn property_replay_and_selection() {
    let d = Json::parse(r#"{"kind":"record","fields":[["n",{"kind":"int","lo":"0","hi":"100"}]]}"#)
        .unwrap();
    let o = p::Options {
        seed: Some(42),
        ..Default::default()
    };
    let mut seen = vec![];
    let records = p::property("numbers", &d, &o, |v, _| {
        seen.push(v.clone());
        (
            "pass".into(),
            Json::obj([] as [(&str, Json); 0]),
            Default::default(),
        )
    });
    assert_eq!(seen.len(), 100);
    assert_eq!(records[0].get("case").unwrap().as_str(), Some("100 cases"));
    let single = p::Options {
        case: Some("case 42".into()),
        ..o
    };
    let mut selected = vec![];
    p::property("numbers", &d, &single, |v, _| {
        selected.push(v.clone());
        ("pass".into(), Json::Null, Default::default())
    });
    assert_eq!(selected, vec![seen[41].clone()]);
    let saved = p::saved("numbers", &d, &seen[41]);
    assert_eq!(p::replay_input(&saved, "numbers", &d).unwrap(), &seen[41]);
    assert!(p::replay_input(&saved, "different", &d).is_err());
    assert!(p::replay_input(&Json::Null, "numbers", &d).is_err());
}

#[test]
fn all_mutations_remain_valid() {
    let rows = Json::parse(include_str!(
        "../../../../tests/cases/testing/protocol.json"
    ))
    .unwrap();
    for row in rows.as_arr().unwrap() {
        let d = row.get("input").unwrap().get("domain").unwrap();
        if !p::inhabited(d) {
            continue;
        }
        for seed in 0..20 {
            let mut rng = p::Rng(seed);
            let mut v = p::generate(d, &mut rng).unwrap();
            for _ in 0..30 {
                v = p::mutate(d, &v, &mut rng);
                assert!(p::valid(d, &v), "{}", row.to_line());
            }
        }
    }
}

#[test]
fn generation_obeys_total_size_budget() {
    let d = Json::parse(r#"{"kind":"list","lo":0,"hi":4096,"item":{"kind":"list","lo":0,"hi":4096,"item":{"kind":"bool"}}}"#).unwrap();
    for seed in 0..30 {
        let v = p::generate_bounded(&d, &mut p::Rng(seed), 12).unwrap();
        assert!(p::value_size(&d, &v) <= 12);
        assert!(p::valid(&d, &v));
    }
}

#[test]
fn failure_sites_on_the_same_line_are_distinct() {
    let a = Json::obj([("line", Json::Int(1)), ("column", Json::Int(10))]);
    let b = Json::obj([("line", Json::Int(1)), ("column", Json::Int(30))]);
    assert_ne!(p::failure_key("fail", &a), p::failure_key("fail", &b));
}

#[test]
fn a_different_failure_code_at_the_same_site_is_distinct() {
    let a = Json::obj([("line", Json::Int(20)), ("column", Json::Int(10)), ("actual", Json::str("failure demo.low"))]);
    let b = Json::obj([("line", Json::Int(20)), ("column", Json::Int(10)), ("actual", Json::str("failure demo.high"))]);
    assert_ne!(p::failure_key("fail", &a), p::failure_key("fail", &b));
}

#[test]
fn a_nonmatching_generated_case_has_no_result() {
    let o = p::Options { case: Some("a table row".into()), ..p::Options::default() };
    let d = Json::obj([("kind", Json::str("record")), ("fields", Json::Arr(vec![]))]);
    assert!(p::property("p", &d, &o, |_, _| panic!("unselected body ran")).is_empty());
}

#[test]
fn replay_selection_preserves_resource_limit_codes() {
    assert!(p::selection_reason(Some("E-LIM-005: nesting")).starts_with("E-LIM-005"));
    assert_eq!(p::selection_reason(Some("not valid JSON")), p::selection_reason(None));
}

#[test]
fn large_fixed_collection_constructs_only_requested_candidates() {
    let d = Json::parse(r#"{"kind":"list","lo":4096,"hi":4096,"item":{"kind":"bool"}}"#).unwrap();
    let v = Json::Arr(vec![Json::Bool(true); 4096]);
    let mut visited = 0;
    assert!(!p::for_each_shrink(&d, &v, &mut |_| {visited += 1; false}));
    assert_eq!(visited, 1);
    let r = p::minimise(&d, &v, 1, |_| ("fail".into(), Json::obj([("line", Json::Int(1))])));
    assert_eq!(r.attempts, 1);
    assert!(r.budget_ended);
    assert_eq!(r.minimal.as_arr().unwrap()[0], Json::Bool(false));
    assert!(r.minimal.as_arr().unwrap()[1..].iter().all(|v| *v == Json::Bool(true)));
}

#[test]
fn a_mutants_allowance_bounds_the_run_and_leaves_the_ceilings_at_the_case_limit() {
    // X-870, X-873, X-874: (allowance, the regions' bound, reporting); interpreter/testing.py's Steps reads the same
    let none = u64::MAX;
    assert_eq!(p::steps::read(None, None), (none, none, false));
    assert_eq!(p::steps::read(Some(""), None), (none, none, false));
    assert_eq!(p::steps::read(Some("count"), None), (none, none, true));
    assert_eq!(p::steps::read(Some("25"), None), (25, 25, true));
    assert_eq!(p::steps::read(Some("count"), Some("10002")), (10_002, none, true));
    assert_eq!(p::steps::read(None, Some("30")), (30, none, false));
    assert_eq!(p::steps::read(Some("25"), Some("40")), (40, 25, true));
    assert_eq!(p::steps::read(Some(""), Some("x")), (none, none, false));
}

#[test]
fn shared_step_variable_cases() {
    // the variables are read alike by Rust and Python: ASCII digits only, or `count` (X-870); the same table runs in
    // tests/python/property_testing/test_runner.py
    let rows = Json::parse(include_str!("../../../../tests/cases/testing/step_variables.json")).unwrap();
    let text = |j: Option<&Json>| j.and_then(Json::as_str).map(str::to_string);
    let count = |j: Option<&Json>| j.and_then(Json::as_i64).map_or(u64::MAX, |n| n as u64);
    for row in rows.as_arr().unwrap() {
        let (x, want) = (row.get("input").unwrap(), row.get("expect").unwrap());
        let (steps, allowance) = (text(x.get("steps")), text(x.get("allowance")));
        let expected = (count(want.get("left")), count(want.get("bound")), want.get("reporting") == Some(&Json::Bool(true)));
        assert_eq!(p::steps::read(steps.as_deref(), allowance.as_deref()), expected, "{}", row.get("name").unwrap().to_line());
    }
}
