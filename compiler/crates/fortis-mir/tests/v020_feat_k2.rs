//! D-950, D-959: a value made in a statement whose type does not say whether it owns a cleanup is held as one of the
//! statement's temporaries, and the backend destroys it by what it is at run time (LR 7.9).
use fortis_mir::build::may_own_opaque;
use fortis_types::types::{int, named, named_args, optional, Type};

fn fn_ty() -> Type {
    Type::Fn {
        deferred: Default::default(),
        failures: None,
        params: vec![],
        param_modes: vec![],
        ret: Box::new(int()),
        kind: "fn".into(),
        modifiers: vec![],
        origin: String::new(),
        dynamic: false,
        identity: String::new(),
        capture_origins: vec![],
    }
}

#[test]
fn opaque_types_may_own_a_cleanup() {
    let t = Type::TypeParam("T".into());
    let iface = match named("Getter") {
        Type::Named(n) => Type::Dynamic(n),
        _ => unreachable!(),
    };
    for ty in [
        t.clone(),
        iface.clone(),
        fn_ty(),
        optional(t.clone()),
        Type::Tuple(vec![int(), iface]),
        Type::Record(vec![("f".into(), fn_ty())]),
        named_args("List", vec![t.clone()]),
        named_args("Holder", vec![optional(t.clone())]),
    ] {
        assert!(may_own_opaque(&ty), "{ty:?}");
    }
}

#[test]
fn concrete_loans_and_consumed_handles_do_not() {
    let t = Type::TypeParam("T".into());
    for ty in [
        int(),
        named("Resource"),
        named_args("List", vec![int()]),
        Type::Loan { inner: Box::new(t.clone()), mode: "alias".into(), origin: "x".into() },
        named_args("Future", vec![t.clone()]),
        named_args("Task", vec![t.clone()]),
        named_args("Weak", vec![t]),
    ] {
        assert!(!may_own_opaque(&ty), "{ty:?}");
    }
}

/// D-950: a closure a call returns, called at once, is held by its statement, so the VM destroys it and what it
/// captured at the statement's end.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

#[test]
fn a_closure_call_result_called_at_once_is_a_temporary() {
    let src = "import fortis.host { Console }\nclass Resource {\n label: String\n console: Shared[Console]\n cleanup(editable self) { self.console.print(\"cleanup ${self.label}\") }\n}\nfunc makeCap(r: owned Resource) fn(Int) Int => fn[move r](n: Int) Int => n\nfunc go(c: Shared[Console]) Int {\n let k = makeCap(Resource(label: \"a\", console: c.retain()))(3)\n return k\n}\nfunc main(out: Console) {\n let console = Shared.create(move out)\n console.print(\"${go(console.retain())}\")\n}\n";
    let program = fixture::build(src);
    let go = program.functions.iter().find(|f| f.name.ends_with("go")).expect("go");
    let text = format!("{:?}", go.body);
    assert!(text.contains("Temp"), "{text}");
}
