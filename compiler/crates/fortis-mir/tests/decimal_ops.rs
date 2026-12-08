//! Decimal regions retain their value types and call the existing intrinsic family.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::*;
use fortis_types::types::{named, named_args};

fn check_expr(e: &Expr, calls: &mut Vec<String>) {
    match &e.kind {
        ExprKind::OrFail(x) | ExprKind::Success(x) | ExprKind::Unary(_, x) => check_expr(x, calls),
        ExprKind::Block(b) => check_block(b, calls),
        ExprKind::Match { scrutinee, arms } => {
            assert_eq!(e.ty, named_args("Outcome", vec![named("Decimal")]));
            check_expr(scrutinee, calls);
            for arm in arms {
                if let ArmBody::Expr(x) = &arm.body { check_expr(x, calls); }
            }
        }
        ExprKind::Call { callee: Callee::Intrinsic(name), .. } if name.starts_with("Decimal.") => {
            assert_eq!(e.ty, named_args("Outcome", vec![named("Decimal")]));
            calls.push(name.clone());
        }
        _ => {}
    }
}
fn check_block(b: &Block, calls: &mut Vec<String>) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Return(Some(e)) | StmtKind::Give(e) | StmtKind::Let { init: e, .. } => check_expr(e, calls),
            _ => {}
        }
    }
}
#[test]
fn decimal_temporaries_outcomes_and_intrinsics_keep_their_type() {
    let p = fixture::build("try func value(a: Decimal, b: Decimal) Decimal => -(a + b) * (a - b) / b % a or fail\n");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let temporaries: Vec<_> = f.locals.iter().filter(|l| l.name == "arith").collect();
    assert!(!temporaries.is_empty());
    for l in temporaries { assert_eq!(l.ty, named("Decimal")); }
    let mut calls = vec![];
    check_block(f.body.as_ref().unwrap(), &mut calls);
    assert_eq!(calls, ["Decimal.add", "Decimal.sub", "Decimal.mul", "Decimal.div", "Decimal.rem"]);
}
#[test]
fn an_integer_region_inside_a_conversion_keeps_integer_temporaries() {
    let p = fixture::build("try func value(a: Decimal, n: Int) Decimal => a * (n + n or fail) as Decimal or fail\n");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    assert!(f.locals.iter().any(|l| l.name == "arith" && l.ty == named("Int")));
    assert!(f.locals.iter().any(|l| l.name == "arith" && l.ty == named("Decimal")));
}
#[test]
fn a_loaned_decimal_operand_makes_a_decimal_region() {
    // D-1656: a binding read through a collection's `get` is a loan of a Decimal; its region was an Int region.
    let p = fixture::build("try func value(m: Map[String, Decimal]) Decimal {\n  let previous = m.get(\"x\") ?? 0d\n  return previous + 2.25d or fail\n}\n");
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let temporaries: Vec<_> = f.locals.iter().filter(|l| l.name == "arith").collect();
    assert!(!temporaries.is_empty());
    for l in temporaries { assert_eq!(l.ty, named("Decimal")); }
    let mut calls = vec![];
    check_block(f.body.as_ref().unwrap(), &mut calls);
    assert_eq!(calls, ["Decimal.add"]);
}

/// Every `OrFail` in a block with the site a test body's failure records.
fn sites(b: &Block, out: &mut Vec<(u32, u32)>) {
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Return(Some(e)) | StmtKind::Give(e) | StmtKind::Let { init: e, .. } | StmtKind::Expr(e) => expr_sites(e, out),
            StmtKind::Expect { cond, .. } => expr_sites(cond, out),
            _ => {}
        }
    }
}
fn expr_sites(e: &Expr, out: &mut Vec<(u32, u32)>) {
    if let Some(site) = e.test_fail_site {
        out.push(site);
    }
    match &e.kind {
        ExprKind::OrFail(x) | ExprKind::Success(x) | ExprKind::Unary(_, x) => expr_sites(x, out),
        ExprKind::Binary(_, a, b) => {
            expr_sites(a, out);
            expr_sites(b, out);
        }
        ExprKind::Block(b) => sites(b, out),
        ExprKind::Match { scrutinee, arms } => {
            expr_sites(scrutinee, out);
            for arm in arms {
                if let ArmBody::Expr(x) = &arm.body { expr_sites(x, out); }
            }
        }
        _ => {}
    }
}

/// 14 (D-1673): each checked operator of a test body's implied region fails at its own position, `Int` and `Decimal`,
/// nested and unary, and under `expect`; an explicit `or fail` region outside a test records none.
#[test]
fn an_implied_region_names_each_operator_that_can_fail() {
    let src = "func big() Int => 9223372036854775807\nfunc price() Decimal => 1d\ntest \"t\" {\n  let x = 1 + (big() + 1) * 2\n  let d = price() * 2d\n  let n = -big()\n  expect big() * 2 == 0\n}\ntry func plain(a: Int) Int => a + 1 or fail\n";
    let p = fixture::build(src);
    let mut found = vec![];
    for f in &p.functions {
        if let Some(b) = &f.body {
            let mut here = vec![];
            sites(b, &mut here);
            if f.label == "function plain" {
                assert!(here.is_empty(), "{here:?}");
            }
            found.extend(here);
        }
    }
    found.sort();
    assert_eq!(found, vec![(4, 13), (4, 22), (4, 27), (5, 19), (6, 11), (7, 16)]);
}
