//! v0.8 review round 2 (stream R9): native lowerings the review found refused (E-INT-002) or out of step with the
//! interpreter and the VM. Each test lowers a corpus fixture that runs on all three backends and checks the Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lower(name: &str, source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: name.into(), file: format!("{name}.ft"), decl_files: vec![], tests: false };
    fortis_lower::lower(&program, &options).unwrap().main_rs
}

/// 6.10 (D-1881): `Decimal`'s `compare` and `equals` come from the core interfaces and cannot fail, so their result is
/// not unwrapped as a fallible operation's is (`rt::value(Ordering)` did not compile).
#[test]
fn decimal_compare_and_equals_are_not_fallible() {
    let code = lower("cmp", include_str!("../../../../conformance/programs/exec_v08r9_decimal_compare_direct.ft"));
    assert!(code.contains("__a < __b"), "{code}");
    assert!(!code.contains("rt::value(({ let __a"), "{code}");
    assert!(!code.contains("rt::value((1.5"), "{code}");
}

/// 6.9 (D-1882): a `VariantMap` of functions has one boxed value type, and each entry is boxed to it; a literal where
/// an optional map is expected is the map, present.
#[test]
fn a_variant_map_of_functions_is_boxed() {
    let code = lower("vmf", include_str!("../../../../conformance/programs/exec_v08r9_variant_map_functions.ft"));
    assert!(code.contains("Vec<(&'static str, ::std::boxed::Box<dyn Fn(i64) -> i64>)>"), "{code}");
    assert!(code.contains("(\"Double\", (::std::boxed::Box::new("), "{code}");
    assert!(code.contains("Some(vec![(\"Keep\", 7i64), (\"Flip\", 0i64)])"), "{code}");
}

/// 11.4 (D-1883): an integer literal given to an aspect's optional parameter is present.
#[test]
fn an_optional_aspect_argument_is_present() {
    let code = lower("asp", include_str!("../../../../conformance/programs/exec_v08r9_optional_aspect_argument.ft"));
    assert!(code.contains(": Option<i64> = Some((16i64))"), "{code}");
    assert!(code.contains(": Option<i32> = Some((7i32))"), "{code}");
}

/// 7.9 (D-1884): the `or fail` of a statement temporary lent to a read parameter is the reference to its slot, not a
/// borrow of it, and the failure exit does not drop a local the operand moved.
#[test]
fn an_outcome_temporary_is_lent_once() {
    let code = lower("tmp", include_str!("../../../../conformance/programs/exec_v08r9_outcome_temporary_arguments.ft"));
    assert!(!code.contains("peek(&{ let __err"), "{code}");
    let collect = code.lines().find(|l| l.contains("rt::collections::collect(parts)")).unwrap_or_else(|| panic!("{code}"));
    assert!(!collect.contains("drop(parts)"), "{collect}");
}

/// 5.1, 7.9 (D-1905): a `VariantMap` that owns values with a `cleanup` is dropped explicitly in its turn.
#[test]
fn a_variant_map_of_cleanup_values_is_dropped_in_its_turn() {
    // exec_v08r9_variant_map_drop_order.ft pins the order on every backend; it uses `Deque`, a library class with a
    // body that this unit fixture does not build, so its `VariantMap` locals are restated here
    let source = "import fortis.host { Console }\n\nenum Slot {\n  A\n  B\n}\n\nclass Tok {\n  n: Int\n  out: Shared[Console]\n  cleanup(editable self) { self.out.print(\"d${self.n}\") }\n}\n\nfunc block(out: Shared[Console]) {\n  defer { out.print(\"defer\") }\n  let first = Tok(n: 1, out: out.retain())\n  let table: VariantMap[Slot, Tok] = { A: Tok(n: 2, out: out.retain()), B: Tok(n: 3, out: out.retain()) }\n  let optTable: VariantMap[Slot, Tok]? = { A: Tok(n: 4, out: out.retain()), B: Tok(n: 5, out: out.retain()) }\n  out.print(\"seen ${first.n} ${table.get(A).n} ${optTable?.get(B)?.n ?? 0}\")\n}\n\nfunc main(console: Console) {\n  let out = Shared.create(move console)\n  block(out.retain())\n}\n";
    let code = lower("drop", source);
    assert!(code.contains("drop(table)"), "{code}");
    assert!(code.contains("optTable.take()"), "{code}");
}

/// 7.2, 6.7 (D-1880): `Array.set` and an index place use the checked `Slot` index, never a raw `[i as usize]`.
#[test]
fn array_set_and_index_places_are_checked() {
    let code = lower("idx", include_str!("../../../../conformance/programs/exec_v08k8_index_write_proved.ft"));
    assert!(code.contains("[rt::collections::Slot(0)] = "), "{code}");
    assert!(!code.contains(" as usize] = "), "{code}");
    let set = lower("set", "import fortis.host { Console }\n\nfunc main(console: Console) {\n  let mut a: Array[Int, 2] = Array.filled(0)\n  a.set(1, 7)\n  console.print(\"${a.get(1) ?? -1}\")\n}\n");
    assert!(set.contains("[rt::collections::Slot(__i)] = 7i64"), "{set}");
}
