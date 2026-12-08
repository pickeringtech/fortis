#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn refailing_aspect_chain_declares_its_borrowed_success_lifetime() {
    let source = include_str!("../../../../conformance/programs/exec_r6_borrowed_result.ft");
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "r6".into(), file: "r6.ft".into(), decl_files: vec![], tests: false };
    let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
    let signature = code.lines().find(|line| line.starts_with("pub fn visit_body_handlers")).unwrap();
    assert!(signature.contains("visit_body_handlers<'t>"), "{signature}");
    assert!(signature.contains("rt::Outcome<&'t "), "{signature}");
}

/// 7.9, 12.7 (D-1683): a guard local is dropped in its own turn, before the mutex it locked, so the mutex's value is
/// destroyed in the mutex's turn and not after the block's explicit drops.
#[test]
fn a_mutex_guard_is_dropped_in_its_turn() {
    let source = include_str!("../../../../conformance/programs/exec_v08r8_mutex_guard_order.ft");
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "guard".into(), file: "guard.ft".into(), decl_files: vec![], tests: false };
    let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
    let exit = code.lines().find(|l| l.contains("drop(c);") && l.contains("drop(held);")).unwrap_or_else(|| panic!("{code}"));
    let (guard, mutex) = (exit.find("drop(g);").expect("the guard is dropped"), exit.find("drop(held);").unwrap());
    assert!(exit.find("drop(c);").unwrap() < guard && guard < mutex, "{exit}");
}
