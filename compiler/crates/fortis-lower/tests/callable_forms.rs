//! X-1254, X-1256, R6 (stream L): one Rust form for each function type, adapted at generic boundaries; a function
//! lent to a function as `&dyn Fn`; a generic class's callable fields; dynamic conversions at the class's own type
//! arguments; re-failing handler chains of opaque results; a test build's deferred blocks when a case unwinds.
//! Rust text only, no compilation: the conformance programs exec_d1480, exec_d1488, exec_d1100, exec_d1550,
//! exec_d1552 and exec_d1103 build and run them on every backend.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "forms".into(),
        file: "forms.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

#[test]
fn a_generic_functions_callable_result_is_adapted_to_its_instantiation() {
    let rs = lowered("func make[T]() fn(T) Int { return fn(item) => 1 }\nfunc run() Int {\n  let f: fn(Int) Int = make()\n  return f(6)\n}\n");
    assert!(rs.contains("-> impl Fn(&__ft_54) -> i64"), "{rs}");
    assert!(rs.contains("move |__a0_0: i64| -> i64 { __f(&__a0_0) }"), "{rs}");
}

#[test]
fn a_lambda_for_a_generic_optional_callback_takes_the_lent_form() {
    let rs = lowered("func apply[T](callback: fn(T?) Int, value: T) Int => callback(value)\nfunc run() Int => apply(fn(item) => item ?? 0, 6)\n");
    assert!(rs.contains("callback: &impl Fn(Option<&__ft_54>) -> i64"), "{rs}");
    assert!(rs.contains("move |__a0_0: Option<&i64>| -> i64 { __f(__a0_0.copied()) }"), "{rs}");
}

#[test]
fn a_function_lent_to_a_function_is_a_lent_trait_object() {
    let rs = lowered("func apply[T](value: T, callback: fn(fn(T) Int) Int) Int => callback(fn(item) => 1)\nfunc run() Int => apply(6, fn(inner) => inner(5))\n");
    assert!(rs.contains("callback: &impl Fn(&dyn Fn(&__ft_54) -> i64) -> i64"), "{rs}");
    assert!(rs.contains("|inner: &dyn Fn(i64) -> i64|"), "{rs}");
    // the lambda's own form is adapted to the callback's, and the function it is lent the other way
    assert!(rs.contains("move |__a0_0: &dyn Fn(&i64) -> i64| -> i64 { __f(&({ let __f1 = __a0_0; move |__a1_0: i64| -> i64 { __f1(&__a1_0) } })) }"), "{rs}");
    assert!(!rs.contains("impl Fn(&impl"), "{rs}");
}

#[test]
fn a_lent_dynamic_parameter_of_a_function_type_is_a_lent_trait_object() {
    let rs = lowered("interface Box[T] {\n  func code(self) Int\n}\nclass IntBox[T] implements Box[T] {\n  func code(self) Int => 4\n}\nfunc use[T](callback: fn(dynamic Box[T]) Int, value: T) Int => callback(IntBox[T]())\nfunc run() Int => use(fn(item) => item.code(), 7)\n");
    assert!(rs.contains("callback: &impl Fn(&dyn __ft_426f78<__ft_54>) -> i64"), "{rs}");
    // the class over `T` converted to the interface needs its impl's bound
    assert!(rs.contains("fn use_<__ft_54: rt::Show + 'static>"), "{rs}");
    assert!(!rs.contains("&::std::boxed::Box<dyn __ft_426f78"), "{rs}");
}

