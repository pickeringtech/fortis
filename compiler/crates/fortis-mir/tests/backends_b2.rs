//! Flow facts on marked places must reach every backend (D-55.6, D-55.16).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::model::*;

#[test]
fn copy_of_narrowed_optional_has_present_type() {
    let p = fixture::build("func value(s: String?) String { if s != null { return copy s }\n return \"none\" }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::If { then, .. } = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("if") };
    let StmtKind::Return(Some(e)) = &then.stmts[0].kind else { panic!("return") };
    assert_eq!(e.ty.show(), "String");
}

#[test]
fn move_into_field_keeps_optional_narrowing() {
    let p = fixture::build("class Item { n: Int }\nclass Box { item: Item }\nfunc value(x: owned Item?) { if x != null { let b = Box(item: move x) } }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::If { then, .. } = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("if") };
    let StmtKind::Let { init, .. } = &then.stmts[0].kind else { panic!("let") };
    let ExprKind::Construct { fields, .. } = &init.kind else { panic!("construct") };
    assert_eq!(fields[0].1.ty.show(), "Item");
}

#[test]
fn present_injection_converts_the_dynamic_payload() {
    let p = fixture::build("interface Named { func n(self) Int }\nclass Item implements Named { export func n(self) Int => 1 }\nfunc read(x: dynamic Named?) {}\nfunc value() { let x = Item()\n read(x) }");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let StmtKind::Expr(e) = &f.body.as_ref().unwrap().stmts[1].kind else { panic!("call") };
    let ExprKind::Call { args, .. } = &e.kind else { panic!("call") };
    let ExprKind::Present(payload) = &args[0].value.kind else { panic!("present") };
    assert!(matches!(payload.kind, ExprKind::ToDynamic { .. }));
}
