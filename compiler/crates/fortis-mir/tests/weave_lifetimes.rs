#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[path = "../../../../tests/rust/weave_lifetimes.rs"]
mod cases;

#[test]
fn after_results_are_borrowed_and_handler_results_are_unwrapped() {
    for (name, source) in cases::CASES {
        let program = fixture::build(source);
        for f in &program.functions {
            if name.contains("handler_") && f.observe.is_some() && !f.borrows_observation() {
                use fortis_mir::{ExprKind, StmtKind};
                let StmtKind::Expr(guard) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("before guard"); };
                let ExprKind::Catch { handler, .. } = &guard.kind else { panic!("handler path"); };
                let StmtKind::Return(Some(value)) = &handler.stmts[0].kind else { panic!("mapped return"); };
                assert_eq!(value.ty, f.ret, "{name}: return has the declared type");
                assert!(matches!(value.kind, ExprKind::OrRecover(..)), "{name}: remove one synthetic layer");
            }
            if f.label.starts_with("aspect ") && f.label.contains(" after@") {
                assert_eq!(f.params.last().unwrap().mode, fortis_mir::Mode::Read, "{name}");
            }
        }

    }
}
