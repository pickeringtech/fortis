//! Mutation testing (R29; X-852 to X-854): the shared table tests/cases/testing/mutants.json, which
//! tests/python/property_testing/test_mutants.py reads too.
use fortis_diag::Json;
use fortis_vm::mutants as m;

fn s(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap().to_string()
}
fn n(j: &Json, k: &str) -> u64 {
    j.get(k).and_then(Json::as_i64).unwrap() as u64
}

fn check(input: &Json, expect: &Json) {
    match s(input, "kind").as_str() {
        "enumerate" => {
            let got: Vec<Json> = m::enumerate_source(&s(input, "source"), "unit.ft")
                .unwrap()
                .iter()
                .map(|x| {
                    Json::Arr(vec![
                        Json::Int(x.line as i64),
                        Json::Int(x.column as i64),
                        Json::str(x.operator.clone()),
                        Json::str(x.original.clone()),
                        Json::str(x.mutated.clone()),
                        x.hint.clone().map(Json::Str).unwrap_or(Json::Null),
                    ])
                })
                .collect();
            assert_eq!(Json::Arr(got).to_line(), expect.get("mutants").unwrap().to_line());
        }
        "apply" => {
            let src = s(input, "source");
            let mu = &m::enumerate_source(&src, "unit.ft").unwrap()[n(input, "index") as usize];
            assert_eq!(mu.operator, s(expect, "operator"));
            let out = m::apply(&src, mu).unwrap();
            assert_eq!(out, s(expect, "source"));
            assert_eq!(out.matches('\n').count(), src.matches('\n').count(), "the mutant keeps every line where it was");
        }
        "percent" => assert_eq!(m::percent(n(input, "detected"), n(input, "killable")), s(expect, "score")),
        "below" => {
            let min = m::parse_min(&s(input, "value")).unwrap();
            assert_eq!(m::below(Some(min), n(input, "detected"), n(input, "killable")), expect.get("below").unwrap().as_bool().unwrap());
        }
        "min" => assert_eq!(m::parse_min(&s(input, "value")).is_ok(), expect.get("valid").unwrap().as_bool().unwrap()),
        "classify" => {
            let code = input.get("code").and_then(Json::as_i64).map(|c| c as i32);
            assert_eq!(m::classify(code, &s(input, "stdout")), s(expect, "status"));
        }
        "limit" => {
            let got = m::limited((0..n(input, "count") as i64).collect::<Vec<_>>(), Some(n(input, "limit") as usize));
            assert_eq!(Json::Arr(got.into_iter().map(Json::Int).collect()).to_line(), expect.get("indices").unwrap().to_line());
        }
        "text" => {
            let records = input.get("records").unwrap().as_arr().unwrap();
            assert_eq!(m::text(records, input.get("summary").unwrap()), s(expect, "text"));
        }
        "summary" => {
            let statuses: Vec<String> = input.get("statuses").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            let refs: Vec<&str> = statuses.iter().map(String::as_str).collect();
            assert_eq!(m::summary(&refs).to_line(), expect.get("summary").unwrap().to_line());
        }
        "steps" => {
            let taken = m::steps_taken(&s(input, "stderr"));
            assert_eq!((taken, m::mutant_steps(taken)), (n(expect, "taken"), n(expect, "allowance")));
        }
        "deadline" => assert_eq!(m::mutant_millis(n(input, "base_millis") as u64), n(expect, "millis") as u64),
        "refused" => assert_eq!(m::REFUSED.contains(&s(input, "option").as_str()), expect.get("refused").unwrap().as_bool().unwrap()),
        other => panic!("unknown case kind {other}"),
    }
}

fortis_testkit::case_tests!("testing/mutants.json", check;
    every_operator, test_code_is_not_mutated, types_patterns_constants_and_strings, call_statements, boundary_hints,
    lambdas_and_methods, removal_keeps_line_breaks, negation_removed, boundary_applied, hex_constant_applied,
    score_rounds_half_up, score_preview, score_none_killable, score_two_thirds, min_exact_ratio, min_met,
    min_nothing_killable, min_fraction, min_over_100, min_negative, min_not_a_number, min_too_many_places,
    min_leading_point, classify_timeout, classify_survived, classify_stillborn, classify_killed,
    classify_warning_survives, limit_spreads_evenly, limit_above_count, report_text, summary_counts,
    steps_from_the_unmutated_run, steps_last_report_wins, steps_through_native_records, steps_absent,
    deadline_is_a_backstop, deadline_of_an_instant_run,
    refused_update_snapshots, refused_coverage, refused_no_check, accepted_seed);

#[test]
fn options_turn_mutation_on_and_refuse_bad_values() {
    let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let ((on, min, limit), rest) = m::options(&v(&["--mutants-min", "90.5", "pkg", "--seed", "3"])).unwrap();
    assert_eq!((on, min, limit, rest), (true, Some((905, 10)), None, v(&["pkg", "--seed", "3"])));
    assert_eq!(m::options(&v(&["--mutants-limit", "7", "x"])).unwrap().0, (true, None, Some(7)));
    assert!(!m::options(&v(&["x"])).unwrap().0 .0);
    for bad in [&["--mutants-limit", "0"][..], &["--mutants-limit", "-1"], &["--mutants-limit"], &["--mutants-min", "101"], &["--mutants-min"]] {
        assert!(m::options(&v(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn the_operator_table_names_every_operator_once_in_order() {
    let table = Json::parse(include_str!("../../../../reference/mutants.json")).unwrap();
    let mut names: Vec<String> = Vec::new();
    for op in table.get("operators").unwrap().as_arr().unwrap() {
        let name = s(op, "name");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let order: Vec<String> = table.get("operator_order").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    assert_eq!(names, order);
}

#[test]
fn ids_name_file_position_and_operator_and_hints_belong_to_survivors() {
    let mu = &m::enumerate_source("func f(n: Int) Bool {\n  return n > 0\n}\n", "unit.ft").unwrap()[0];
    assert_eq!(mu.id(), "unit.ft:2:12:relational-boundary");
    for status in m::STATUSES {
        let r = m::record(mu, status);
        assert_eq!(r.get("hint") != Some(&Json::Null), status == "survived", "{status}");
    }
}
