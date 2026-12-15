//! List literals (LR 6.2, X-1379): `[a, move b]` where an expression begins is `List.of(a, move b)`. The parser reads
//! a literal as a `listLit` node (a `constListLit` in a constant), which the view and `fortisc parse` keep as written
//! (`parse_written`), as the formatter's layout of tokens does. Everything that judges or runs a program reads the
//! call the literal means: its tokens are written again with `[` as `$prelude . List . of (` and `]` as `)`, at the
//! bracket's place, so that the call is the standard `List`'s whatever the module names `List`, and parsed afresh. The
//! checkers and every backend see exactly what `List.of` gives, its type, markers, effects, allocation and records. The
//! reference does the same (conformance/tools/parser.py `list_literals`).
//!
//! Map literals (LR 6.2, X-1415): `[k: v, j: w]` is `Map.of((k, v), (j, w))` and `[:]` is `Map.of()`, of the standard
//! `Map`. The same node holds them, its first element's `:` deciding; each entry's `:` is written `,` and the entry
//! put in parentheses, so `Map.of`'s rules see each key at its own tokens.

use std::collections::BTreeMap;

use crate::iflets::Piece;
use crate::lexer::{Kind, Token};
use crate::runtime::Parser;
use crate::tree::{Child, Node, Parsed};

/// The rules of a list literal: in an expression, and in a constant expression.
pub const LIST_LITERALS: [&str; 2] = ["listLit", "constListLit"];

/// The module alias under which a literal's call names the standard `List`, whatever the module declares or imports as
/// `List` (the owner's decision of 9 December 2026): `$` begins no name a source can write (LR 3.1), so no declaration,
/// binding or import of the module can take or hide it. A module that needs it imports `fortis.prelude` under it, an
/// import the source does not write and the unused-import lint does not judge (fortis-names `resolver`).
pub const STANDARD_ALIAS: &str = fortis_diag::STANDARD_ALIAS;
pub const STANDARD_MODULE: [&str; 2] = ["fortis", "prelude"];

/// The part a token plays in a list or map literal (LR 6.2, X-1379, X-1415): a list's `[` and `]`; a map literal's `[`
/// (`[:]`'s `Empty` one, whose `Drop` `:` is no token of the call), each `Entry` `:` between a key and its value, each
/// `Next` `,` between two entries, a `Last` `,` after the last entry, and its `End` `]` (a `Close` one after a `Last`
/// `,` or in `[:]`). A `Key` is a key written as one lower-case name, a token of the call as written, which the reading
/// marks (`Token.rewritten`) so that an `E-NAM-001` for it says that a key is a value (X-1415 rule 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Key,
    Open,
    Close,
    Map,
    Empty,
    Drop,
    Entry,
    Next,
    Last,
    End,
}

impl Part {
    /// The tokens of the call this part is written as, each at the part's place.
    fn call(self) -> &'static [(Kind, &'static str)] {
        match self {
            Part::Open => &[(Kind::Lower, STANDARD_ALIAS), (Kind::Punct, "."), (Kind::Upper, "List"), (Kind::Punct, "."), (Kind::Lower, "of"), (Kind::Punct, "(")],
            Part::Map => &[(Kind::Lower, STANDARD_ALIAS), (Kind::Punct, "."), (Kind::Upper, "Map"), (Kind::Punct, "."), (Kind::Lower, "of"), (Kind::Punct, "("), (Kind::Punct, "(")],
            Part::Empty => &[(Kind::Lower, STANDARD_ALIAS), (Kind::Punct, "."), (Kind::Upper, "Map"), (Kind::Punct, "."), (Kind::Lower, "of"), (Kind::Punct, "(")],
            Part::Drop | Part::Key => &[],
            Part::Entry => &[(Kind::Punct, ",")],
            Part::Next => &[(Kind::Punct, ")"), (Kind::Punct, ","), (Kind::Punct, "(")],
            Part::Last => &[(Kind::Punct, ")"), (Kind::Punct, ",")],
            Part::End => &[(Kind::Punct, ")"), (Kind::Punct, ")")],
            Part::Close => &[(Kind::Punct, ")")],
        }
    }
}

/// The token of a node that is one token under single-child nodes, or None.
fn lone_token(mut node: &Node) -> Option<usize> {
    loop {
        match node.children.as_slice() {
            [Child::Tok(i)] => return Some(*i),
            [Child::Node(k)] => node = k,
            _ => return None,
        }
    }
}

