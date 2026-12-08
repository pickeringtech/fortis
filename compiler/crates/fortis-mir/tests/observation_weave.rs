#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/observation_weave.rs"]
mod cases;

#[test]
fn weave_retains_one_owner_and_one_borrowing_body() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        let owners: Vec<_> = program.functions.iter().filter(|f| f.observe.is_some() && !f.borrows_observation()).collect();
        assert_eq!(owners.len(), 1, "{name}");
        assert!(!owners[0].label.contains('#'), "{name}");
        let bodies: Vec<_> = program.functions.iter().filter(|f| f.borrows_observation()).collect();
        assert_eq!(bodies.len(), if name.contains("no_aspects") { 0 } else { 1 }, "{name}");
        for body in bodies { assert_eq!(body.observe, owners[0].observe); }
    }
}
