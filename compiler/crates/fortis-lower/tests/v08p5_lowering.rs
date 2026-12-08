//! v0.8 review round 4 (stream P5-runtime): native lowerings out of step with the interpreter and the VM. Each
//! behaviour runs end to end in a corpus program on all three backends (conformance/programs/exec_v08p5_*.ft); these
//! tests pin the rule in the lowering.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lower(name: &str, source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: name.into(), file: format!("{name}.ft"), decl_files: vec![], tests: false };
    fortis_lower::lower(&program, &options).unwrap().main_rs
}

/// 7.9 (D-2055): a `?.` call's fresh receiver is a statement temporary that the match reads through a loan, so the
/// arm's binding is a reference into the temporary's slot, and the statement drops the slot after the consumer.
#[test]
fn an_optional_receiver_is_read_through_its_statement_temporary() {
    let source = "import fortis.host { Console }\n\nenum Slot {\n  A\n  B\n}\n\nclass Tok {\n  n: Int\n  cleanup(editable self) {\n    self.n = 0\n  }\n}\n\nfunc optV(base: Int) VariantMap[Slot, Tok]? => { A: Tok(n: base), B: Tok(n: 2) }\n\nfunc main(console: Console) {\n  console.print(\"v ${optV(1)?.get(B)?.n ?? 0}\")\n}\n";
    let code = lower("orx", source);
    assert!(code.contains(".as_ref().unwrap()"), "the match borrows the temporary's slot: {code}");
    let program = fixture::build(source);
    let main = program.functions.iter().find(|f| f.name.ends_with("main")).unwrap();
    let mir = format!("{:?}", main.body);
    assert!(mir.contains("kind: Discard(Expr {") && mir.contains("kind: Temp { local"), "the receiver fills a statement temporary first: {mir}");
}

/// 6.9 (D-2058): a `VariantMap` literal is the map in every position its checked type reaches, not a record.
#[test]
fn a_variant_map_literal_is_the_map_in_every_position() {
    let code = lower("vmpos", include_str!("../../../../conformance/programs/exec_v08p5_variant_map_positions.ft"));
    assert!(!code.contains("Rec_"), "no record type for a VariantMap literal: {code}");
    for entry in ["vec![(\"A\", 9i64), (\"B\", 10i64)]", "vec![(\"A\", 40i64), (\"B\", 41i64)]", "vec![(\"A\", 31i64), (\"B\", 32i64)]", "vec![(\"A\", 45i64), (\"B\", 46i64)]"] {
        assert!(code.contains(entry), "{entry}: {code}");
    }
}
