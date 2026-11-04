use fortis_view::{parse, failure_sets};
#[test]
fn inferred_and_open_sets_are_visible() {
    let text = "error A { code: \"unit.a\"\n}\ntry func one() Int { fail A() }\ntry func empty() Int => 1\ntry func open(f: owned Failure) Int { fail move f }\ninterface Reader { try func read(self) Int fails A }";
    let src = parse(text).unwrap();
    let sets = failure_sets(text, &src, "unit.ft", None);
    assert_eq!(sets["function one"].identities, ["A@<single>/main".into()].into_iter().collect());
    assert!(!sets["function one"].open);
    assert!(sets["function empty"].identities.is_empty());
    assert!(!sets["function empty"].open);
    assert!(sets["function open"].open);
    assert_eq!(sets["method Reader.read"], sets["function one"]);
}
#[test]
fn invalid_source_never_presents_a_closed_proof() {
    let text = "try func bad() Int { fail 1 }";
    let src = parse(text).unwrap();
    assert!(failure_sets(text, &src, "unit.ft", None)["function bad"].open);
}
#[test]
fn formatter_keeps_signature_clauses() {
    let text = "error A {code:\"unit.a\"\n}\ntry func one() Int fails A{fail A()}\n";
    let formatted = fortis_fmt::format(text).unwrap();
    assert!(formatted.contains("Int fails A {"), "{formatted}");
    assert_eq!(fortis_fmt::format(&formatted).unwrap(), formatted);
}

#[test]
fn core_library_sets_do_not_widen_unrelated_total_functions() {
    let path = fortis_names::library::repo_root().join("library/fortis/prelude.ft");
    let text = std::fs::read_to_string(&path).unwrap();
    let src = parse(&text).unwrap();
    let sets = failure_sets(&text, &src, path.to_str().unwrap(), None);
    assert!(!sets["method Int.wrappingAdd"].open);
    assert!(sets["method Int.add"].open);
}
