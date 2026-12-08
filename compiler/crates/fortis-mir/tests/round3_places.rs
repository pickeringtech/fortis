//! v0.7 review round 3, stream K4: a tuple's element marked as a place is its tuple field (D-1593), and `copy` of a
//! local holding a loan is the owned value it lends (D-1842).
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::model::*;

fn returned(p: &Program, label: &str, at: usize) -> Expr {
    let f = p.functions.iter().find(|f| f.label == label).unwrap();
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[at].kind else { panic!("return") };
    e.clone()
}

#[test]
fn a_marked_tuple_element_is_its_field() {
    for (source, index) in [
        ("func value(t: (String, Int)) String { return copy t[0] }", 0),
        ("func value(t: (Int, String)) String { return copy t[1] }", 1),
    ] {
        let e = returned(&fixture::build(source), "function value", 0);
        let ExprKind::Place(place, Use::Copy) = &e.kind else { panic!("{:?}", e.kind) };
        assert_eq!(place.proj, vec![Proj::Tuple(index)], "{source}");
    }
}

#[test]
fn a_marked_list_element_stays_an_index() {
    let e = returned(&fixture::build("func value(xs: Array[String, 2]) String { return copy xs[1] }"), "function value", 0);
    let ExprKind::Place(place, Use::Copy) = &e.kind else { panic!("{:?}", e.kind) };
    assert_eq!(place.proj, vec![Proj::Index(1)]);
}

#[test]
fn a_copy_of_a_bound_loan_is_owned() {
    let source = "class Word {\n  s: String\n  func lent(self) alias Word from self => alias self\n}\nfunc value(w: Word) Word {\n  let v = w.lent()\n  return copy v\n}";
    let e = returned(&fixture::build(source), "function value", 1);
    assert!(matches!(e.kind, ExprKind::Place(_, Use::Copy)), "{:?}", e.kind);
    assert!(!e.ty.is_loan(), "{:?}", e.ty);
}
