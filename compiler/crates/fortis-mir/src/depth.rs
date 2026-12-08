//! What a backend needs to know to keep LR 10.8's call-depth guarantee (X-1285, X-1299): which functions are
//! activations, how deep a body nests, and how many nodes it has.
//!
//! Every backend counts the live activations of a task and stops the 2,001st with the `stack_exhaustion` defect
//! ([`CALL_DEPTH`]). A backend whose evaluator recurses over the body (the VM) needs host stack in proportion to the
//! nesting of the body it is running, and native code needs room for the frame the compiler builds for it, so each
//! sizes the stack it runs a task on from these facts, before the program runs.

use crate::model::*;

/// The live activations every backend gives one task, `main`'s (or a test's body) included; one more is the
/// `stack_exhaustion` defect (LR 10.8).
pub const CALL_DEPTH: usize = 2000;

impl Function {
    /// Whether a call of this function is an activation of its own, which counts towards [`CALL_DEPTH`]: every
    /// function, method, closure, `convert` member, cleanup and library function with a body, except the parts of
    /// an aspect's weave (the woven `#body`, its hooks and its handler chain), which run inside the activation of the
    /// function they wrap (LR 11.8, X-1074), as the interpreter runs them.
    pub fn is_activation(&self) -> bool {
        !(self.label.ends_with("#body") || self.label.ends_with("#handlers") || self.label.starts_with("aspect "))
    }

    /// How deep the body nests: blocks, statements and expressions, each one level (0 for no body). Parameter
    /// defaults count as part of the body.
    pub fn nesting(&self) -> usize {
        let defaults = self.params.iter().filter_map(|p| p.default.as_ref()).map(expr_depth).max().unwrap_or(0);
        self.body.as_ref().map_or(0, block_depth).max(defaults)
    }

    /// The nodes of the body (blocks, statements, expressions and match arms), and the locals it declares.
    pub fn size(&self) -> usize {
        let mut n = self.locals.len();
        for p in &self.params {
            if let Some(d) = &p.default {
                n += expr_size(d);
            }
        }
        n + self.body.as_ref().map_or(0, block_size)
    }
}

impl Program {
    /// The deepest nesting of any body the program can run: its functions', its constants' and its test cases'.
    pub fn max_nesting(&self) -> usize {
        let f = self.functions.iter().map(Function::nesting).max().unwrap_or(0);
        let c = self.consts.iter().map(|c| expr_depth(&c.value)).max().unwrap_or(0);
        let t = self.tests.iter().flat_map(|t| t.cases.iter().map(|(_, e)| expr_depth(e))).max().unwrap_or(0);
        f.max(c).max(t)
    }
}

fn block_depth(b: &Block) -> usize {
    let s = b.stmts.iter().map(stmt_depth).max().unwrap_or(0);
    let d = b.defers.iter().map(block_depth).max().unwrap_or(0);
    1 + s.max(d)
}

fn opt_block_depth(b: &Option<Block>) -> usize {
    b.as_ref().map_or(0, block_depth)
}

fn arms_depth(arms: &[Arm]) -> usize {
    arms.iter()
        .map(|a| {
            let g = a.guard.as_ref().map_or(0, expr_depth);
            let body = match &a.body {
                ArmBody::Expr(e) => expr_depth(e),
                ArmBody::Block(b) => block_depth(b),
            };
            1 + g.max(body)
        })
        .max()
        .unwrap_or(0)
}

fn stmt_depth(s: &Stmt) -> usize {
    let inner = match &s.kind {
        StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Expr(e) | StmtKind::Discard(e) | StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) => expr_depth(e),
        StmtKind::Return(e) => e.as_ref().map_or(0, expr_depth),
        StmtKind::Assign { value, .. } | StmtKind::Compound { value, .. } | StmtKind::Capture { value, .. } | StmtKind::Report { value, .. } => expr_depth(value),
        StmtKind::If { cond, then, els } => expr_depth(cond).max(block_depth(then)).max(opt_block_depth(els)),
        StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => block_depth(body),
        StmtKind::For { source, body, .. } => {
            let src = match source {
                ForSource::Range { lo, hi, .. } => expr_depth(lo).max(expr_depth(hi)),
                ForSource::Items(e) => expr_depth(e),
            };
            src.max(block_depth(body))
        }
        StmtKind::Match { scrutinee, arms } => expr_depth(scrutinee).max(arms_depth(arms)),
        StmtKind::Record { fields, .. } => fields.iter().map(|(_, e)| expr_depth(e)).max().unwrap_or(0),
        StmtKind::Expect { cond, evidence, .. } => {
            let ev = evidence.as_ref().map_or(0, |(a, _, b)| expr_depth(a).max(expr_depth(b)));
            expr_depth(cond).max(ev)
        }
        StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => 0,
    };
    1 + inner
}

