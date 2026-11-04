//! Construction is inline; polling retains the allocating body's effect (X-764).
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args};
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let asynchronous = input.get("async").unwrap().as_bool().unwrap();
    let awaited = input.get("await").unwrap().as_bool().unwrap();
    let mut effects = Effects::default();
    effects.effects.push(("alloc".into(), "proved".into()));
    effects.effects.push(("io".into(), "proved".into()));
    let value = Expr::new(ExprKind::Const(Const::Int(1)), named("Int"), 1);
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(value)))], ..Block::default() };
    let callee = Fb::new("work", "main", named("Int"), false).finish(1, Some(body),
        if asynchronous { vec!["async".into()] } else { vec![] }, effects, None, None);
    let ty = if asynchronous { named_args("Future", vec![named("Int")]) } else { named("Int") };
    let call = Expr::new(ExprKind::Call { callee: Callee::Func(callee.name.clone()), args: vec![] }, ty.clone(), 2);
    let expr = if awaited { Expr::new(ExprKind::Await(Box::new(call)), named("Int"), 2) } else { call };
    let body = Block { stmts: vec![Stmt::new(2, StmtKind::Return(Some(expr)))], ..Block::default() };
    let caller = Fb::new("make", "main", if awaited { named("Int") } else { ty }, false).finish(2, Some(body),
        if awaited { vec!["async".into(), "noalloc".into()] } else { vec!["noalloc".into()] }, Effects::default(), None, None);
    let program = Program { functions: vec![callee, caller], ..Program::default() };
    let records = fortis_validate::validate(&program);
    assert_eq!(records.iter().any(|r| r.check == "C1.effects"), expect.as_bool().unwrap(), "{records:?}");
    assert_eq!(records.iter().any(|r| r.check == "C3.call"), expect.as_bool().unwrap(), "{records:?}");
}
fortis_testkit::case_tests!("validation/future_allocation.json", check; construct, sync_call, poll);
