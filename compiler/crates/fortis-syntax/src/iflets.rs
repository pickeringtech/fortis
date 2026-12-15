//! `if let` and `while let` (LR 5.2, 5.3, X-1414): `if let present(x) = e { A } else { B }` where a statement or an
//! expression begins is the `match` it means, `match e { present(x) => { A } null => { B } }`, and `l: while let
//! present(x) = e { A }` is `l: loop { match e { present(x) => { A } null => { break } } }`. The parser reads the form as
//! written, which the view, `fortisc parse` and the formatter keep (`parse_written`); everything that judges or runs a
//! program reads the match: the written tokens are put in the match's order, with its own tokens at written places,
//! and parsed afresh with the list literals (`lists::read`). The `match` token carries the form written
//! (`Token::rewritten`), which the checkers read for the pattern's record (`E-MAT-006`), the scrutinee's (`E-TYP-040`)
//! and the messages that name the written form. The reference does the same (conformance/tools/parser.py
//! `if_let_tokens`).

use std::collections::BTreeMap;

use crate::lexer::{Kind, Token};
use crate::tree::{Child, Node};

/// The rules that hold an `if let` or a `while let` test.
pub const IF_LET_RULES: [&str; 3] = ["ifStmt", "ifExpr", "whileStmt"];

/// A token of the reading: one written (its index in the written tokens) or one the reading adds.
pub enum Piece {
    Written(usize),
    New(Token),
}

fn is(c: &Child, toks: &[Token], text: &str) -> bool {
    matches!(c, Child::Tok(i) if toks[*i].text == text && matches!(toks[*i].kind, Kind::Kw | Kind::Punct))
}

/// The first (or, with `last`, the last) token of a node.
pub fn edge(n: &Node, last: bool) -> Option<usize> {
    fn push<'n>(stack: &mut Vec<&'n Child>, n: &'n Node, last: bool) {
        if last {
            stack.extend(n.children.iter());
        } else {
            stack.extend(n.children.iter().rev());
        }
    }
    let mut stack: Vec<&Child> = Vec::new();
    push(&mut stack, n, last);
    while let Some(c) = stack.pop() {
        match c {
            Child::Tok(i) => return Some(*i),
            Child::Node(k) => push(&mut stack, k, last),
        }
    }
    None
}

/// Whether an `ifExpr` node's first test is an `if let`.
fn let_head(n: &Node, toks: &[Token]) -> bool {
    n.name() == "ifExpr" && n.children.get(1).is_some_and(|c| is(c, toks, "let"))
}

/// The nodes the reading writes again, by their first token: each `if` statement with an `if let` test, each `while
/// let`, each `if let` expression, and each `if` expression whose `else` is an `if let` expression (it gives the match
/// from a block of its own).
pub fn nodes<'a>(root: &'a Node, toks: &[Token]) -> BTreeMap<usize, &'a Node> {
    let mut found = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let rewrites = (IF_LET_RULES.contains(&n.name()) && n.children.iter().any(|c| is(c, toks, "let")))
            || (n.name() == "ifExpr" && matches!(n.children.last(), Some(Child::Node(k)) if let_head(k, toks)));
        if rewrites {
            if let Some(first) = edge(n, false) {
                found.insert(first, n);
            }
        }
        for c in &n.children {
            if let Child::Node(k) = c {
                stack.push(k);
            }
        }
    }
    found
}

/// Whether a test's expression begins with `move` and is more than `move place`, a consuming call (`move p.take()`) or
/// an operator's operand (`move p ?? q`): the match writes it in parentheses, since `match move …` would read the
/// `move` as the match's own and the rest as its scrutinee.
fn moves_more_than_a_place(expr: &Node, toks: &[Token]) -> bool {
    if !edge(expr, false).is_some_and(|i| toks[i].text == "move") {
        return false;
    }
    let mut e = expr;
    while let [Child::Node(k)] = e.children.as_slice() {
        e = k;
    }
    !(e.name() == "markerExpr" && e.children.len() == 2)
}

/// One test of an `if` or `while`: its keyword, `let`, pattern and `=` when it is a `let` test, its expression and
/// block, and the `else` after it.
struct Test<'a> {
    kw: usize,
    pat: Option<(usize, &'a Node, usize)>,
    cond: &'a Node,
    block: &'a Node,
    els: Option<usize>,
}