/// The tokens of every list and map literal under `node`, at any depth, each with the part it plays (`Part`).
pub fn brackets(node: &Node, toks: &[Token], out: &mut BTreeMap<usize, Part>) {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if LIST_LITERALS.contains(&n.name()) {
            if let (Some(Child::Tok(open)), Some(Child::Tok(close))) = (n.children.first(), n.children.last()) {
                let inner = &n.children[1..n.children.len() - 1];
                let colon = |c: &Child| matches!(c, Child::Tok(i) if toks[*i].text == ":");
                if !inner.iter().any(colon) {
                    out.insert(*open, Part::Open);
                    out.insert(*close, Part::Close);
                } else if inner.len() == 1 {
                    out.insert(*open, Part::Empty);
                    if let Child::Tok(i) = inner[0] {
                        out.insert(i, Part::Drop);
                    }
                    out.insert(*close, Part::Close);
                } else {
                    out.insert(*open, Part::Map);
                    let mut trailing = false;
                    for (k, c) in inner.iter().enumerate() {
                        if let Child::Tok(i) = c {
                            match toks[*i].text.as_str() {
                                ":" => {
                                    out.insert(*i, Part::Entry);
                                    if let Some(Child::Node(key)) = k.checked_sub(1).map(|j| &inner[j]) {
                                        if let Some(t) = lone_token(key) {
                                            if toks[t].kind == Kind::Lower {
                                                out.insert(t, Part::Key);
                                            }
                                        }
                                    }
                                }
                                "," if k + 1 == inner.len() => {
                                    out.insert(*i, Part::Last);
                                    trailing = true;
                                }
                                "," => {
                                    out.insert(*i, Part::Next);
                                }
                                _ => {}
                            }
                        }
                    }
                    out.insert(*close, if trailing { Part::Close } else { Part::End });
                }
            }
        }
        for c in &n.children {
            if let Child::Node(k) = c {
                stack.push(k);
            }
        }
    }
}

/// The tokens with each list literal written as the call it means, `[` as `$prelude . List . of (` and `]` as `)`, and
/// each map literal as `$prelude . Map . of ( ( k , v ) , ( k , v ) )` (X-1415), every new token at its part's place, so
/// a record about the call is at the literal's `[` and one about an entry at the entry.
pub fn call_tokens(toks: Vec<Token>, found: &BTreeMap<usize, Part>) -> Vec<Token> {
    let pieces = (0..toks.len()).map(Piece::Written).collect();
    reading_tokens(&toks, pieces, found)
}

/// The tokens of a reading (`iflets::order`, or every written token in order) with each list and map literal written
/// as the call it means (`call_tokens`).
pub fn reading_tokens(toks: &[Token], pieces: Vec<Piece>, found: &BTreeMap<usize, Part>) -> Vec<Token> {
    let mut out = Vec::with_capacity(pieces.len() + 6 * found.len());
    for piece in pieces {
        let i = match piece {
            Piece::Written(i) => i,
            Piece::New(t) => {
                out.push(t);
                continue;
            }
        };
        let t = &toks[i];
        match found.get(&i) {
            Some(Part::Key) => {
                let mut n = t.clone();
                n.rewritten = "map key";
                out.push(n);
            }
            Some(part) => {
                for (kind, text) in part.call() {
                    let mut n = Token::new(*kind, text, t.line, t.col);
                    n.generated = t.generated;
                    out.push(n);
                }
            }
            None => out.push(t.clone()),
        }
    }
    out
}

/// Whether a module's scope needs the standard alias: it holds a list literal, or a `[` where an expression is parsed
/// apart and read in the module's scope, a string's, template's or fenced block's hole or a kit head's body.
pub fn needs_standard_alias(root: &Node, toks: &[Token], found: &BTreeMap<usize, Part>) -> bool {
    if !found.is_empty() {
        return true;
    }
    let in_hole = |t: &Token| match t.kind {
        Kind::Str => t.interps.iter().any(|(src, _, _)| src.contains('[')),
        Kind::Template | Kind::Block => t.text.find("${").is_some_and(|at| t.text[at..].contains('[')),
        _ => false,
    };
    if toks.iter().any(in_hole) {
        return true;
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.name() == "headBody" && n.children.iter().any(|c| matches!(c, Child::Tok(i) if toks[*i].text == "[")) {
            return true;
        }
        for c in &n.children {
            if let Child::Node(k) = c {
                stack.push(k);
            }
        }
    }
    false
}

