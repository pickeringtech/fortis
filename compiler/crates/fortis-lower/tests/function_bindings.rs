//! D-965 (LR 8.4): a `let mut` binding of a plain function given another function later is a function pointer when
//! every function it holds captures nothing. One that captures is not boxed, since a box would allocate where the
//! checker proves `noalloc` (11.3): it holds an inline choice of the functions it is given (X-1255; D-1101), as one
//! given functions of different sources does (D-1873), and so do a `List` and a `Map` filled with them (D-1887). Rust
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

const MADE: &str = "func adder(k: Int) fn(Int) Int {\n  return fn[copy k](x: Int) Int => Int.wrappingAdd(x, k)\n}\n";

#[test]
fn a_binding_given_functions_of_different_sources_holds_a_choice() {
    // D-1873: a named function then a call's result; the results of two functions; an owned parameter then a function
    for body in [
        "func f1() Int {\n  let mut f: fn(Int) Int = inc\n  f = adder(1)\n  return f(1)\n}\n",
        "func named() fn(Int) Int {\n  return move twice\n}\nfunc f2() Int {\n  let mut f = named()\n  f = adder(1)\n  return f(1)\n}\n",
        "func f3(g: owned fn(Int) Int) Int {\n  let mut f = move g\n  f = move inc\n  return f(1)\n}\n",
    ] {
        let rs = lowered(&format!("{NAMED}{MADE}{body}"));
        assert!(rs.contains("let mut f = __Choice") && rs.contains("f = __Choice") && rs.contains("::V1("), "{rs}");
        assert!(!rs.contains("Box<dyn Fn"), "{rs}");
    }
}

#[test]
fn a_binding_given_one_source_twice_keeps_its_type() {
    let rs = lowered(&format!("{MADE}func same() Int {{\n  let mut f = adder(1)\n  f = adder(2)\n  return f(1)\n}}\n"));
    assert!(rs.contains("let mut f = adder(1i64);") && rs.contains("f = adder(2i64);"), "{rs}");
    // a pointer given another named function stays a pointer
    let rs = lowered(&format!("{NAMED}func keep(flag: Bool) Int {{\n  let mut p: fn(Int) Int = inc\n  if flag {{\n    p = move twice\n  }}\n  let mut f = move p\n  if flag {{\n    f = move inc\n  }}\n  return f(1)\n}}\n"));
    assert!(!rs.contains("__Choice"), "{rs}");
}

#[test]
fn a_choice_moved_on_one_path_is_an_option_and_one_in_a_generic_function_names_its_parameter() {
    let rs = lowered(&format!("{NAMED}{MADE}func eat(g: owned fn(Int) Int) Int => g(1)\nfunc path(flag: Bool) Int {{\n  let mut f: fn(Int) Int = inc\n  f = adder(5)\n  if flag {{\n    return eat(move f)\n  }}\n  return f(2)\n}}\n"));
    assert!(rs.contains("let mut f = Some(__Choice") && rs.contains("f = Some(__Choice"), "{rs}");
    let rs = lowered("func seven[T](x: T) Int => 7\nfunc gen[T](x: T, g: owned fn(T) Int) Int {\n  let mut f = move g\n  f = fn(y: T) Int => 8\n  return f(x)\n}\nfunc main() {\n  discard gen(1, fn(x: Int) Int => x)\n}\n");
    assert!(rs.contains("<__ft_54, __F: Fn(&__ft_54) -> i64>"), "{rs}");
}

const FIRST: &str = "func first(fs: List[dynamic fn(Int) Int], x: Int) Int {\n  if 0 < fs.count() {\n    let f = fs[0]\n    return f(x)\n  }\n  return 0\n}\n";

#[test]
fn a_binding_of_a_function_element_is_a_loan_of_it() {
    // D-2102: a `Box<dyn Fn>` has no `Clone`, and neither has a concrete function behind a parameter's `impl Fn`
    let rs = lowered(FIRST);
    assert!(rs.contains("let mut f = rt::collections::element(&fs, 0i64);"), "{rs}");
    let rs = lowered(&FIRST.replace("dynamic ", ""));
    assert!(rs.contains("let mut f = rt::collections::element(&fs, 0i64);"), "{rs}");
}

