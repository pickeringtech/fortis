//! Expression wrappers must fit within the supported source nesting quota.

#[test]
fn infer_nested_expression_within_source_quota() {
    // Match the CLI's usual stack in release builds. Debug frames need the same
    // larger allowance used by the other checker unit tests.
    let stack = if cfg!(debug_assertions) { 64 << 20 } else { 8 << 20 };
    std::thread::Builder::new().stack_size(stack).spawn(|| {
        for depth in [1, 200, 250] {
            for (signature, value, wanted) in [
                ("value() Int", "1", None),
                ("value() Bool", "1", Some("E-TYP-040")),
                ("value[T](x: owned T) T", "move x", None),
                ("value[T](x: owned T) Int", "move x", Some("E-TYP-040")),
            ] {
                let source = format!("func {signature} {{ return {}{value}{} }}\n", "(".repeat(depth), ")".repeat(depth));
                let parsed = fortis_syntax::parse_module(&source).expect("within the source quota");
                let records = fortis_types::check::check_parsed(&parsed, "nesting.ft");
                let codes: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
                assert_eq!(codes, wanted.into_iter().collect::<Vec<_>>(), "depth {depth}: {records:?}");
            }
        }
    }).expect("spawn checker").join().unwrap_or_else(|e| std::panic::resume_unwind(e));
}