/// A module's tokens with `import fortis.prelude as $prelude` first, at the module's first place.
pub fn with_standard_import(toks: Vec<Token>) -> Vec<Token> {
    let at = toks.iter().take_while(|t| t.kind == Kind::Nl).count();
    let words = [(Kind::Kw, "import"), (Kind::Lower, STANDARD_MODULE[0]), (Kind::Punct, "."), (Kind::Lower, STANDARD_MODULE[1]), (Kind::Kw, "as"), (Kind::Lower, STANDARD_ALIAS), (Kind::Nl, "\n")];
    let mut out = Vec::with_capacity(toks.len() + words.len());
    let mut rest = toks.into_iter();
    out.extend(rest.by_ref().take(at));
    out.extend(words.iter().map(|(kind, text)| Token::new(*kind, text, 1, 1)));
    out.extend(rest);
    out
}

/// `parsed` (parsed from `start`) with its list literals read as calls of the standard `List`, and its `if let` and
/// `while let` tests as the matches they mean (`iflets`; LR 5.2, 5.3, X-1414); unchanged when it has none. A module that
/// needs the standard alias imports it first (`needs_standard_alias`). A literal is a primary expression or a constant
/// term, and so is the call, and an `if let` a statement or a primary expression, and so is the match, so the written
/// tokens always parse; were they not to, the tree as written is kept. conformance/tools/parser.py's `list_literals`
/// is the same reading.
pub fn read(parsed: Parsed, start: &str) -> Parsed {
    let mut found = BTreeMap::new();
    brackets(&parsed.root, &parsed.toks, &mut found);
    let lets = crate::iflets::nodes(&parsed.root, &parsed.toks);
    let importing = start == "module" && needs_standard_alias(&parsed.root, &parsed.toks, &found);
    if found.is_empty() && lets.is_empty() && !importing {
        return parsed;
    }
    let pieces = if lets.is_empty() { (0..parsed.toks.len()).map(Piece::Written).collect() } else { crate::iflets::order(&parsed.toks, &lets) };
    let mut toks = reading_tokens(&parsed.toks, pieces, &found);
    if importing {
        toks = with_standard_import(toks);
    }
    match Parser::new(&toks).parse(start) {
        Ok((root, _, _)) => Parsed { toks, root },
        Err(_) => parsed,
    }
}

#[cfg(test)]
mod tests {
    use crate::tree::{Child, Node, Parsed};

    /// The tree's rule names and token texts, without places.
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

    fn tree(src: &str, start: &str, written: bool) -> String {
        let p = if written { crate::parse_written_from(src, start) } else { crate::parse_from(src, start) }.unwrap();
        let mut out = String::new();
        shape(&p.root, &p, &mut out);
        out
    }

    /// The tree of `src` written with the module alias `p` for the standard one, which no source can write.
    fn standard(src: &str, start: &str) -> String {
        tree(src, start, true).replace("(p . ", "($prelude . ").replace("as p )", "as $prelude )")
    }

    #[test]
    fn a_literal_reads_as_the_call_it_means() {
        assert_eq!(tree("[1, move a, [2],]", "expr", false), standard("p.List.of(1, move a, p.List.of(2),)", "expr"));
        assert_eq!(tree("[]", "expr", false), standard("p.List.of()", "expr"));
        assert_eq!(tree("const xs: List[Int] = [1, 2]\n", "module", false), standard("import fortis.prelude as p\nconst xs: List[Int] = p.List.of(1, 2)\n", "module"));
    }

    #[test]
    fn the_call_is_the_standard_lists_whatever_the_module_names_list() {
        let own = "class List {\n  n: Int\n}\nfunc f() Int => [1].count()\n";
        assert_eq!(tree(own, "module", false), standard("import fortis.prelude as p\nclass List {\n  n: Int\n}\nfunc f() Int => p.List.of(1).count()\n", "module"));
        // a module whose only literal is in a string's hole imports the alias the hole's call names; one without none
        assert!(tree("func f() String => \"${[1].count()}\"\n", "module", false).contains("as $prelude"));
        assert!(!tree("func f(xs: List[Int]) Int => xs[0]\n", "module", false).contains("$prelude"));
        // a `[` in a string's text, outside its holes, is no literal: the module is read as written (D-2531)
        assert!(!tree("func f() String => \"[1] ${2}\"\n", "module", false).contains("$prelude"));
    }

