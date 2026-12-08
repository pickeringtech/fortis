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

/// D-1555: a generic function used as a value is wrapped with the function's own summary, and the wrapper is `pure`
/// only when that summary is.
#[test]
fn a_generic_function_value_wrapper_carries_the_functions_summary() {
    let program = fixture::build("import fortis.host { Clock }\nasync func wait[T](v: owned T, clock: Clock) T {\n  await clock.sleep(1ms)\n  return move v\n}\nfunc same[T](v: T) Int => 1\nasync func value(clock: Clock) Int {\n  let f: async fn(owned Int, Clock) Int = wait\n  return await f(3, clock)\n}\nfunc other() Int {\n  let g: fn(Int) Int = same\n  return g(2)\n}");
    let wrapper = |name: &str| program.functions.iter().find(|f| f.label.starts_with(&format!("intrinsic {name}.{name}@"))).unwrap_or_else(|| panic!("no wrapper of {name}"));
    let waits = wrapper("wait");
    assert!(!waits.has("pure"), "{:?}", waits.modifiers);
    assert!(waits.effects.has("suspend") || waits.effects.has("io"), "{:?}", waits.effects);
    assert!(wrapper("same").has("pure"));
}
