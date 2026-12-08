//! LR 12.7: the enum argument selects Rust's atomic ordering, including omitted defaults.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[test]
fn atomic_orderings_lower_to_typed_rust_operations() {
    let source = "func main() {\nlet a = AtomicInt.create(0)\na.store(1, order: Release)\ndiscard a.load(order: Acquire)\ndiscard a.fetchAdd(1)\ndiscard a.compareExchange(expected: 2, new: 3, order: Release)\n}\n";
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "atomic".into(), file: "atomic.ft".into(), decl_files: vec![], tests: false };
    let rs = fortis_lower::lower(&fixture::build(source), &options).unwrap().main_rs;
    for fragment in [".load_ordered(", ".store_ordered(", ".fetch_add_ordered(", ".compare_exchange(", "Ordering::SeqCst", "Ordering::Acquire", "Ordering::Release"] {
        assert!(rs.contains(fragment), "missing {fragment}: {rs}");
    }
}

#[test]
fn atomic_fields_do_not_derive_runtime_handle_equality() {
    let source = "class Published {\n value: AtomicInt\n ready: AtomicBool\n}\nfunc main() {\nlet state = Published(value: AtomicInt.create(0), ready: AtomicBool.create(false))\nstate.value.store(42)\n}\n";
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "atomic".into(), file: "atomic.ft".into(), decl_files: vec![], tests: false };
    let rs = fortis_lower::lower(&fixture::build(source), &options).unwrap().main_rs;
    assert!(!rs.contains("#[derive(PartialEq)]"), "atomic storage has no PartialEq: {rs}");
}