fn exprs_depth<'e>(es: impl Iterator<Item = &'e Expr>) -> usize {
    es.map(expr_depth).max().unwrap_or(0)
}

fn expr_depth(e: &Expr) -> usize {
    let inner = match &e.kind {
        ExprKind::Const(_) | ExprKind::Place(..) | ExprKind::Global(_) | ExprKind::FuncRef(_) => 0,
        ExprKind::Codec { arg: a, .. }
        | ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. }
        | ExprKind::Temp { value: a, .. } => expr_depth(a),
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => expr_depth(a).max(expr_depth(b)),
        ExprKind::Call { callee, args } => {
            let c = match callee {
                Callee::Value(v) => expr_depth(v),
                _ => 0,
            };
            c.max(exprs_depth(args.iter().map(|a| &a.value)))
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => exprs_depth(fields.iter().map(|(_, x)| x)),
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => exprs_depth(es.iter()),
        ExprKind::Interpolate(parts) => exprs_depth(parts.iter().filter_map(|p| match p {
            Part::Show(x) => Some(x),
            Part::Lit(_) => None,
        })),
        ExprKind::Catch { value, handler, .. } => expr_depth(value).max(block_depth(handler)),
        ExprKind::If { cond, then, els } => expr_depth(cond).max(block_depth(then)).max(block_depth(els)),
        ExprKind::Match { scrutinee, arms } => expr_depth(scrutinee).max(arms_depth(arms)),
        ExprKind::Block(b) => block_depth(b),
    };
    1 + inner
}

fn block_size(b: &Block) -> usize {
    1 + b.stmts.iter().map(stmt_size).sum::<usize>() + b.defers.iter().map(block_size).sum::<usize>()
}

fn arms_size(arms: &[Arm]) -> usize {
    arms.iter()
        .map(|a| {
            1 + a.guard.as_ref().map_or(0, expr_size)
                + match &a.body {
                    ArmBody::Expr(e) => expr_size(e),
                    ArmBody::Block(b) => block_size(b),
                }
        })
        .sum()
}

fn stmt_size(s: &Stmt) -> usize {
    let inner = match &s.kind {
        StmtKind::Let { init: e, .. } | StmtKind::LetPattern { init: e, .. } | StmtKind::Expr(e) | StmtKind::Discard(e) | StmtKind::Give(e) | StmtKind::Recover(e) | StmtKind::Fail(e) => expr_size(e),
        StmtKind::Return(e) => e.as_ref().map_or(0, expr_size),
        StmtKind::Assign { value, .. } | StmtKind::Compound { value, .. } | StmtKind::Capture { value, .. } | StmtKind::Report { value, .. } => expr_size(value),
        StmtKind::If { cond, then, els } => expr_size(cond) + block_size(then) + els.as_ref().map_or(0, block_size),
        StmtKind::Loop { body, .. } | StmtKind::Block(body) | StmtKind::Scope { body, .. } => block_size(body),
        StmtKind::For { source, body, .. } => {
            let src = match source {
                ForSource::Range { lo, hi, .. } => expr_size(lo) + expr_size(hi),
                ForSource::Items(e) => expr_size(e),
            };
            src + block_size(body)
        }
        StmtKind::Match { scrutinee, arms } => expr_size(scrutinee) + arms_size(arms),
        StmtKind::Record { fields, .. } => fields.iter().map(|(_, e)| expr_size(e)).sum(),
        StmtKind::Expect { cond, evidence, .. } => expr_size(cond) + evidence.as_ref().map_or(0, |(a, _, b)| expr_size(a) + expr_size(b)),
        StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Defer(_) | StmtKind::Drop(_) => 0,
    };
    1 + s.temps.len() + inner
}

