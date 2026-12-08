#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
fn check(input: &Json, expected: &Json) {
    let p = fixture::build(input.get("source").unwrap().as_str().unwrap());
    assert_eq!(fortis_mir::json::de_program(&fortis_mir::json::program(&p)).unwrap(), p);
    let opts = fortis_vm::testing::Options { seed: Some(input.get("seed").unwrap().as_str().unwrap().parse().unwrap()), ..Default::default() };
    let out = fortis_vm::testing::run(&p, "unit.ft", &opts);
    let records: Vec<_> = out.records.iter().filter(|r| r.get("kind").and_then(|j| j.as_str()) == Some("test-result")).collect();
    let wanted = expected.as_arr().unwrap();
    assert_eq!(records.len(), wanted.len(), "{:?}", out.records);
    for (actual, wanted) in records.iter().zip(wanted) {
        assert_eq!(actual.to_line(), wanted.to_line());
    }
    assert!(out.out.is_empty(), "{:?}", out.out);
}
fortis_testkit::case_tests!("testing/capability_runtime.json", check;
    clock, deadline, random, console, console_failure, environment, table, examples, filesystem, fresh_files, files_line_endings, console_lambda, clock_derived, clock_negative, clock_overflow, elapsed_overflow, network
);

#[test]
fn selected_seed_replays() {
    let p = fixture::build("import fortis.host { Random, Console }\ntest \"draw\" (r: Random, c: Console) { c.print(\"${r.below(1000000)}\")\nexpect false }");
    let run = |seed| fortis_vm::testing::run(&p, "unit.ft", &fortis_vm::testing::Options { test: Some("draw".into()), seed: Some(seed), ..Default::default() }).records;
    assert_eq!(run(42), run(42));
    assert_ne!(run(42).last().unwrap().get("printed"), run(43).last().unwrap().get("printed"));
}
