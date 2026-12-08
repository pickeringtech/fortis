//! Expression wrappers must fit within the supported source nesting quota.

#[test]
fn infer_nested_expression_within_source_quota() {
    // The stack the toolchain's commands run on (D-2192: 8 MiB, a Linux main thread's, was too small for
    // this on Linux ARM64); debug frames get the same allowance the other checker unit tests use.
    let stack = fortis_types::CHECK_STACK;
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
