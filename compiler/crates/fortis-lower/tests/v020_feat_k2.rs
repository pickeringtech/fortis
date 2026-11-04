//! v0.2 carried runtime defects (D-942, D-948 to D-951, D-959): the shared programs lower to safe Rust, and the
//! lowering destroys what the interpreter destroys, in its order (LR 7.9). The order itself is run end to end by the
//! conformance fixtures `exec_d942`..`exec_d959` on all three backends.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;
use fortis_types::types::{int, named, named_args, Type};

fn lower(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "k2".into(),
        file: "k2.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&program, &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

fn check(input: &Json, _expect: &Json) {
    let main_rs = lower(input.get("source").unwrap().as_str().unwrap());
    assert!(main_rs.contains("#![forbid(unsafe_code)]"));
}

fortis_testkit::case_tests!("runtime/v020_feat_k2.json", check;
    consuming_for_exit_order,
    generic_holder_local_order,
    closure_temporary_capture,
    operand_beside_loan,
    generic_and_dynamic_temporary,
    record_fn_field_inferred_pure
);

fn row(name: &str) -> String {
    let rows = fortis_testkit::read_cases("runtime/v020_feat_k2.json");
    rows.into_iter().find(|r| r.name == name).unwrap().input.get("source").unwrap().as_str().unwrap().to_string()
}

/// The text of one generated function, from its head to the next item.
fn function<'c>(code: &'c str, name: &str) -> &'c str {
    let at = code.find(&format!("fn {name}")).unwrap_or_else(|| panic!("no fn {name} in {code}"));
    let rest = &code[at..];
    &rest[..rest[1..].find("\npub fn ").map_or(rest.len(), |e| e + 1)]
}

fn fn_ty(modifiers: &[&str]) -> Type {
    Type::Fn {
        deferred: Default::default(),
        failures: None,
        params: vec![int()],
        param_modes: vec![],
        ret: Box::new(int()),
        kind: "fn".into(),
        modifiers: modifiers.iter().map(|m| m.to_string()).collect(),
        origin: String::new(),
        dynamic: false,
        identity: String::new(),
        capture_origins: vec![],
    }
}

/// D-948: a `for` that owns items with a cleanup names its iterator, and an exit from its body destroys the current
/// item and then the iterator before the function's locals; a loop over borrowed items stays a Rust `for`.
#[test]
fn an_owning_for_names_its_iterator_and_an_exit_drops_it_first() {
    let code = lower(&row("consuming_for_exit_order"));
    let f = function(&code, "moveReturn");
    assert!(f.contains("::std::iter::IntoIterator::into_iter(") && f.contains("while let Some("), "{f}");
    let ret = &f[f.find("return").unwrap_or(0)..];
    let item = f.find("drop(r").or_else(|| f.find("drop(r_")).unwrap_or_else(|| panic!("{f}"));
    let iter = f.find("drop(__forit").unwrap_or_else(|| panic!("{f}"));
    assert!(item < iter, "the current item goes before the items not yet visited: {f}");
    assert!(!ret.is_empty());
    let generic = function(&code, "generic");
    assert!(generic.contains("drop(__forit"), "{generic}");
}

/// D-949: a generic class's fields are read with its type arguments in place, so `Holder[Resource]` owns a cleanup
/// and is destroyed in its turn; `Holder[T]` may own one, and is destroyed in its turn too.
#[test]
fn a_generic_holder_owns_what_its_arguments_own() {
    let program = fixture::build(&row("generic_holder_local_order"));
    let holder = |a: Type| named_args("Holder", vec![a]);
    let resource = named("Resource");
    assert!(fortis_lower::owns_cleanup(&program, &holder(resource.clone()), &mut vec![]));
    assert!(fortis_lower::owns_cleanup(&program, &holder(holder(resource.clone())), &mut vec![]));
    assert!(fortis_lower::owns_cleanup(&program, &named_args("List", vec![holder(resource.clone())]), &mut vec![]));
    assert!(!fortis_lower::owns_cleanup(&program, &holder(int()), &mut vec![]));
    let t = Type::TypeParam("T".into());
    assert!(!fortis_lower::owns_cleanup(&program, &holder(t.clone()), &mut vec![]));
    assert!(fortis_lower::may_own_cleanup(&program, &holder(t.clone())));
    assert!(fortis_lower::may_own_cleanup(&program, &named_args("List", vec![fn_ty(&[])])));
    assert!(fortis_lower::may_own_cleanup(&program, &named("Box")));
    assert!(!fortis_lower::may_own_cleanup(&program, &holder(int())));
    assert!(!fortis_lower::may_own_cleanup(&program, &named_args("List", vec![int()])));
}

/// D-951: an owned operand beside a computed loan is bound in its turn, so a later operand's exit destroys it first.
#[test]
fn an_operand_beside_a_loan_is_bound() {
    let code = lower(&row("operand_beside_loan"));
    for name in ["loanOperand", "orElse", "tempLoan", "paramLoan", "optLoan"] {
        let f = function(&code, name);
        assert!(f.contains("let __inflight"), "{name}: {f}");
    }
}

/// D-959: a `dynamic` value is destroyed through the runtime, which lets the class behind it announce its drop.
#[test]
fn a_dynamic_value_is_dropped_by_the_runtime() {
    let code = lower(&row("generic_and_dynamic_temporary"));
    assert!(code.contains("rt::trace::drop_dynamic("), "{code}");
}

/// D-942: an effect a lambda's body lets the checker infer does not change its record's Rust type; `try` does.
#[test]
fn an_inferred_pure_field_keeps_the_record_type() {
    let rec = |m: &[&str]| fortis_lower::types::record_name(&[("work".to_string(), fn_ty(m))]);
    assert_eq!(rec(&["try", "pure"]), rec(&["try"]));
    assert_eq!(rec(&["pure", "try"]), rec(&["try"]));
    assert_eq!(rec(&["pure"]), rec(&[]));
    assert_ne!(rec(&["try"]), rec(&[]));
    assert_ne!(rec(&["async"]), rec(&[]));
}
