//! B1: calls retain their resolved value and owner arguments through MIR serialisation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::{json, model::*};

#[test]
fn associated_owner_arguments_survive_round_trip() {
    let program = fixture::build("class Box[T] { export func answer() Int => 7 }\nfunc value() Int => Box[Int].answer()");
    let f = program.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("return") };
    assert_eq!(e.owner_args.len(), 1);
    assert_eq!(e.owner_args[0].show(), "Int");
    assert_eq!(json::de_expr(&json::expr(e)).unwrap(), *e);
}

#[test]
fn record_field_dispatch_passes_only_the_callable_arguments() {
    let program = fixture::build("func value() Int { let h = { f: fn(x: Int) Int => x }\n return h.f(3) }");
    let f = program.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[1].kind else { panic!("return") };
    let ExprKind::Call { callee: Callee::Value(v), args } = &e.kind else { panic!("value call: {e:?}") };
    assert_eq!(args.len(), 1);
    assert!(matches!(&v.kind, ExprKind::Place(p, _) if p.proj == vec![Proj::Field("f".into())]));
}
