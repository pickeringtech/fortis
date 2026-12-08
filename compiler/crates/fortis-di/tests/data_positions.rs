//! D-1219: copied methods keep each authored line, including blank lines and Unicode.
use fortis_testkit::Json;

fn check(input: &Json, expected: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let elaborated = fortis_di::models::elaborate(source);
    assert!(elaborated.problems.is_empty(), "{:?}", elaborated.problems);
    let origins = elaborated.origins.unwrap();
    let lines = elaborated.text.split('\n').collect::<Vec<_>>();
    assert_eq!(origins.len(), lines.len());
    for record in expected.get("records").unwrap().as_arr().unwrap() {
        let wanted = record.as_arr().unwrap()[1].as_i64().unwrap() as usize;
        let statement = source.lines().nth(wanted - 1).unwrap().trim();
        let matches = lines.iter().enumerate().filter(|(_, line)| line.trim() == statement).collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "{statement}");
        assert_eq!(origins[matches[0].0], wanted, "{statement}");
    }
}

fortis_testkit::case_tests!("data/positions.json", check;
    method_statements,
    multiple_models,
    outside_method
);
