//! LR 6.1, 6.3, 6.8: nominal types, refinements, optionals and invariant type arguments.
mod u1_support;
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let have = u1_support::typ(input.get("have").unwrap());
    let want = u1_support::typ(input.get("want").unwrap());
    let got = fortis_types::literals::assignable(&have, &want).0.map(Json::Bool).unwrap_or(Json::Null);
    assert_eq!(&got, expect);
}
fortis_testkit::case_tests!("types/rigid.json", check;
    same,
    opt_same,
    tuple_same,
    record_same,
    list_same,
    map_key_same,
    map_value_same,
    fn_result_same,
    other,
    opt_other,
    tuple_other,
    record_other,
    list_other,
    map_key_other,
    map_value_other,
    fn_result_other,
    out,
    opt_out,
    tuple_out,
    record_out,
    list_out,
    map_key_out,
    map_value_out,
    fn_result_out,
    rigid_in,
    opt_in,
    tuple_in,
    record_in,
    list_in,
    map_key_in,
    map_value_in,
    fn_result_in,
    unknown,
    opt_unknown,
    tuple_unknown,
    record_unknown,
    list_unknown,
    map_key_unknown,
    map_value_unknown,
    fn_result_unknown,
    bottom,
    opt_bottom,
    tuple_bottom,
    record_bottom,
    list_bottom,
    map_key_bottom,
    map_value_bottom,
    fn_result_bottom,
    fn_param_same,
    fn_param_other,
    fn_param_out,
    fn_param_in,
    inject,
    inject_wrong
);

fn generated(rng: &mut fortis_testkit::Rng, depth: u8) -> Json {
    let tag = if depth == 0 { rng.between(0, 3) } else { rng.between(0, 9) };
    let text = |s: &str| Json::Str(s.into());
    match tag {
        0 => text("Int"),
        1 => text("Bool"),
        2 => Json::Arr(vec![text("param"), text("T")]),
        3 => Json::Arr(vec![text("param"), text("U")]),
        4 => Json::Arr(vec![text("opt"), generated(rng, depth - 1)]),
        5 => Json::Arr(vec![text("tuple"), generated(rng, depth - 1), generated(rng, depth - 1)]),
        6 => Json::Arr(vec![text("named"), text("List"), generated(rng, depth - 1)]),
        7 => Json::Arr(vec![text("record"), Json::Arr(vec![text("value"), generated(rng, depth - 1)])]),
        _ => Json::Arr(vec![text("fn"), Json::Arr(vec![generated(rng, depth - 1)]), generated(rng, depth - 1),
                            Json::Arr(if tag == 9 { vec![text("async")] } else { vec![] })]),
    }
}

#[test]
fn seeded_python_rust_agreement() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let seed = std::env::var("FORTIS_TEST_SEED").map(|s| s.parse::<u64>().unwrap()).unwrap_or(750);
    let mut rng = fortis_testkit::Rng::new(seed);
    let pairs: Vec<_> = (0..512).map(|_| {
        let a = generated(&mut rng, 3);
        let b = if rng.between(0, 3) == 0 { a.clone() } else { generated(&mut rng, 3) };
        Json::Arr(vec![a, b])
    }).collect();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/python/typing_rules/assignability_probe.py");
    let mut child = Command::new("timeout").args(["20s", "python3", "-I"])
        .arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(Json::Arr(pairs.clone()).to_line().as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "seed={seed}: {}", String::from_utf8_lossy(&output.stderr));
    let verdicts = Json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    assert_eq!(verdicts.as_arr().unwrap().len(), pairs.len());
    for (index, (pair, verdict)) in pairs.iter().zip(verdicts.as_arr().unwrap()).enumerate() {
        let pair = pair.as_arr().unwrap();
        let have = u1_support::typ(&pair[0]);
        let want = u1_support::typ(&pair[1]);
        let result = fortis_types::literals::assignable(&have, &want).0;
        assert!(result.is_some(), "rigid types are decidable: seed={seed} case={index} {pair:?}");
        assert_eq!(result.map(Json::Bool).unwrap_or(Json::Null), *verdict,
                   "seed={seed} case={index} {pair:?}");
        assert_eq!(fortis_types::literals::assignable(&have, &have).0, Some(true),
                   "reflexivity: seed={seed} case={index} {have:?}");
    }
}
