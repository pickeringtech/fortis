//! D-965 (LR 8.4): a `let mut` binding of a plain function given another function later is a function pointer when
//! every function it holds captures nothing. One that captures is not boxed, since a box would allocate where the
//! checker proves `noalloc` (11.3): it holds an inline choice of the functions it is given (X-1255; D-1101). Rust
//! text only, no compilation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "bindings".into(),
        file: "bindings.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

const NAMED: &str = "func inc(x: Int) Int => Int.wrappingAdd(x, 1)\nfunc twice(x: Int) Int => Int.wrappingMul(x, 2)\n";

#[test]
fn a_binding_given_named_functions_and_plain_lambdas_is_a_pointer() {
    let rs = lowered(&format!("{NAMED}func pick(flag: Bool) fn(Int) Int {{\n  let mut f = inc\n  if flag {{\n    f = move twice\n  }} else {{\n    f = fn(x: Int) Int => Int.wrappingSub(x, 1)\n  }}\n  return f\n}}\n"));
    assert!(rs.contains("let mut f: fn(i64) -> i64 = inc;"), "{rs}");
    assert!(rs.contains("f = twice;"), "{rs}");
    assert!(!rs.contains("Box<dyn Fn"), "{rs}");
}

#[test]
fn a_binding_given_a_capturing_lambda_is_neither_a_pointer_nor_boxed() {
    let rs = lowered(&format!("{NAMED}noalloc func offset(by: Int) fn(Int) Int {{\n  let mut f = inc\n  f = fn[copy by](x: Int) Int => Int.wrappingAdd(x, by)\n  return f\n}}\n"));
    // an inline choice: one variant per function the binding is given, called through a `match`
    assert!(rs.contains("V0(__F0), V1(__F1) }"), "{rs}");
    assert!(rs.contains("let mut f = __Choice") && rs.contains("::V0(inc);"), "{rs}");
    assert!(rs.contains("f = __Choice") && rs.contains("::V1({"), "{rs}");
    assert!(rs.contains("(__g, __a0)"), "{rs}");
    assert!(!rs.contains("Box<dyn Fn"), "{rs}");
}

#[test]
fn a_chosen_binding_called_where_it_lives_lends_itself_to_the_call() {
    let rs = lowered(&format!("{NAMED}func here(by: Int) Int {{\n  let mut f = inc\n  f = fn[copy by](x: Int) Int => Int.wrappingMul(x, by)\n  return f(3)\n}}\n"));
    assert!(rs.contains("let __c = &f; move |__a0: i64| -> i64 { match __c {"), "{rs}");
    assert!(!rs.contains("Box<dyn Fn"), "{rs}");
}

#[test]
fn a_binding_never_given_another_function_keeps_its_own_type() {
    let rs = lowered(&format!("{NAMED}func keep(n: Int) Int {{\n  let mut f = inc\n  return f(n)\n}}\n"));
    assert!(rs.contains("let mut f = inc;"), "{rs}");
}
