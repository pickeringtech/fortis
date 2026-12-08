//! D-2242: `N::kids_iter` yields what `N::kids` collects, in its order, for every node of every corpus module and for
//! a lambda whose checked head is spliced in; and the searches built on it (`find`, `child_node`, `child_nodes`,
//! `direct_tokens`) answer as the same searches over `kids` do.
use fortis_syntax::view::{C, N};

fn same(a: &C, b: &C) -> bool {
    match (a, b) {
        (C::T(x), C::T(y)) => std::ptr::eq(*x, *y),
        (C::N(x), C::N(y)) => x.same(*y),
        _ => false,
    }
}

/// The searches as they were written over `kids`.
fn find_by_kids<'a>(n: N<'a>, rule: &str) -> Option<N<'a>> {
    if n.name() == rule {
        return Some(n);
    }
    n.kids().into_iter().filter_map(|c| c.node()).find_map(|m| find_by_kids(m, rule))
}

fn agree(n: N) {
    let (iter, kids): (Vec<C>, Vec<C>) = (n.kids_iter().collect(), n.kids());
    assert_eq!(iter.len(), kids.len(), "{n:?}");
    assert!(iter.iter().zip(&kids).all(|(a, b)| same(a, b)), "{n:?}");
    for rule in ["expr", "type", "block", "funcHead", "lambda", "captureList", "argList", "dottedPath", "classMember", "noSuchRule"] {
        let (a, b) = (n.find(rule), find_by_kids(n, rule));
        assert!(a.map(|x| x.id()) == b.map(|x| x.id()), "find {rule} in {n:?}");
        let by_kids = kids.iter().filter_map(|c| c.node()).find(|m| m.name() == rule);
        assert!(n.child_node(rule).map(|x| x.id()) == by_kids.map(|x| x.id()), "child_node {rule} in {n:?}");
        let all: Vec<usize> = kids.iter().filter_map(|c| c.node()).filter(|m| m.name() == rule).map(|m| m.id()).collect();
        assert_eq!(n.child_nodes(rule).iter().map(|m| m.id()).collect::<Vec<_>>(), all, "child_nodes {rule} in {n:?}");
    }
    let toks: Vec<*const fortis_syntax::lexer::Token> = kids.iter().filter_map(|c| c.tok()).map(|t| t as *const _).collect();
    assert_eq!(n.direct_tokens().into_iter().map(|t| t as *const _).collect::<Vec<_>>(), toks, "{n:?}");
}

#[test]
fn kids_iter_agrees_with_kids_over_the_corpus() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut nodes = 0;
    for dir in ["conformance/corpus", "examples", "library/fortis"] {
        for e in std::fs::read_dir(root.join(dir)).unwrap().flatten() {
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let Ok(parsed) = fortis_syntax::parse_module(&text) else { continue };
            for n in N::new(&parsed.root, &parsed.toks).walk() {
                agree(n);
                nodes += 1;
            }
        }
    }
    assert!(nodes > 10_000, "{nodes}");
}

#[test]
fn kids_iter_splices_a_checked_lambda_head_as_kids_does() {
    let parsed = fortis_syntax::parse_module("func f(xs: List[Int]) Int {\n  let g = fn(x: Int) Int => x + 1\n  return g(1)\n}\n").unwrap();
    let lambda = N::new(&parsed.root, &parsed.toks).find("lambda").expect("a lambda");
    let head = fortis_syntax::parse_from("fn mut[alias xs]() => 0", "lambda").unwrap();
    lambda.node.inferred_head.set(Box::new(head)).unwrap();
    let kids = lambda.kids();
    assert!(kids.iter().any(|c| c.is("captureList")), "the head's capture list is spliced in");
    agree(lambda);
    assert!(lambda.child_node("captureList").is_some());
    for n in N::new(&parsed.root, &parsed.toks).walk() {
        agree(n);
    }
}
