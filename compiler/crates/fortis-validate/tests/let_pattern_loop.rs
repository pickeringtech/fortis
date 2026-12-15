//! A `let` pattern's bindings are initialised afresh on each loop iteration, as a plain `let`'s local is (D-2581):
//! `for entry in move m { let (key, value) = move entry; consume(move value) }` moves a new `value` each time.
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args, Type};

fn moved_pattern_binding_in_loop(rebind: bool) -> Vec<fortis_validate::Violation> {
    let mut fb = Fb::new("function main", "main", named("Void"), false);
    let pair_ty = Type::Tuple(vec![named("Int"), named_args("Outcome", vec![named("Int")])]);
    let pair = fb.add_local("pair", pair_ty.clone(), false, LocalKind::Binding);
    let key = fb.add_local("key", named("Int"), false, LocalKind::Binding);
    let value = fb.add_local("value", named_args("Outcome", vec![named("Int")]), false, LocalKind::Binding);
    let take = || Expr::new(ExprKind::Place(Place::local(value), Use::Move), named_args("Outcome", vec![named("Int")]), 2);
    let mut body = Block::default();
    if rebind {
        let init = Expr::new(ExprKind::Place(Place::local(pair), Use::Move), pair_ty.clone(), 1);
        body.stmts.push(Stmt::new(1, StmtKind::LetPattern { pattern: Pattern::Tuple(vec![Pattern::Bind(key), Pattern::Bind(value)]), init }));
    }
    body.stmts.push(Stmt::new(2, StmtKind::Discard(take())));
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Loop { label: None, body })], ..Block::default() };
    let f = fb.finish(1, Some(body), vec![], Effects::default(), None, None);
    let mut p = Program::default();
    p.functions.push(f);
    fortis_validate::validate(&p).into_iter().filter(|v| v.check == "C1.move" && v.message.contains("`value`")).collect()
}

#[test]
fn pattern_binding_is_fresh_each_iteration() {
    assert!(moved_pattern_binding_in_loop(true).is_empty());
}

#[test]
fn a_binding_no_pattern_renews_still_cannot_move_twice() {
    assert!(!moved_pattern_binding_in_loop(false).is_empty());
}
