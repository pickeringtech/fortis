//! A catch binding is initialised afresh on each handler entry (D-54.10).
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args};

fn moved_failure_in_loop(repeat_binding: bool) -> Vec<fortis_validate::Violation> {
    let mut fb = Fb::new("function value", "main", named("Void"), false);
    let local = fb.add_local("failure", named("Failure"), false, LocalKind::Binding);
    let read = || Expr::new(ExprKind::Place(Place::local(local), Use::Move), named("Failure"), 1);
    let mut handler = Block::default();
    handler.stmts.push(Stmt::new(1, StmtKind::Report { value: read(), bind: None }));
    handler.stmts.push(Stmt::new(1, StmtKind::Return(None)));
    let caught = Expr::new(ExprKind::Catch {
        value: Box::new(Expr::new(ExprKind::Const(Const::Int(1)), named_args("Outcome", vec![named("Int")]), 1)),
        bind: local,
        handler,
    }, named("Int"), 1);
    let body = Block { stmts: vec![Stmt::new(1, if repeat_binding { StmtKind::Discard(caught) } else { StmtKind::Report { value: read(), bind: None } })], ..Block::default() };
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Loop { label: None, body })], ..Block::default() };
    let f = fb.finish(1, Some(body), vec![], Effects::default(), None, None);
    let mut p = Program::default(); p.functions.push(f);
    fortis_validate::validate(&p).into_iter().filter(|v| v.check == "C1.move").collect()
}

#[test]
fn handler_failure_is_fresh_each_iteration() { assert!(moved_failure_in_loop(true).is_empty()); }
#[test]
fn enclosing_owner_still_cannot_move_twice() { assert!(!moved_failure_in_loop(false).is_empty()); }
