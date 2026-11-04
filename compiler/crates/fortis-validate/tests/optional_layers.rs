//! Present injection preserves a contained outcome; it must not turn failure into absence (X-800).
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args, optional, Type};

fn injection(result: Type) -> Vec<fortis_validate::Violation> {
    let outcome = named_args("Outcome", vec![named("Int")]);
    let mut fb = Fb::new("function value", "main", result.clone(), false);
    let local = fb.add_local("outcome", outcome.clone(), false, LocalKind::Param);
    let value = Expr::new(ExprKind::Place(Place::local(local), Use::Move), outcome, 1);
    let wrapped = Expr::new(ExprKind::Present(Box::new(value)), result, 1);
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(wrapped)))], ..Block::default() };
    let f = fb.finish(1, Some(body), vec![], Effects::default(), None, None);
    let mut p = Program::default(); p.functions.push(f);
    fortis_validate::validate(&p).into_iter().filter(|v| v.check == "C1.optional").collect()
}
#[test]
fn optional_can_contain_an_outcome() {
    assert!(injection(optional(named_args("Outcome", vec![named("Int")]))).is_empty());
}
#[test]
fn optional_cannot_erase_an_outcome_layer() {
    assert!(!injection(optional(named("Int"))).is_empty());
    assert!(!injection(named("Int")).is_empty());
}