#[test]
fn a_function_elements_binding_keeps_its_copy_where_one_exists_or_a_loan_would_show() {
    // a list of this function's own closures: the copy outlives a later change of the list
    let rs = lowered("func here(k: Int) Int {\n  let fs: List[fn(Int) Int] = List.of(fn[copy k](n: Int) Int => Int.wrappingAdd(n, k))\n  if 0 < fs.count() {\n    let f = fs[0]\n    return f(1)\n  }\n  return 0\n}\n");
    assert!(rs.contains("rt::collections::index(&fs, 0i64)"), "{rs}");
    // a `fn mut` would need an exclusive loan
    let rs = lowered(&FIRST.replace("dynamic fn(Int) Int", "dynamic fn mut(Int) Int").replace("let f", "let mut f"));
    assert!(rs.contains("rt::collections::index(&fs, 0i64)"), "{rs}");
    // a closure of the program owns a value with a cleanup: the interpreter and the VM destroy it with the binding, so
    // the loan, which would destroy it with the list, is not made and rustc refuses the copy (D-2300)
    let rs = lowered(&format!("{FIRST}class Token {{\n  n: Int\n  cleanup(editable self) {{\n    discard self.n\n  }}\n  func read(self) Int => self.n\n}}\nfunc make() dynamic fn(Int) Int {{\n  let t = Token(n: 1)\n  return fn[move t](x: Int) Int => t.read()\n}}\n"));
    assert!(rs.contains("rt::collections::index(&fs, 0i64)"), "{rs}");
}

#[test]
fn a_list_of_functions_that_capture_nothing_holds_pointers() {
    let rs = lowered(&format!("{NAMED}func fill() Int {{\n  let mut fs: List[fn(Int) Int] = List.default()\n  fs.push(move inc)\n  fs.push(move twice)\n  fs.push(fn(x: Int) Int => x)\n  return fs.count()\n}}\n"));
    assert!(rs.contains("let mut fs: Vec<fn(i64) -> i64> = Vec::new();"), "{rs}");
    assert!(rs.contains("fs.push(inc);") && !rs.contains("__Choice") && !rs.contains("Box<dyn Fn"), "{rs}");
    let rs = lowered(&format!("{NAMED}func fill() Int {{\n  let mut m: Map[String, fn(Int) Int] = Map.default()\n  m.set(\"a\", move inc)\n  m.set(\"b\", move twice)\n  return m.count()\n}}\n"));
    assert!(rs.contains("let mut m: rt::OrderedMap<String, fn(i64) -> i64> = "), "{rs}");
}

#[test]
fn a_list_of_functions_one_of_which_captures_holds_a_choice_behind_one_closure_type() {
    let rs = lowered(&format!("{NAMED}{MADE}func fill(k: Int) Int {{\n  let mut fs: List[fn(Int) Int] = List.of(move inc)\n  fs.push(fn[copy k](x: Int) Int => Int.wrappingMul(x, k))\n  fs.push(adder(k))\n  return fs.count()\n}}\n"));
    assert!(rs.contains("V0(__F0), V1(__F1), V2(__F2) }"), "{rs}");
    assert!(rs.contains("-> impl Fn(i64) -> i64 { move |__a0: i64| -> i64 { match &__c {"), "{rs}");
    assert!(rs.contains("= vec![__element__Choice") && rs.matches("fs.push(__element__Choice").count() == 2, "{rs}");
    assert!(!rs.contains("Box<dyn Fn"), "{rs}");
}

#[test]
fn a_list_of_one_functions_values_or_of_another_functions_list_keeps_its_type() {
    let rs = lowered(&format!("{MADE}func fill(n: Int) Int {{\n  let mut fs: List[fn(Int) Int] = List.default()\n  for i in 0..n {{\n    fs.push(adder(i))\n  }}\n  fs.push(adder(n))\n  return fs.count()\n}}\n"));
    assert!(rs.contains("let mut fs = Vec::new();") && !rs.contains("__Choice"), "{rs}");
    // the elements of a list the caller made have its type, which a choice cannot hold: rustc refuses the push, as before
    let rs = lowered(&format!("{NAMED}func fill(given: owned List[fn(Int) Int]) Int {{\n  let mut fs = move given\n  fs.push(move inc)\n  fs.push(move twice)\n  return fs.count()\n}}\n"));
    assert!(!rs.contains("__Choice") && !rs.contains("Vec<fn("), "{rs}");
}

#[test]
fn a_pointer_binding_moved_on_one_path_is_an_option_of_the_pointer() {
    let rs = lowered(&format!("{NAMED}func call(f: owned fn(Int) Int) Int => f(3)\nfunc path(flag: Bool) Int {{\n  let mut f: fn(Int) Int = inc\n  if flag {{\n    return call(move f)\n  }}\n  f = move twice\n  return f(4)\n}}\n"));
    assert!(rs.contains("let mut f: Option<fn(i64) -> i64> = Some(inc);"), "{rs}");
}
