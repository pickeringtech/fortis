//! C1.observation follows the checkers' frame rule (LR 13): every program of the shared table that both checkers
//! accept validates, including captures inside an expression's block (D-1447, D-1823, D-1824) and in a deferred block
//! (D-1449); without its captures, each is refused.
use fortis_mir::{build::LibIndex, build_source, *};

fn build(source: String) -> Program {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK)
        .spawn(move || build_source(&source, "frames.ft", &LibIndex::default()).unwrap())
        .unwrap().join().unwrap()
}

fn violations(p: &Program) -> Vec<fortis_validate::Violation> {
    fortis_validate::validate(p).into_iter().filter(|v| v.check == "C1.observation").collect()
}

fn strip_block(b: &mut Block) {
    b.stmts.retain(|s| !matches!(s.kind, StmtKind::Capture { .. }));
    b.defers.iter_mut().for_each(strip_block);
    b.stmts.iter_mut().for_each(strip_stmt);
}

fn strip_arms(arms: &mut [Arm]) {
    for a in arms {
        match &mut a.body {
            ArmBody::Block(b) => strip_block(b),
            ArmBody::Expr(e) => strip_expr(e),
        }
    }
}

fn strip_stmt(s: &mut Stmt) {
    match &mut s.kind {
        StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Assign { value: e, .. } | StmtKind::Expr(e) | StmtKind::Give(e) | StmtKind::Return(Some(e)) => strip_expr(e),
        StmtKind::If { then, els, .. } => {
            strip_block(then);
            els.iter_mut().for_each(strip_block);
        }
        StmtKind::Block(b) | StmtKind::Scope { body: b, .. } => strip_block(b),
        StmtKind::Match { arms, .. } => strip_arms(arms),
        _ => {}
    }
}

fn strip_expr(e: &mut Expr) {
    match &mut e.kind {
        ExprKind::If { then, els, .. } => {
            strip_block(then);
            strip_block(els);
        }
        ExprKind::Match { arms, .. } => strip_arms(arms),
        ExprKind::Block(b) | ExprKind::Catch { handler: b, .. } => strip_block(b),
        _ => {}
    }
}

#[test]
fn accepted_frames_validate_and_need_their_captures() {
    let mut checked = 0;
    for row in fortis_testkit::read_cases("effects/observation_frames.json") {
        let accepted = row.expect.get("codes").unwrap().as_arr().unwrap().is_empty();
        if !accepted {
            continue;
        }
        let name = &row.name;
        let source = row.input.get("source").unwrap().as_str().unwrap().to_string();
        let mut p = build(source);
        assert!(violations(&p).is_empty(), "{name}: {:?}", violations(&p));
        for f in p.functions.iter_mut() {
            if let Some(b) = f.body.as_mut() {
                strip_block(b);
            }
        }
        assert!(!violations(&p).is_empty(), "{name}: a program without its captures must be refused");
        checked += 1;
    }
    assert!(checked >= 9, "{checked}");
}
