use fortis_testkit::{forall, Json, Rng};
use fortis_types::{
    intervals as iv,
    literals::assignable,
    types::{named, nt, refined, Type},
};

fn interval(j: &Json) -> iv::Interval {
    let a = j.as_arr().unwrap();
    (
        a[0].as_i64().unwrap() as i128,
        a[1].as_i64().unwrap() as i128,
    )
}
fn typ(j: &Json) -> Type {
    if *j == Json::Null {
        named("Int")
    } else {
        let (lo, hi) = interval(j);
        refined(nt("Int"), Some(lo), Some(hi), "range")
    }
}
fn check(input: &Json, expect: &Json) {
    let op = input.get("op").unwrap().as_str().unwrap();
    let a = input.get("a").unwrap();
    let b = input.get("b").unwrap();
    let actual = if op == "subtype" {
        assignable(&typ(a), &typ(b))
            .0
            .map(Json::Bool)
            .unwrap_or(Json::Null)
    } else {
        let result = if op == "meet" {
            iv::meet(interval(a), interval(b))
        } else {
            iv::arith(op, interval(a), interval(b), 64)
        };
        result
            .map(|(lo, hi)| {
                Json::Arr(vec![
                    Json::Int(lo.try_into().unwrap()),
                    Json::Int(hi.try_into().unwrap()),
                ])
            })
            .unwrap_or(Json::Null)
    };
    assert_eq!(&actual, expect);
}
fn operands(rng: &mut Rng) -> (iv::Interval, iv::Interval) {
    let mut one = || {
        let a = rng.between(-20, 20) as i128;
        let b = rng.between(-20, 20) as i128;
        (a.min(b), a.max(b))
    };
    (one(), one())
}
fn contains_results(op: &str) {
    forall(operands, 200, None, |&(a, b)| {
        let (lo, hi) = iv::arith(op, a, b, 64).unwrap();
        for x in a.0..=a.1 {
            for y in b.0..=b.1 {
                let result = match op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    _ => unreachable!(),
                };
                assert!(
                    lo <= result && result <= hi,
                    "{x} {op} {y} = {result} outside [{lo}, {hi}]"
                );
            }
        }
    });
}
#[test]
fn add_contains_concrete_results() {
    contains_results("+");
}
#[test]
fn subtract_contains_concrete_results() {
    contains_results("-");
}
#[test]
fn multiply_contains_concrete_results() {
    contains_results("*");
}

fortis_testkit::case_tests!("intervals/arithmetic.json", check;
    add_positive,
    add_negative,
    add_cross_zero,
    add_identity,
    subtract_positive,
    subtract_negative,
    subtract_cross_zero,
    subtract_singletons,
    multiply_positive,
    multiply_negative,
    multiply_opposite_signs,
    multiply_cross_zero,
    multiply_zero,
    containment_nested,
    containment_touching,
    containment_disjoint,
    subtype_narrower,
    subtype_equal,
    subtype_wider_unproved,
    subtype_disjoint_unproved,
    subtype_to_base,
    subtype_from_base_unproved
);

/// LR 6.3 (D-1892, X-1282): a write or loan of a place discards its facts and those of a place holding it, but not a
/// collection's length fact when only an element is written; an Array's `i < N` sits under the index. An index may be
/// below several collections at once, one pair each (D-2014).
fn check_invalidation(input: &Json, expect: &Json) {
    let pairs = |j: &Json| -> Vec<(String, Json)> { j.as_arr().unwrap().iter().map(|p| { let p = p.as_arr().unwrap(); (p[0].as_str().unwrap().to_string(), p[1].clone()) }).collect() };
    let mut facts = iv::Facts::default();
    for (k, v) in pairs(input.get("below").unwrap()) {
        facts.add_below(&k, v.as_str().unwrap());
    }
    for (k, v) in pairs(input.get("ints").unwrap()) {
        facts.ints.insert(k, interval(&v));
    }
    facts.invalidate(input.get("invalidate").unwrap().as_str().unwrap());
    let mut below: Vec<(String, String)> = facts.below.iter().flat_map(|(k, v)| v.iter().map(move |c| (k.clone(), c.clone()))).collect();
    below.sort();
    let mut want: Vec<(String, String)> = pairs(expect.get("below").unwrap()).into_iter().map(|(k, v)| (k, v.as_str().unwrap().to_string())).collect();
    want.sort();
    assert_eq!(below, want);
    let ints: Vec<String> = facts.ints.keys().cloned().collect();
    let mut want: Vec<String> = expect.get("ints").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    want.sort();
    assert_eq!(ints, want);
}

#[test]
fn below_key_sits_under_the_place() {
    assert_eq!(iv::below_key("i"), "i.#below");
    assert!(iv::overlaps(&iv::below_key("i"), "i"));
}

#[test]
fn shown_place_writes_index_steps() {
    assert_eq!(iv::shown_place("xss.[0].[1]"), "xss[0][1]");
    assert_eq!(iv::shown_place("h.items"), "h.items");
}

mod invalidation {
    use super::*;
    fortis_testkit::case_tests!("intervals/invalidation.json", check_invalidation;
        element_write_keeps_length_fact,
        nested_element_write_keeps_outer,
        element_replaced_discards_its_own,
        collection_write_discards,
        holder_write_discards,
        field_of_holder_keeps_other,
        index_write_discards,
        array_bound_survives_array_write,
        write_of_one_collection_keeps_the_other,
        index_write_discards_every_collection,
        element_write_keeps_both_collections
    );
}
