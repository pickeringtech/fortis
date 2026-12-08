//! Platform 4.1 (v0.3 R5, R10; X-900, X-901): route templates, binding and conflicts over plain data, from the
//! shared table `tests/cases/http/routes.json` that `tests/python/http_kit/test_routes.py` reads too.
use fortis_testkit::Json;
use fortis_types::http::{bind, conflict, parse_template, Domain, RouteSeg, Segment};

fn opt(j: &Json) -> Option<i128> {
    match j {
        Json::Int(v) => Some(*v as i128),
        _ => None,
    }
}

fn text(j: &Json) -> String {
    j.as_str().unwrap().to_string()
}

fn pairs(j: &Json) -> Vec<(String, String)> {
    j.as_arr().unwrap().iter().map(|p| {
        let p = p.as_arr().unwrap();
        (text(&p[0]), text(&p[1]))
    }).collect()
}

fn domain(j: &Json) -> Domain {
    if let Some(r) = j.get("int") {
        let r = r.as_arr().unwrap();
        Domain::Int(opt(&r[0]), opt(&r[1]))
    } else if j.get("bool").is_some() {
        Domain::Bool
    } else if let Some(vs) = j.get("enum") {
        Domain::Enum(vs.as_arr().unwrap().iter().map(text).collect())
    } else {
        let r = j.get("string").unwrap().as_arr().unwrap();
        Domain::Str(opt(&r[0]), opt(&r[1]))
    }
}

fn route(j: &Json) -> (String, Vec<RouteSeg>) {
    let a = j.as_arr().unwrap();
    let segs = a[1].as_arr().unwrap().iter().map(|s| match s.get("literal") {
        Some(l) => RouteSeg::Literal(text(l)),
        None => RouteSeg::Domain(domain(s.get("domain").unwrap())),
    }).collect();
    (text(&a[0]), segs)
}

fn check(input: &Json, expect: &Json) {
    match input.get("op").unwrap().as_str().unwrap() {
        "template" => {
            let r = parse_template(input.get("path").unwrap().as_str().unwrap());
            if expect.get("problem").is_some() {
                assert!(r.is_err(), "{r:?}");
            } else {
                let got: Vec<(String, String)> = r.unwrap().into_iter().map(|s| match s {
                    Segment::Literal(t) => ("literal".to_string(), t),
                    Segment::Param(p) => ("param".to_string(), p),
                }).collect();
                assert_eq!(got, pairs(expect.get("segments").unwrap()));
            }
        }
        "bind" => {
            let segs = parse_template(input.get("path").unwrap().as_str().unwrap()).unwrap();
            let params: Vec<(String, bool)> = input.get("params").unwrap().as_arr().unwrap().iter().map(|p| {
                let p = p.as_arr().unwrap();
                (text(&p[0]), matches!(p[1], Json::Bool(true)))
            }).collect();
            let (places, problems) = bind(input.get("method").unwrap().as_str().unwrap(), &segs, &params);
            let got: Vec<(String, String)> = places.into_iter().map(|(n, p)| (n, p.to_string())).collect();
            assert_eq!(got, pairs(expect.get("places").unwrap()));
            let got: Vec<(String, String)> = problems.into_iter().map(|(c, p, _)| (c.to_string(), p)).collect();
            assert_eq!(got, pairs(expect.get("problems").unwrap()));
        }
        _ => {
            let (am, asg) = route(input.get("a").unwrap());
            let (bm, bsg) = route(input.get("b").unwrap());
            let want = matches!(expect, Json::Bool(true));
            assert_eq!(conflict((&am, &asg), (&bm, &bsg)), want);
            assert_eq!(conflict((&bm, &bsg), (&am, &asg)), want);
        }
    }
}

fortis_testkit::case_tests!("http/routes.json", check;
    template_root,
    template_literals,
    template_param,
    template_no_slash,
    template_empty_segment,
    template_trailing_slash,
    template_dot,
    template_dot_dot,
    template_percent,
    template_question,
    template_upper_param,
    template_empty_param,
    template_twice,
    bind_get_query,
    bind_post_body,
    bind_delete_query,
    bind_put_body,
    bind_patch_body,
    bind_context_first,
    bind_template_names_context,
    bind_template_names_nothing,
    conflict_same_literals,
    conflict_other_method,
    conflict_other_length,
    conflict_int_and_word,
    conflict_int_and_number,
    conflict_int_and_zero,
    conflict_int_leading_zero,
    conflict_negative_literal,
    conflict_disjoint_ints,
    conflict_touching_ints,
    conflict_string_and_word,
    conflict_short_string_and_word,
    conflict_literals_in_two_normal_forms,
    conflict_literal_counted_in_nfc,
    conflict_literals_other_text,
    conflict_string_and_int,
    conflict_long_string_and_small_int,
    conflict_two_strings,
    conflict_disjoint_strings,
    conflict_bool_and_true,
    conflict_bool_and_int,
    conflict_enum_and_variant,
    conflict_enum_and_word,
    conflict_enums_shared_variant,
    conflict_enum_and_short_string,
    conflict_bool_and_string
);