/// An `if` node's tests and its last part (the `else`'s block or `ifExpr`); a `while` node's test and its label.
fn parts<'a>(n: &'a Node, toks: &[Token]) -> (Vec<Test<'a>>, Option<&'a Node>) {
    let kids = &n.children;
    let mut tests: Vec<Test<'a>> = Vec::new();
    let mut last = None;
    let mut i = 0;
    if n.name() == "whileStmt" {
        if let Some(Child::Node(label)) = kids.first() {
            last = Some(label);
            i = 1;
        }
    }
    let node = |k: usize| match &kids[k] {
        Child::Node(x) => x,
        Child::Tok(_) => unreachable!("the grammar puts a node here"),
    };
    let tok = |k: usize| match &kids[k] {
        Child::Tok(t) => *t,
        Child::Node(_) => unreachable!("the grammar puts a token here"),
    };
    while i < kids.len() {
        if is(&kids[i], toks, "if") || is(&kids[i], toks, "while") {
            let kw = tok(i);
            let mut pat = None;
            if is(&kids[i + 1], toks, "let") {
                pat = Some((tok(i + 1), node(i + 2), tok(i + 3)));
                i += 3;
            }
            tests.push(Test { kw, pat, cond: node(i + 1), block: node(i + 2), els: None });
            i += 3;
        } else if is(&kids[i], toks, "else") {
            if let Some(t) = tests.last_mut() {
                t.els = Some(tok(i));
            }
            if is(&kids[i + 1], toks, "if") {
                i += 1;
            } else {
                last = Some(node(i + 1));
                i += 2;
            }
        } else {
            i += 1;
        }
    }
    (tests, last)
}

struct Writer<'a> {
    toks: &'a [Token],
    lets: &'a BTreeMap<usize, &'a Node>,
    out: Vec<Piece>,
}

impl<'a> Writer<'a> {
    fn new(&mut self, kind: Kind, text: &str, at: usize) {
        let w = &self.toks[at];
        let mut t = Token::new(kind, text, w.line, w.col);
        t.generated = w.generated;
        self.out.push(Piece::New(t));
    }

    fn keyword(&mut self, text: &str, at: usize, form: &'static str) {
        self.marked(Kind::Kw, text, at, form);
    }

    /// A new token that carries what it stands for (`Token.rewritten`).
    fn marked(&mut self, kind: Kind, text: &str, at: usize, form: &'static str) {
        self.new(kind, text, at);
        if let Some(Piece::New(t)) = self.out.last_mut() {
            t.rewritten = form;
        }
    }

    fn emit(&mut self, lo: usize, hi: usize) {
        let mut i = lo;
        while i <= hi {
            match self.lets.get(&i) {
                Some(node) => {
                    let node: &'a Node = node;
                    self.write(node);
                    i = edge(node, true).unwrap_or(i) + 1;
                }
                None => {
                    self.out.push(Piece::Written(i));
                    i += 1;
                }
            }
        }
    }

    fn part(&mut self, n: &Node) {
        if let (Some(a), Some(b)) = (edge(n, false), edge(n, true)) {
            self.emit(a, b);
        }
    }

    /// `match e { P => B NL null => ` …, the rest written by `rest`, then `NL }`.
    fn arms(&mut self, test: &Test<'a>, rest: &mut dyn FnMut(&mut Self, usize), closing: usize, form: &'static str) {
        let (let_, pat, eq) = test.pat.expect("a let test");
        self.keyword("match", test.kw, form);
        let wrapped = moves_more_than_a_place(test.cond, self.toks);
        if wrapped {
            // marked: a correction edits the test as written (D-2819)
            self.marked(Kind::Punct, "(", edge(test.cond, false).unwrap_or(test.kw), "paren");
        }
        self.part(test.cond);
        if wrapped {
            self.marked(Kind::Punct, ")", edge(test.cond, true).unwrap_or(test.kw), "paren");
        }
        self.new(Kind::Punct, "{", let_);
        self.new(Kind::Nl, "\n", let_);
        self.part(pat);
        self.new(Kind::Punct, "=>", eq);
        self.part(test.block);
        let end = edge(test.block, true).unwrap_or(eq);
        self.new(Kind::Nl, "\n", end);
        let at = test.els.unwrap_or(test.kw);
        self.new(Kind::Kw, "null", at);
        self.new(Kind::Punct, "=>", at);
        rest(self, at);
        self.new(Kind::Nl, "\n", closing);
        self.new(Kind::Punct, "}", closing);
    }

