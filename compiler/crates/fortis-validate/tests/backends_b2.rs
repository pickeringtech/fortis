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

/// D-1325: `let v = f() catch e { move tx…; <leave or not> }` then `move tx`: a handler that leaves moves nothing on
/// the path that goes on, and one that falls through joins it.
fn moved_in_handler(handler_leaves: bool) -> Vec<fortis_validate::Violation> {
    let mut fb = Fb::new("function work", "main", named("Int"), false);
    let tx = fb.add_local("tx", named("Text"), false, LocalKind::Binding);
    let failure = fb.add_local("e", named("Failure"), false, LocalKind::Binding);
    let take = || Expr::new(ExprKind::Place(Place::local(tx), Use::Move), named("Text"), 1);
    let mut handler = Block::default();
    handler.stmts.push(Stmt::new(1, StmtKind::Report { value: Expr::new(ExprKind::Place(Place::local(failure), Use::Move), named("Failure"), 1), bind: None }));
    handler.stmts.push(Stmt::new(1, StmtKind::Discard(take())));
    if handler_leaves {
        handler.stmts.push(Stmt::new(1, StmtKind::Return(Some(Expr::new(ExprKind::Const(Const::Int(0)), named("Int"), 1)))));
    }
    let caught = Expr::new(ExprKind::Catch {
        value: Box::new(Expr::new(ExprKind::Const(Const::Int(1)), named_args("Outcome", vec![named("Int")]), 1)),
        bind: failure,
        handler,
    }, named("Int"), 1);
    let body = Block {
        stmts: vec![
            Stmt::new(1, StmtKind::Discard(caught)),
            Stmt::new(2, StmtKind::Discard(take())),
            Stmt::new(3, StmtKind::Return(Some(Expr::new(ExprKind::Const(Const::Int(1)), named("Int"), 3)))),
        ],
        ..Block::default()
    };
    let f = fb.finish(1, Some(body), vec![], Effects::default(), None, None);
    let mut p = Program::default(); p.functions.push(f);
    fortis_validate::validate(&p).into_iter().filter(|v| v.check == "C1.move").collect()
}

#[test]
fn a_handler_that_returns_does_not_move_on_the_continuing_path() { assert!(moved_in_handler(true).is_empty()); }
#[test]
fn a_handler_that_falls_through_still_moves_on_the_continuing_path() { assert!(!moved_in_handler(false).is_empty()); }
