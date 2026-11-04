#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn conformance_entry_uses_the_same_property_runner() {
    let p = fixture::build("class Drink { export size: Int<1..100> }\nproperty \"own\" forall (d: Drink) { expect d.size > 0 }");
    let o = fortis_vm::run_tests(&p, "unit.ft", &Default::default());
    assert_eq!(o.text, "1 passed, 0 failed");
    let case = o.reports[0].iter().find(|(k,_)| k == "case").unwrap();
    assert_eq!(case.1, "100 cases");
}