    /// The tests from the `k`th on, with the `else` part `last`, as one statement.
    fn chain(&mut self, tests: &[Test<'a>], last: Option<&'a Node>, k: usize, closing: usize) {
        let test = &tests[k];
        let nested = |w: &mut Self| {
            let at = tests[k + 1].kw;
            w.new(Kind::Punct, "{", at);
            w.new(Kind::Nl, "\n", at);
            w.chain(tests, last, k + 1, closing);
            w.new(Kind::Nl, "\n", closing);
            w.new(Kind::Punct, "}", closing);
        };
        if test.pat.is_none() {
            self.out.push(Piece::Written(test.kw));
            self.part(test.cond);
            self.part(test.block);
            if k + 1 < tests.len() {
                self.out.push(Piece::Written(test.els.expect("an else before the next test")));
                if tests[k + 1].pat.is_none() {
                    self.chain(tests, last, k + 1, closing);
                } else {
                    nested(self);
                }
            } else if let Some(last) = last {
                self.out.push(Piece::Written(test.els.expect("an else before the last block")));
                self.part(last);
            }
            return;
        }
        let more = k + 1 < tests.len();
        let mut rest = |w: &mut Self, at: usize| {
            if more {
                nested(w);
            } else if let Some(last) = last {
                w.part(last);
            } else {
                w.new(Kind::Punct, "{", at);
                w.new(Kind::Punct, "}", at);
            }
        };
        self.arms(test, &mut rest, closing, "if let");
    }

    fn write(&mut self, node: &'a Node) {
        let closing = edge(node, true).unwrap_or(0);
        let (tests, last) = parts(node, self.toks);
        match node.name() {
            "whileStmt" => {
                if let Some(label) = last {
                    // the label, now the loop's
                    if let (Some(a), Some(b)) = (edge(label, false), edge(label, true)) {
                        self.out.extend((a..=b).map(Piece::Written));
                    }
                }
                let kw = tests[0].kw;
                self.new(Kind::Kw, "loop", kw);
                self.new(Kind::Punct, "{", kw);
                self.new(Kind::Nl, "\n", kw);
                let mut stop = |w: &mut Self, _at: usize| {
                    w.new(Kind::Punct, "{", kw);
                    w.new(Kind::Kw, "break", kw);
                    w.new(Kind::Punct, "}", kw);
                };
                self.arms(&tests[0], &mut stop, closing, "while let");
                self.new(Kind::Nl, "\n", closing);
                self.new(Kind::Punct, "}", closing);
            }
            "ifStmt" => self.chain(&tests, last, 0, closing),
            _ if tests[0].pat.is_some() => {
                // an `if let` expression: its `else` is the `null` arm's
                let mut rest = |w: &mut Self, _at: usize| {
                    if let Some(last) = last {
                        w.part(last);
                    }
                };
                self.arms(&tests[0], &mut rest, closing, "if let");
            }
            _ => {
                // `if c { … } else if let …`: the match is the else's value
                let test = &tests[0];
                self.out.push(Piece::Written(test.kw));
                self.part(test.cond);
                self.part(test.block);
                self.out.push(Piece::Written(test.els.expect("an else")));
                let last = last.expect("an else if");
                let at = edge(last, false).unwrap_or(test.kw);
                self.new(Kind::Punct, "{", at);
                self.new(Kind::Kw, "give", at);
                self.write(last);
                self.new(Kind::Punct, "}", closing);
            }
        }
    }
}

/// The written tokens in the order of the reading, each node of `lets` written as the `match` it means (the table of
/// X-1414; conformance/tools/parser.py `if_let_tokens`):
///
/// ```text
/// if let P = e { A } else { B }        match e { P => { A } null => { B } }
/// if let P = e { A } else if c { B }   match e { P => { A } null => { if c { B } } }
/// if c { A } else if let P = e { B }   if c { A } else { match e { P => { B } null => {} } }
/// if let P = e { give a } else …       match e { P => { give a } null => … }   (an expression)
/// l: while let P = e { A }             l: loop { match e { P => { A } null => { break } } }
/// ```
///
/// A test's expression that begins with `move` and is more than `move place` is written in parentheses
/// (`moves_more_than_a_place`). Every written token is kept, and every new one is at a written token's place: the
/// `match` (marked with the form written) and a `loop` at the `if` or `while`, the match's `{` at `let`, `=>` at `=`, the `null` arm at the `else`, or
/// at the `if` when there is none, and each closing brace at the last token it closes, so a record of the match lies on
/// the text written.
pub fn order(toks: &[Token], lets: &BTreeMap<usize, &Node>) -> Vec<Piece> {
    let mut w = Writer { toks, lets, out: Vec::with_capacity(toks.len() + 16 * lets.len()) };
    if !toks.is_empty() {
        w.emit(0, toks.len() - 1);
    }
    w.out
}

#[cfg(test)]
mod tests {
    use crate::tree::{Child, Node, Parsed};

