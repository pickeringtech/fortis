//! X-1074: capture is proved in the source body; its wrapper owns the frame.
use fortis_mir::{build::LibIndex, build_source, *};
use fortis_types::types::void;

fn program(method: bool, requirement: &str, failure: bool) -> Program {
    let target = format!("@observe(Seen)\n@hooks\ntry func visit({}) {{\n capture value = 42\n {}\n}}\n",
        if method { "self" } else { "" }, if failure { "fail Broken()" } else { "return" });
    let source = format!("observation Seen {{ value: Int required: {requirement} }}\nerror Broken {{\n code: \"test.broken\"\n}}\naspect hooks() {{ before {{}} }}\n{}",
        if method { format!("class State {{\n{target}}}\n") } else { target });
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK)
        .spawn(move || build_source(&source, "weave.ft", &LibIndex::default()).unwrap())
        .unwrap().join().unwrap()
}
fn violations(p: &Program) -> Vec<fortis_validate::Violation> {
    fortis_validate::validate(p).into_iter().filter(|v| v.check == "C1.observation").collect()
}

#[test]
fn required_captures_remain_checked_in_the_source_body() {
    for method in [false, true] {
        for (requirement, failure) in [("all", false), ("all", true), ("success", false), ("failure", true)] {
            let mut p = program(method, requirement, failure);
            assert!(violations(&p).is_empty(), "{method} {requirement}: {:?}", violations(&p));
            let body = p.functions.iter_mut().find(|f| f.borrows_observation()).unwrap();
            body.body.as_mut().unwrap().stmts.retain(|s| !matches!(s.kind, StmtKind::Capture { .. }));
            assert!(!violations(&p).is_empty(), "missing {requirement} capture must still be rejected");
        }
    }
}

#[test]
fn the_wrapper_must_delegate_once_with_the_same_schema() {
    for mutation in ["missing", "duplicate", "schema"] {
        let mut p = program(false, "all", false);
        let wrapper = p.functions.iter_mut().find(|f| f.label == "function visit").unwrap();
        match mutation {
            "missing" => wrapper.body.as_mut().unwrap().stmts.clear(),
            "duplicate" => {
                let extra = wrapper.body.as_ref().unwrap().stmts.clone();
                wrapper.body.as_mut().unwrap().stmts.extend(extra);
            }
            _ => wrapper.observe = Some("Other".into()),
        }
        assert!(!violations(&p).is_empty(), "{mutation} delegation must be rejected");
    }
}

#[test]
fn an_unrelated_caller_cannot_borrow_an_observation_frame() {
    let mut p = program(false, "all", false);
    let source = p.functions.iter().find(|f| f.borrows_observation()).unwrap().name.clone();
    let mut rogue = p.functions.iter().find(|f| f.label == "function visit").unwrap().clone();
    rogue.name = "main::function rogue".into();
    rogue.label = "function rogue".into();
    rogue.observe = None;
    rogue.body = Some(Block { stmts: vec![Stmt::new(1, StmtKind::Expr(Expr::new(
        ExprKind::Call { callee: Callee::Func(source), args: vec![] }, void(), 1)))], ..Block::default() });
    p.functions.push(rogue);
    assert!(!violations(&p).is_empty());
}