    #[test]
    fn a_map_literal_reads_as_the_call_it_means() {
        // X-1415: `[k: v, …]` is `Map.of((k, v), …)` and `[:]` is `Map.of()`, of the standard `Map`
        assert_eq!(tree("[\"a\": 1, \"b\": move x,]", "expr", false), standard("p.Map.of((\"a\", 1), (\"b\", move x),)", "expr"));
        assert_eq!(tree("[\"a\": 1, \"b\": 2]", "expr", false), standard("p.Map.of((\"a\", 1), (\"b\", 2))", "expr"));
        assert_eq!(tree("[:]", "expr", false), standard("p.Map.of()", "expr"));
        assert_eq!(tree("[1: [\"a\": 1], 2: [:]]", "expr", false), standard("p.Map.of((1, p.Map.of((\"a\", 1))), (2, p.Map.of()))", "expr"));
        assert_eq!(tree("[[1]: 2]", "expr", false), standard("p.Map.of((p.List.of(1), 2))", "expr"));
        assert_eq!(tree("const m: Map[String, Int] = [\"a\": 1]\n", "module", false),
            standard("import fortis.prelude as p\nconst m: Map[String, Int] = p.Map.of((\"a\", 1))\n", "module"));
        assert!(tree("[\"a\": 1]", "expr", true).contains("listLit("));
    }

    #[test]
    fn a_literal_mixes_no_kinds() {
        for src in ["[1, 2: 3]", "[1: 2, 3]", "[: 1]", "[1:]"] {
            assert!(crate::parse_written_from(src, "expr").is_err(), "{src}");
        }
    }

    #[test]
    fn a_map_literal_entry_is_at_its_tokens() {
        let src = "{\n  let m = [\n    1: 2,\n  ]\n}\n";
        let p = crate::parse_from(src, "block").unwrap();
        let found: Vec<(&str, u32, u32)> = p.toks.iter().filter(|t| matches!(t.text.as_str(), "of" | "(" | ")" | ",")).map(|t| (t.text.as_str(), t.line as u32, t.col as u32)).collect();
        assert_eq!(found, vec![("of", 2, 11), ("(", 2, 11), ("(", 2, 11), (",", 3, 6), (")", 3, 9), (",", 3, 9), (")", 4, 3)]);
    }

    #[test]
    fn the_written_tree_keeps_the_literal() {
        assert!(tree("[1, 2,]", "expr", true).contains("listLit("));
        assert!(!tree("[1, 2,]", "expr", false).contains("listLit("));
        assert!(tree("const xs: List[Int] = [1, 2]\n", "module", true).contains("constListLit("));
    }

    #[test]
    fn a_record_never_shows_the_alias() {
        use fortis_diag::{Json, Record};
        let alias = super::STANDARD_ALIAS;
        let r = Record::new("E-TYP-010", format!("the range `{alias}.List.of(1)..9`"), "LANG-05-03", "a.ft", 1, 1,
            Json::obj([("primary_span", Json::str(format!("{alias} . List . of ("))), ("expected_type", Json::str(alias))]));
        assert_eq!(r.message, "the range `List.of(1)..9`");
        assert_eq!(r.fields.get("primary_span").and_then(Json::as_str), Some("List . of ("));
        assert_eq!(r.fields.get("expected_type").and_then(Json::as_str), Some("List"));
    }

    #[test]
    fn a_bracket_after_an_operand_is_an_index() {
        assert!(!tree("xs[0]", "expr", true).contains("listLit("));
        assert_eq!(tree("[xs[0]][0]", "expr", true).matches("listLit(").count(), 1);
    }

    #[test]
    fn the_call_is_at_the_brackets() {
        let src = "{\n  let xs: List[Int] = [\n    1,\n  ]\n}\n";
        let written = crate::parse_written_from(src, "block").unwrap();
        let open = written.toks.iter().filter(|t| t.text == "[").nth(1).map(|t| (t.line, t.col)).unwrap();
        let p = crate::parse_from(src, "block").unwrap();
        let at = |text: &str| p.toks.iter().filter(|t| t.text == text).map(|t| (t.line, t.col)).collect::<Vec<_>>();
        assert_eq!(at("of"), vec![open]);
        assert_eq!(at(")"), vec![(4, 3)]);
    }
}
