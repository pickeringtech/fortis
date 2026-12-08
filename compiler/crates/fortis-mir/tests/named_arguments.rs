//! 5.8, 5.7 (D-1122): a call's named arguments reach an intrinsic in its parameters' declaration order, and arguments
//! with an effect are bound first, in source order, when that order would change their evaluation; a function's
//! arguments keep source order. The shared table tests/cases/evaluation/named_arguments.json, which the interpreter's
//! `by_declaration` also passes.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_mir::*;
use fortis_testkit::Json;

const PRELUDE: &str = "func one() Int => 1\nfunc ten() Int => 10\nfunc pair(first: Int, second: Int) Int => Int.wrappingSub(first, second)\nexport class Loud {\n  export name: String\n  cleanup(editable self) {\n  }\n}\nfunc loud(s: String) Loud => Loud(name: copy s)\nfunc names(first: Loud, second: Loud) Int => 0\n";

/// The call the body returns, and the `let`s of the block that binds its arguments first, if any.
fn call_of(e: &Expr) -> (&Vec<Arg>, usize) {
    match &e.kind {
        ExprKind::Call { args, .. } => (args, 0),
        ExprKind::Block(b) => {
            let lets = b.stmts.iter().filter(|s| matches!(s.kind, StmtKind::Let { .. })).count();
            match b.stmts.last().map(|s| &s.kind) {
                Some(StmtKind::Give(c)) => (call_of(c).0, lets),
                other => panic!("a block without a call: {other:?}"),
            }
        }
        ExprKind::Temp { value, .. } => call_of(value),
        other => panic!("not a call: {other:?}"),
    }
}

fn check(input: &Json, expect: &Json) {
    let s = |k: &str| input.get(k).unwrap().as_str().unwrap().to_string();
    let src = format!("{PRELUDE}func value() {} => {}\n", s("type"), s("source"));
    let p = fixture::build(&src);
    let f = p.functions.iter().find(|f| f.label == "function value").unwrap();
    let body = f.body.as_ref().unwrap();
    let StmtKind::Return(Some(e)) = &body.stmts[0].kind else { panic!("expression body must return") };
    let (args, bound) = call_of(e);
    let order: Vec<Json> = args.iter().filter(|a| a.param != "self").map(|a| Json::str(&a.param)).collect();
    assert_eq!(&Json::Arr(order), expect.get("order").unwrap(), "{src}");
    assert_eq!(bound as i64, expect.get("bound").unwrap().as_i64().unwrap(), "{src}");
}

fortis_testkit::case_tests!("evaluation/named_arguments.json", check;
    intrinsic_named_reversed,
    intrinsic_named_in_order,
    intrinsic_method_named_reversed,
    intrinsic_three_named,
    intrinsic_positional_then_named,
    intrinsic_effects_reversed,
    intrinsic_one_effect,
    function_effects_reversed,
    function_named_reversed,
    function_temporaries_left_in_place,
);
