//! Remaining seed operations refuse; implemented request fields use the runtime layout.
use fortis_lower::{gen::{FnGen, Want}, Audit};
use fortis_mir::{build::Fb, *};
use fortis_types::types::named;
use std::collections::HashMap;

#[test]
fn remaining_seed_intrinsics_have_a_loud_native_refusal() {
    let program = Program::default();
    let function = Fb::new("function seed", "main", named("Bool"), false)
        .finish(1, None, vec![], Effects::default(), None, None);
    for name in [
        "kit:fortis.web.forms:Shown", "kit:fortis.web.ssr:Page", "kit:fortis.security.sessions:Sessions",
    ] {
        let mut audit = Audit::default();
        let names = HashMap::new();
        let mut gen = FnGen::new(&program, &function, &mut audit, &names);
        let expression = Expr::new(ExprKind::Call { callee: Callee::Intrinsic(name.into()), args: vec![] }, named("Bool"), 1);
        let code = gen.expr(&expression, Want::Value);
        assert!(gen.errors.is_empty(), "{name}: {:?}", gen.errors);
        assert!(code.contains("rt::dynamic_t::<bool>"), "{name}: {code}");
        assert!(code.contains("kit not available:"), "{name}: {code}");
    }
}

#[test]
fn request_context_fields_use_the_minted_runtime_layout() {
    let program = Program::default();
    let mut fb = Fb::new("function seed", "main", named("Session"), false);
    let local = fb.add_local("request", named("RequestContext"), false, LocalKind::Param);
    fb.params.push(Param { local, name: "request".into(), mode: Mode::Read, default: None });
    let function = fb.finish(1, None, vec![], Effects::default(), None, None);
    for (field, ty) in [("session", "Session"), ("csrf", "CsrfToken")] {
        let mut audit = Audit::default();
        let names = HashMap::new();
        let mut gen = FnGen::new(&program, &function, &mut audit, &names);
        let mut place = Place::local(local);
        place.proj.push(Proj::Field(field.into()));
        let code = gen.expr(&Expr::new(ExprKind::Place(place, Use::Read), named(ty), 1), Want::Any);
        assert!(!code.contains("kit not available:"), "{code}");
        assert!(code.contains(field), "{code}");
        let base = Expr::new(ExprKind::Place(Place::local(local), Use::Read), named("RequestContext"), 1);
        let code = gen.expr(&Expr::new(ExprKind::Field(Box::new(base), field.into()), named(ty), 1), Want::Any);
        assert!(!code.contains("kit not available:"), "{code}");
        assert!(code.contains(field), "{code}");
    }
}