    fn leaves<'p>(n: &Node, p: &'p Parsed, out: &mut Vec<&'p crate::lexer::Token>) {
        for c in &n.children {
            match c {
                Child::Tok(i) => out.push(&p.toks[*i]),
                Child::Node(k) => leaves(k, p, out),
            }
        }
    }

    fn read(src: &str) -> Parsed {
        crate::parse_from(src, "block").unwrap()
    }

    fn at(p: &Parsed, text: &str) -> Vec<(usize, usize)> {
        let mut toks = Vec::new();
        leaves(&p.root, p, &mut toks);
        toks.iter().filter(|t| t.text == text).map(|t| (t.line, t.col)).collect()
    }

    #[test]
    fn the_match_is_marked_with_the_form_written() {
        let p = read("{\n  if let present(x) = o { f(x) }\n  while let present(y) = q.pop() { g(y) }\n}");
        let mut toks = Vec::new();
        leaves(&p.root, &p, &mut toks);
        let marked: Vec<(&str, &str)> = toks.iter().filter(|t| !t.rewritten.is_empty()).map(|t| (t.text.as_str(), t.rewritten)).collect();
        assert_eq!(marked, vec![("match", "if let"), ("match", "while let")]);
        let plain = read("{\n  match o {\n    present(x) => f(x)\n    null => {}\n  }\n}");
        assert!(plain.toks.iter().all(|t| t.rewritten.is_empty()));
    }

    #[test]
    fn new_tokens_stand_at_written_places() {
        let p = read("{\n  if let present(x) = o {\n    f(x)\n  } else {\n    g()\n  }\n}");
        assert_eq!(at(&p, "match"), vec![(2, 3)]);
        assert_eq!(at(&p, "null"), vec![(4, 5)]);
        assert_eq!(at(&p, "=>"), vec![(2, 21), (4, 5)]);
        assert_eq!(at(&read("{\n  if let present(x) = o { f(x) }\n}"), "null"), vec![(2, 3)]);
        let l = read("{\n  l: while let present(x) = q.pop() { f(x) }\n}");
        assert_eq!(at(&l, "loop"), vec![(2, 6)]);
        assert_eq!(at(&l, "break"), vec![(2, 6)]);
    }

    #[test]
    fn the_written_tree_keeps_the_test() {
        let src = "{\n  if let present(x) = o { f(x) }\n}";
        let written = crate::parse_written_from(src, "block").unwrap();
        let mut stack = vec![&written.root];
        let mut names = Vec::new();
        while let Some(n) = stack.pop() {
            names.push(n.name());
            for c in &n.children {
                if let Child::Node(k) = c {
                    stack.push(k);
                }
            }
        }
        assert!(names.contains(&"ifStmt") && !names.contains(&"matchExpr"));
    }

    #[test]
    fn a_list_literal_in_the_test_is_read_too() {
        let p = crate::parse_from("func f() {\n  if let present(x) = [1].first() {\n    g(x)\n  }\n}\n", "module").unwrap();
        let texts: Vec<&str> = p.toks.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"match"));
        assert_eq!(texts.iter().filter(|t| **t == super::super::lists::STANDARD_ALIAS).count(), 2);
        assert!(!texts.contains(&"["));
    }

    #[test]
    fn old_forms_are_unchanged() {
        for src in ["{\n  if c { f() } else if d { g() } else { h() }\n}", "{\n  while c { f() }\n}", "{\n  let v = if c { give 1 } else { give 2 }\n}"] {
            let p = read(src);
            let w = crate::parse_written_from(src, "block").unwrap();
            assert_eq!(p.toks.len(), w.toks.len(), "{src}");
        }
    }
}
