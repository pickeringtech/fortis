//! D-2387: both checkers took twice as long for each level of lambdas nested in one another, and of calls nested in
//! the arguments of a function that is not declared. The work is counted, not timed: the expressions and the lambda
//! bodies typed in one check, capture probes included, grow with the square of the depth, and a depth of 25 checks
//! with the verdict of a shallow one. checker/typer.py has the same rows (tests/python/typing_rules/test_nested_lambdas.py).

fn shapes(n: usize) -> Vec<(&'static str, String, &'static [&'static str])> {
    let params: String = (0..n).map(|i| format!("fn(a{i}: Int) => ")).collect();
    vec![
        ("lambdas", format!("func main() {{\n  let x = {}1\n}}\n", "fn() => ".repeat(n)), &[]),
        ("callbacks", format!("func each(f: fn() Void) {{ f() }}\nfunc main() {{\n{}  let y = 1\n{}}}\n",
            "  each(fn() {\n".repeat(n), "  })\n".repeat(n)), &[]),
        ("undeclared calls", format!("func main() {{\n  let x = {}1{}\n}}\n", "g(".repeat(n), ")".repeat(n)), &["E-NAM-001"]),
        ("undeclared calls of lambdas", format!("func main() {{\n  let x = {}1{}\n}}\n", "g(fn() => ".repeat(n), ")".repeat(n)), &["E-NAM-001"]),
        ("generic calls", format!("func apply[T](x: T, f: fn(T) T) T {{\n  return f(x)\n}}\nfunc main() {{\n  let r = {}1{}\n}}\n",
            "apply(1, fn(x) => ".repeat(n), ")".repeat(n)), &[]),
        ("lambdas with parameters", format!("func main() {{\n  let x = {params}1\n}}\n"), &[]),
    ]
}

#[test]
fn nested_lambdas_and_unresolved_calls_check_in_work_square_in_their_depth() {
    // on the stack the toolchain's commands check on, whose thread keeps the counts
    std::thread::Builder::new().stack_size(fortis_types::CHECK_STACK).spawn(counted).expect("spawn checker").join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e));
}

fn counted() {
    // depths in rising order, so the doubling fails at a small one, before a deep one could take hours
    for n in [4usize, 6, 8, 12, 25] {
        for (shape, source, codes) in shapes(n) {
            let parsed = fortis_syntax::parse_module(&source).unwrap();
            let (expressions, bodies) = fortis_types::typer::expr::typing_counts();
            let records = fortis_types::check::check_parsed_with(&parsed, "nest.ft", |_| ()).0;
            let (after_expressions, after_bodies) = fortis_types::typer::expr::typing_counts();
            let (expressions, bodies) = (after_expressions - expressions, after_bodies - bodies);
            let mut got: Vec<&str> = records.iter().map(|r| r.code.as_str()).collect();
            got.sort();
            got.dedup();
            assert_eq!(got, codes.to_vec(), "{shape} at depth {n}: {records:?}");
            assert!(bodies <= 2 * n * (n + 3), "{shape} at depth {n}: {bodies} lambda bodies typed");
            assert!(expressions <= 100 * n * n + 1000, "{shape} at depth {n}: {expressions} expressions typed");
        }
    }
}