#[test]
fn a_generic_classs_callable_field_keeps_the_declared_form() {
    let rs = lowered("class Pair[T] {\n  f: fn(T) T\n  seed: T\n}\nclass Wrap {\n  b: Pair[Int]\n}\nclass Measure[T] {\n  size: fn(T) Int\n}\nfunc run() Int {\n  let w = Wrap(b: Pair(f: fn(x: Int) Int => Int.wrappingAdd(x, 4), seed: 5))\n  let wf = alias w.b.f\n  let m = Measure(size: fn(s: String) Int => s.byteCount())\n  let size = alias m.size\n  return Int.wrappingAdd(wf(w.b.seed), size(\"ab\"))\n}\n");
    // the holder names the declaring class's form with `Int` put in, not `Fn(i64) -> i64`
    assert!(rs.contains("pub struct __ft_57726170<__Callable0: Fn(&i64) -> i64>"), "{rs}");
    // made: the lambda's own form adapted to the declared one; read: adapted back
    assert!(rs.contains("move |__a0_0: &i64| -> i64 { __f(*__a0_0) }"), "{rs}");
    assert!(rs.contains("move |__a0_0: i64| -> i64 { __f(&__a0_0) }"), "{rs}");
    // a type parameter only a callable field names is phantom
    assert!(rs.contains("pub struct __ft_4d656173757265<__ft_54, __Callable0: Fn(&__ft_54) -> i64>"), "{rs}");
    assert!(rs.contains("__phantom: std::marker::PhantomData"), "{rs}");
}

#[test]
fn a_dynamic_conversion_takes_the_type_arguments_the_class_implements() {
    let rs = lowered("interface Box[T] {\n  func code(self) Int\n}\nclass Both implements Box[Int] {\n  func code(self) Int => 4\n}\nfunc apply[T](callback: fn(T) Int, value: dynamic Box[T]) Int => value.code()\nfunc run() Int => apply(fn(item) => item, Both())\n");
    assert!(rs.contains("as &dyn __ft_426f78<i64>)"), "{rs}");
}

#[test]
fn a_handler_chain_that_only_fails_again_takes_an_opaque_result_from_its_caller() {
    let rs = lowered("aspect wrap() {\n  before {}\n}\nasync func later() Int => 1\n@wrap\nfunc probe(x: owned Future[Int]) Future[Int] => move x\nasync func run() Int => await probe(later())\n");
    assert!(rs.contains("<__Success>(mut failure: rt::Failure) -> rt::Outcome<__Success>"), "{rs}");
}

#[test]
fn a_call_under_a_registered_deferred_block_runs_it_when_a_test_unwinds() {
    let rs = lowered("func tell(n: Int) Int => n\nfunc work(g: fn(Int) Int) Int {\n  defer {\n    discard tell(2)\n  }\n  return g(3)\n}\n");
    assert!(rs.contains("#[cfg(feature = \"fortis_testing\")] let __guarded = match ::std::panic::catch_unwind("), "{rs}");
    assert!(rs.contains("::std::panic::resume_unwind(__unwinding)"), "{rs}");
    assert!(rs.contains("#[cfg(not(feature = \"fortis_testing\"))] let __guarded = "), "{rs}");
}

#[test]
fn a_call_with_no_deferred_block_is_not_guarded() {
    let rs = lowered("func tell(n: Int) Int => n\nfunc work(g: fn(Int) Int) Int => Int.wrappingAdd(g(3), tell(1))\n");
    assert!(!rs.contains("catch_unwind"), "{rs}");
}

/// D-1815: `place or fail` consumes the outcome the place holds, so an exit does not destroy the place again.
#[test]
fn or_fail_of_an_outcome_place_holding_a_closure_consumes_it() {
    let rs = lowered("error Bad {\n  code: \"probe.bad\"\n}\ntry func mk(ok: Bool) fn(Int) Int {\n  if !ok {\n    fail Bad()\n  }\n  return fn(item) => 2\n}\ntry func run() Int {\n  let r = mk(true)\n  let f = r or fail\n  return f(1)\n}\n");
    assert!(rs.contains("let mut f = r?;"), "{rs}");
    assert!(!rs.contains("drop(r)"), "{rs}");
}

/// X-1256: a call inside a deferred block is not guarded, since a deferred block that ends the case leaves the block's
/// remaining deferred blocks (LR 14.3); the call after them is.
#[test]
fn a_call_inside_a_deferred_block_is_not_guarded() {
    let rs = lowered("func tell(n: Int) Int => n\nfunc work(g: fn() Int) Int {\n  defer {\n    discard tell(7)\n  }\n  defer {\n    discard g()\n  }\n  return 1\n}\n");
    assert!(!rs.contains("catch_unwind"), "{rs}");
}