fn expr_size(e: &Expr) -> usize {
    let inner = match &e.kind {
        ExprKind::Const(_) | ExprKind::Place(..) | ExprKind::Global(_) | ExprKind::FuncRef(_) => 0,
        ExprKind::Codec { arg: a, .. }
        | ExprKind::Unary(_, a)
        | ExprKind::Field(a, _)
        | ExprKind::TupleField(a, _)
        | ExprKind::OptField(a, _)
        | ExprKind::Present(a)
        | ExprKind::Success(a)
        | ExprKind::OrFail(a)
        | ExprKind::Fail(a)
        | ExprKind::Await(a)
        | ExprKind::Validate { value: a, .. }
        | ExprKind::Wrap { value: a, .. }
        | ExprKind::ToDynamic { value: a, .. }
        | ExprKind::Temp { value: a, .. } => expr_size(a),
        ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) | ExprKind::OrRecover(a, b) => expr_size(a) + expr_size(b),
        ExprKind::Call { callee, args } => {
            let c = match callee {
                Callee::Value(v) => expr_size(v),
                _ => 0,
            };
            c + args.iter().map(|a| expr_size(&a.value)).sum::<usize>()
        }
        ExprKind::Construct { fields, .. } | ExprKind::Variant { fields, .. } | ExprKind::MakeFailure { fields, .. } | ExprKind::Record(fields) => fields.iter().map(|(_, x)| expr_size(x)).sum(),
        ExprKind::Tuple(es) | ExprKind::Closure { captures: es, .. } => es.iter().map(expr_size).sum(),
        ExprKind::Interpolate(parts) => parts.iter().map(|p| match p {
            Part::Show(x) => 1 + expr_size(x),
            Part::Lit(_) => 1,
        }).sum(),
        ExprKind::Catch { value, handler, .. } => expr_size(value) + block_size(handler),
        ExprKind::If { cond, then, els } => expr_size(cond) + block_size(then) + block_size(els),
        ExprKind::Match { scrutinee, arms } => expr_size(scrutinee) + arms_size(arms),
        ExprKind::Block(b) => block_size(b),
    };
    1 + inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use fortis_types::types::void;

    fn int(n: i128) -> Expr {
        Expr::new(ExprKind::Const(Const::Int(n)), void(), 1)
    }

    fn nested_if(levels: usize) -> Block {
        let mut b = Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(int(0))))], ..Default::default() };
        for _ in 0..levels {
            b = Block { stmts: vec![Stmt::new(1, StmtKind::If { cond: int(1), then: b, els: None })], ..Default::default() };
        }
        b
    }

    fn function(label: &str, body: Block) -> Function {
        Function { source: vec![], name: format!("main::{label}"), label: label.into(), module: "main".into(), body_module: None, line: 1, params: vec![], ret: void(), modifiers: vec![], locals: vec![], body: Some(body), effects: Effects::default(), observe: None, closure: None, bounds: vec![] }
    }

    #[test]
    fn each_nested_if_adds_a_statement_and_a_block() {
        let shallow = function("function f", nested_if(0)).nesting();
        assert_eq!(shallow, 3); // block, return, constant
        for levels in [1, 12, 96] {
            assert_eq!(function("function f", nested_if(levels)).nesting(), shallow + 2 * levels);
        }
    }

    #[test]
    fn nested_calls_add_a_level_each() {
        let mut e = int(1);
        for _ in 0..40 {
            e = Expr::new(ExprKind::Call { callee: Callee::Intrinsic("Int.wrappingAdd".into()), args: vec![Arg { param: "a".into(), mode: Mode::Read, value: e }] }, void(), 1);
        }
        let f = function("function f", Block { stmts: vec![Stmt::new(1, StmtKind::Return(Some(e)))], ..Default::default() });
        assert_eq!(f.nesting(), 2 + 41);
        assert_eq!(f.size(), 2 + 41);
    }

    #[test]
    fn a_weave_s_parts_are_not_activations() {
        assert!(function("function f", nested_if(0)).is_activation());
        assert!(function("lambda@3:9", nested_if(0)).is_activation());
        assert!(function("cleanup Crate", nested_if(0)).is_activation());
        assert!(!function("function f#body", nested_if(0)).is_activation());
        assert!(!function("function f#handlers", nested_if(0)).is_activation());
        assert!(!function("aspect Logged before@4 for main::function f", nested_if(0)).is_activation());
    }

    #[test]
    fn the_program_s_deepest_body_bounds_its_nesting() {
        let p = Program { functions: vec![function("function a", nested_if(2)), function("function b", nested_if(30))], ..Default::default() };
        assert_eq!(p.max_nesting(), function("function b", nested_if(30)).nesting());
    }
}
