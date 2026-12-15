//! The IR validator judges a `copy` of a generic instantiation as the checkers do (6.11; X-1381, D-2556): the
//! declaration's judgement at copyable arguments, then its fields with the instantiation's arguments put in. Before,
//! it read the declaration's flag alone, so it refused every copy of an instantiation, `Box[Int]` included.
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args, Type};

/// `class Box[T] { value: T }`, copyable at copyable arguments unless `at_arguments` says otherwise.
fn boxed(at_arguments: bool) -> TypeDef {
    TypeDef {
        name: "Box".into(),
        module: "main".into(),
        type_params: vec!["T".into()],
        bounds: vec![],
        kind: TypeKind::Class { fields: vec![FieldDef { name: "value".into(), ty: Type::TypeParam("T".into()), exported: true, default: None }] },
        trivial: false,
        copyable: false,
        copyable_at_arguments: at_arguments,
        implements: vec![],
        derives: vec![],
        mixins: vec![],
        lifetimes: vec![],
        cleanup: None,
        methods: vec![],
        iface_args: vec![],
        requires: vec![],
        sigs: vec![],
    }
}

/// The C1.copy violations that say a parameter of type `t` is not copyable.
fn refused(t: Type, types: Vec<TypeDef>) -> bool {
    let mut fb = Fb::new("function f", "main", t.clone(), false);
    let local = fb.add_local("x", t.clone(), false, LocalKind::Param);
    let value = Expr::new(ExprKind::Place(Place::local(local), Use::Copy), t, 1);
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(value)))], ..Block::default() };
    let effects = Effects::default();
    let f = fb.finish(1, Some(body), vec![], effects, None, None);
    let mut p = Program::default();
    p.functions.push(f);
    p.types = types;
    fortis_validate::validate(&p).iter().any(|v| v.check == "C1.copy" && v.message.contains("is not copyable"))
}

fn boxed_at(arg: Type) -> Type {
    named_args("Box", vec![arg])
}

#[test]
fn an_instantiation_at_a_copyable_argument_is_copyable() {
    assert!(!refused(boxed_at(named("Int")), vec![boxed(true)]));
    assert!(!refused(boxed_at(boxed_at(named("Int"))), vec![boxed(true)]));
}

#[test]
fn an_instantiation_at_an_argument_that_is_not_copyable_is_refused() {
    assert!(refused(boxed_at(named("AtomicInt")), vec![boxed(true)]));
    assert!(refused(boxed_at(boxed_at(named("Shared"))), vec![boxed(true)]));
    assert!(refused(boxed_at(named_args("List", vec![named("Mutex")])), vec![boxed(true)]));
}

#[test]
fn a_declaration_not_copyable_at_any_argument_is_refused() {
    assert!(refused(boxed_at(named("Int")), vec![boxed(false)]));
}
