//! A `copy` of a fixed collection inside an optional, a tuple or a class owns no heap storage, so the IR validator does
//! not require `alloc` for it, as both checkers' `copy_allocates` judge (6.11, C.3; X-1183, D-1666); a part that owns
//! heap storage, a String field or element, still does.
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args, optional, Type};

fn fixed(element: &str) -> Type {
    named_args("FixedList", vec![named(element), named("#4")])
}

fn class(name: &str, fields: Vec<(&str, Type)>) -> TypeDef {
    TypeDef {
        name: name.into(),
        module: "main".into(),
        type_params: vec![],
        bounds: vec![],
        kind: TypeKind::Class { fields: fields.into_iter().map(|(n, ty)| FieldDef { name: n.into(), ty, exported: false, default: None }).collect() },
        trivial: false,
        copyable: true,
        copyable_at_arguments: true,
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

/// The C1.copy violations of a function that copies a parameter of type `t` and claims no `alloc`.
fn copy_violations(t: Type, types: Vec<TypeDef>) -> Vec<fortis_validate::Violation> {
    let mut fb = Fb::new("function f", "main", t.clone(), false);
    let local = fb.add_local("x", t.clone(), false, LocalKind::Param);
    let value = Expr::new(ExprKind::Place(Place::local(local), Use::Copy), t, 1);
    let body = Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(value)))], ..Block::default() };
    let f = fb.finish(1, Some(body), vec![], Effects::default(), None, None);
    let mut p = Program::default();
    p.functions.push(f);
    p.types = types;
    fortis_validate::validate(&p).into_iter().filter(|v| v.check == "C1.copy").collect()
}

#[test]
fn wrapped_fixed_list_copies_inline() {
    assert!(copy_violations(fixed("Int"), vec![]).is_empty());
    assert!(copy_violations(optional(fixed("Int")), vec![]).is_empty());
    assert!(copy_violations(Type::Tuple(vec![fixed("Int"), named("Int")]), vec![]).is_empty());
    assert!(copy_violations(named("Buf"), vec![class("Buf", vec![("xs", fixed("Int"))])]).is_empty());
}

#[test]
fn a_heap_part_still_allocates() {
    assert!(!copy_violations(optional(named("String")), vec![]).is_empty());
    assert!(!copy_violations(Type::Tuple(vec![fixed("Int"), named("String")]), vec![]).is_empty());
    assert!(!copy_violations(named("Named"), vec![class("Named", vec![("xs", fixed("Int")), ("name", named("String"))])]).is_empty());
}

#[test]
fn a_recursive_class_allocates() {
    assert!(!copy_violations(named("Node"), vec![class("Node", vec![("next", optional(named("Node")))])]).is_empty());
}
