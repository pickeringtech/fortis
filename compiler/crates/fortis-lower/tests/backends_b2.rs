//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));


}

fortis_testkit::case_tests!("runtime/backends_b2.json", check;
    nested_true_true,
    nested_false_true,
    nested_true_false,
    nested_false_false,
    expression,
    explicit,
    lambda,
    generic,
    match_layers,
    nested_read_temporary
);

fn lowered_value(source: &str) -> String {
    let mut p = fixture::build(source);
    p.entry = Some(p.functions.iter().find(|f| f.label == "function value").unwrap().name.clone());
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "b2".into(), file: "b2.ft".into(), decl_files: vec![], tests: true };
    fortis_lower::lower(&p, &options).unwrap().main_rs
}

#[test]
fn narrowed_owned_optional_moves_its_payload() {
    let text = lowered_value("class Item { n: Int }\nclass Box { item: Item }\nfunc value(x: owned Item?) { if x != null { let b = Box(item: move x) } }");
    assert!(text.contains("x.unwrap()"), "{text}");
}

#[test]
fn narrowed_shared_projection_reads_after_unwrapping() {
    let text = lowered_value("class Item { export n: Int }\nfunc value(x: Shared[Item]?) Int { if x != null { return x.n }\n return 0 }");
    assert!(text.contains(".unwrap().read().n"), "{text}");
}

#[test]
fn expectation_compares_normalised_optional_operands() {
    let text = lowered_value("func first(x: List[String]) String? { let v = x.get(0)\n return copy v }\nfunc value() {}\ntest \"optional\" { expect first(List.of(\"a\")) == \"a\" }");
    // MIR now injects the literal before assertion emission, so both evidence
    // operands are optional. Compare the captured values, preserving grouping.
    assert!(text.contains("*(*__ea) == *(*__eb)"), "{text}");
}

#[test]
fn optional_dynamic_parameter_lends_the_trait_object() {
    let text = lowered_value("interface Named { func n(self) Int }\nclass Item implements Named { export func n(self) Int => 1 }\nfunc read(x: dynamic Named?) Int { if x == null { return 0 }\n return x.n() }\nfunc value() Int { let x = Item()\n return read(x) }");
    assert!(text.contains("Option<&dyn "), "{text}");
    assert!(!text.contains("Box::new"), "present injection into a read parameter must not allocate: {text}");
}

#[test]
fn fallback_temporary_stays_in_its_traced_statement_slot() {
    let text = lowered_value("class Token { n: Int\n cleanup(editable self) { log.info(\"drop\") } }\nfunc make() Token => Token(n: 1)\nfunc value(xs: List[Token]) { log.info(\"${(xs.get(0) ?? make()).n}\") }");
    assert!(text.contains("None => rt::MaybeOwned::Borrowed("), "{text}");
}
