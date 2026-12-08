//! D-361 (LR 7.9): a binding of an optional loan that may own its value, decided as the program runs, is held as an
//! `Option<rt::MaybeOwned<T>>`: a loan is lent into it, a value of its own owned, every read lends the optional loan
//! its type says, and its block destroys only a value it owns. Rust text only, no compilation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "held".into(),
        file: "held.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

const TOKEN: &str = "class Token {\n  label: String\n}\n\nfunc make(s: StringView) Token => Token(label: s as String)\n\n";

#[test]
fn an_if_giving_a_loan_or_a_value_of_its_own_is_held() {
    let rs = lowered(&format!("{TOKEN}func pick(xs: List[Token], lend: Bool) Bool {{\n  let d = make(\"d\")\n  let v = if lend {{\n    give xs.get(0)\n  }} else {{\n    give move d\n  }}\n  return v != null\n}}\n"));
    assert!(rs.contains(".map(rt::MaybeOwned::Borrowed)"), "{rs}");
    assert!(rs.contains(".map(rt::MaybeOwned::Owned)"), "{rs}");
    assert!(rs.contains("v.as_deref()"), "{rs}");
    assert!(rs.contains("if let Some(rt::MaybeOwned::Owned(__v)) = v.take()"), "{rs}");
}

#[test]
fn a_let_mut_given_a_value_of_its_own_is_held() {
    let rs = lowered(&format!("{TOKEN}func fresh(xs: List[Token]) Bool {{\n  let mut t = xs.get(0)\n  t = make(\"fresh\")\n  return t != null\n}}\n"));
    assert!(rs.contains("let mut t = (rt::collections::list_get_ref(xs, 0i64)).map(rt::MaybeOwned::Borrowed);"), "{rs}");
    assert!(rs.contains("t = (Some(make(\"fresh\"))).map(rt::MaybeOwned::Owned);"), "{rs}");
}

#[test]
fn a_binding_that_only_lends_stays_an_optional_loan() {
    let rs = lowered(&format!("{TOKEN}func first(xs: List[Token], ys: List[Token]) Bool {{\n  let mut t = xs.get(0)\n  t = ys.get(0)\n  return t != null\n}}\n"));
    assert!(!rs.contains("MaybeOwned"), "{rs}");
}
