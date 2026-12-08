//! LR 6.7 (X-1174): native `rt::SortedMap` against the shared operation sequences the interpreter and the VM run.
use fortis_native::SortedMap;
use fortis_testkit::Json;

fn n(j: &Json) -> i64 {
    j.as_i64().unwrap()
}
fn optional(x: Option<i64>) -> Json {
    x.map(Json::Int).unwrap_or(Json::Null)
}

fn check(d: &Json, expect: &Json) {
    let mut map = SortedMap::<i64, i64>::new();
    for p in d.get("initial").unwrap().as_arr().unwrap() {
        let p = p.as_arr().unwrap();
        map.set(n(&p[0]), n(&p[1]));
    }
    let mut results = vec![];
    for op in d.get("ops").unwrap().as_arr().unwrap() {
        let a = op.as_arr().unwrap();
        results.push(match a[0].as_str().unwrap() {
            "get" => optional(map.get(&n(&a[1])).copied()),
            "containsKey" => Json::Bool(map.contains_key(&n(&a[1]))),
            "set" => {
                map.set(n(&a[1]), n(&a[2]));
                Json::Null
            }
            "remove" => optional(map.remove(&n(&a[1]))),
            "count" => Json::Int(map.count()),
            other => panic!("unknown operation {other}"),
        });
    }
    let items = Json::Arr(map.iter().map(|(k, v)| Json::Arr(vec![Json::Int(*k), Json::Int(*v)])).collect());
    assert_eq!(&Json::obj([("results", Json::Arr(results)), ("items", items)]), expect);
}

fortis_testkit::case_tests!("collections/ordered_maps.json", check;
    lr6_7_ordered_empty_key_m2,
    lr6_7_ordered_empty_key_0,
    lr6_7_ordered_empty_key_1,
    lr6_7_ordered_empty_key_5,
    lr6_7_ordered_empty_key_8,
    lr6_7_ordered_empty_inserts_in_key_order,
    lr6_7_ordered_one_key_m2,
    lr6_7_ordered_one_key_0,
    lr6_7_ordered_one_key_1,
    lr6_7_ordered_one_key_5,
    lr6_7_ordered_one_key_8,
    lr6_7_ordered_one_inserts_in_key_order,
    lr6_7_ordered_descending_key_m2,
    lr6_7_ordered_descending_key_0,
    lr6_7_ordered_descending_key_1,
    lr6_7_ordered_descending_key_5,
    lr6_7_ordered_descending_key_8,
    lr6_7_ordered_descending_inserts_in_key_order,
    lr6_7_ordered_shuffled_key_m2,
    lr6_7_ordered_shuffled_key_0,
    lr6_7_ordered_shuffled_key_1,
    lr6_7_ordered_shuffled_key_5,
    lr6_7_ordered_shuffled_key_8,
    lr6_7_ordered_shuffled_inserts_in_key_order,
    lr6_7_ordered_replaced_key_m2,
    lr6_7_ordered_replaced_key_0,
    lr6_7_ordered_replaced_key_1,
    lr6_7_ordered_replaced_key_5,
    lr6_7_ordered_replaced_key_8,
    lr6_7_ordered_replaced_inserts_in_key_order
);
