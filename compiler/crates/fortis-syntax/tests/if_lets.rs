//! LR 5.2, 5.3 (X-1414): an `if let` or `while let` is read as the `match` it means; the shared table
//! tests/cases/parser/if_lets.json is read by the reference's tests too (tests/python/parsing/test_if_let.py), so
//! both parsers give the same tree.
use fortis_syntax::{Child, Node, Parsed};
use fortis_testkit::Json;

fn shape(n: &Node, p: &Parsed, out: &mut String) {
    out.push_str(n.name());
    out.push('(');
    for c in &n.children {
        match c {
            Child::Tok(i) => {
                out.push_str(&p.toks[*i].text);
                out.push(' ');
            }
            Child::Node(k) => shape(k, p, out),
        }
    }
    out.push(')');
}

fn tree(p: &Parsed) -> String {
    let mut out = String::new();
    shape(&p.root, p, &mut out);
    out
}

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let start = input.get("start").unwrap().as_str().unwrap();
    let read = fortis_syntax::parse_from(source, start).unwrap();
    let written = fortis_syntax::parse_written_from(expect.as_str().unwrap(), start).unwrap();
    assert_eq!(tree(&read), tree(&written));
}

fortis_testkit::case_tests!("parser/if_lets.json", check;
    x1414_if_let,
    x1414_if_let_else,
    x1414_if_let_else_if,
    x1414_else_if_let,
    x1414_else_if_let_chain,
    x1414_if_let_expression,
    x1414_if_let_expression_chain,
    x1414_else_if_let_expression,
    x1414_while_let,
    x1414_while_let_labelled,
    x1414_if_let_nested,
    x1414_if_let_any_pattern,
    x1414_if_let_in_lambda,
    x1414_if_let_moving_call,
    x1414_if_let_moving_place
);
