//! The keys of `Map.of`, `OrderedMap.of` and `Set.of` that the checker can see (LR 6.7; X-1160, X-1400).
//!
//! A key the checker can see is an integer literal (with or without a leading `-`), a text literal with no escape and
//! no interpolation, `true` or `false`, a `const` whose initialiser is one of these, or an enum variant without a
//! payload named with its type (`Status.Active`) or bare where the key type is that enum (`Active`; D-2584). Two such keys are the same key when their values are equal: integers
//! by value, text by its scalars. checker/known_keys.py judges them the same way.

use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::{C, N};

/// Whether `operation` is one whose arguments are judged, and whether each argument is a `(key, value)` entry (a map)
/// or the key itself (a set).
pub fn builder(operation: &str) -> Option<bool> {
    match operation {
        "Map.of" | "OrderedMap.of" => Some(true),
        "Set.of" => Some(false),
        _ => None,
    }
}

/// The expression under single-child wrappers and parentheses.
pub fn peel(mut node: N<'_>) -> N<'_> {
    loop {
        let kids = node.kids();
        if kids.len() == 1 {
            if let C::N(m) = kids[0] {
                node = m;
                continue;
            }
        }
        if node.name() == "primaryExpr" && kids.len() == 3 && kids[0].text_is("(") && kids[2].text_is(")") {
            if let C::N(m) = kids[1] {
                node = m;
                continue;
            }
        }
        return node;
    }
}

/// The first element of an argument written as a tuple literal, or None. In a constant, a tuple of constants
/// (`constTerm`, 5.1; X-1415) is one.
pub fn entry_key(arg: N<'_>) -> Option<N<'_>> {
    let e = peel(arg);
    let kids = e.kids();
    if e.name() == "constTerm" && kids.len() > 3 && kids[0].text_is("(") {
        return e.child_nodes("constExpr").into_iter().next();
    }
    if e.name() != "tupleLit" {
        return None;
    }
    kids.into_iter().find_map(|c| c.node())
}

fn integer(text: &str) -> Option<i128> {
    let digits: String = text.chars().filter(|c| *c != '_').collect();
    let (radix, body) = match digits.get(..2) {
        Some("0x") | Some("0X") => (16, &digits[2..]),
        Some("0b") | Some("0B") => (2, &digits[2..]),
        Some("0o") | Some("0O") => (8, &digits[2..]),
        _ => (10, &digits[..]),
    };
    if body.is_empty() || (radix == 10 && !body.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    i128::from_str_radix(body, radix).ok()
}

/// The canonical value of a key written as these tokens, or None when the checker cannot see it. `konst(name)` gives
/// the initialiser tokens of a `const` of that name; `variant(parts)` gives the canonical name of a payload-free enum
/// variant written as `Variant` (bare, resolved by the key type), `Type.Variant` or `alias.Type.Variant`.
pub fn key_of_tokens(
    ts: &[&Token],
    konst: &dyn Fn(&str) -> Option<Vec<Token>>,
    variant: &dyn Fn(&[&str]) -> Option<String>,
    seen: &[String],
) -> Option<String> {
    let ts: Vec<&Token> = ts.iter().copied().filter(|t| t.kind != Kind::Nl && t.kind != Kind::Newline).collect();
    let follow = |key: String| -> Option<String> {
        if seen.contains(&key) {
            return None;
        }
        let init = konst(&key)?;
        let refs: Vec<&Token> = init.iter().collect();
        let mut seen2 = seen.to_vec();
        seen2.push(key);
        key_of_tokens(&refs, konst, variant, &seen2)
    };
    match ts.as_slice() {
        [t] if t.kind == Kind::Int => integer(&t.text).map(|v| format!("int:{v}")),
        [t] if t.kind == Kind::Kw && (t.text == "true" || t.text == "false") => Some(format!("bool:{}", t.text)),
        [t] if t.kind == Kind::Str && t.text.starts_with('"') && !t.text.starts_with("\"\"\"") && t.text.len() >= 2 => {
            let body = &t.text[1..t.text.len() - 1];
            if body.contains('\\') || body.contains("${") {
                None
            } else {
                Some(format!("text:{body}"))
            }
        }
        [t] if t.kind == Kind::Lower => follow(t.text.clone()),
        // a bare variant, resolved by the key type (D-2584)
        [t] if t.kind == Kind::Upper => variant(&[t.text.as_str()]).map(|v| format!("variant:{v}")),
        [m, t] if m.text == "-" && t.kind == Kind::Int => integer(&t.text).map(|v| format!("int:{}", -v)),
        [a, d, b] if d.text == "." && a.kind == Kind::Lower && b.kind == Kind::Lower => follow(format!("{}.{}", a.text, b.text)),
        _ if (ts.len() == 3 || ts.len() == 5)
            && ts.iter().skip(1).step_by(2).all(|t| t.text == ".")
            && ts.iter().step_by(2).all(|t| t.kind == Kind::Upper || t.kind == Kind::Lower) =>
        {
            let parts: Vec<&str> = ts.iter().step_by(2).map(|t| t.text.as_str()).collect();
            variant(&parts).map(|v| format!("variant:{v}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(kind: Kind, text: &str) -> Token {
        Token::new(kind, text, 1, 1)
    }

    fn key(ts: &[Token]) -> Option<String> {
        let refs: Vec<&Token> = ts.iter().collect();
        let konst = |name: &str| (name == "gbp").then(|| vec![tok(Kind::Str, "\"GBP\"")]);
        let variant = |parts: &[&str]| (parts == ["Status", "Active"] || parts == ["Active"]).then(|| "Status.Active".to_string());
        key_of_tokens(&refs, &konst, &variant, &[])
    }

    #[test]
    fn literals_constants_and_variants_are_seen() {
        assert_eq!(key(&[tok(Kind::Int, "0x1_0")]), Some("int:16".into()));
        assert_eq!(key(&[tok(Kind::Punct, "-"), tok(Kind::Int, "3")]), Some("int:-3".into()));
        assert_eq!(key(&[tok(Kind::Kw, "true")]), Some("bool:true".into()));
        assert_eq!(key(&[tok(Kind::Str, "\"GBP\"")]), key(&[tok(Kind::Lower, "gbp")]));
        assert_eq!(key(&[tok(Kind::Upper, "Status"), tok(Kind::Punct, "."), tok(Kind::Upper, "Active")]), Some("variant:Status.Active".into()));
        assert_eq!(key(&[tok(Kind::Upper, "Active")]), Some("variant:Status.Active".into()));
    }

    #[test]
    fn computed_and_escaped_keys_are_not_seen() {
        assert_eq!(key(&[tok(Kind::Lower, "id")]), None);
        assert_eq!(key(&[tok(Kind::Str, "\"a\\u{62}\"")]), None);
        assert_eq!(key(&[tok(Kind::Str, "\"${x}\"")]), None);
        assert_eq!(key(&[tok(Kind::Upper, "Status"), tok(Kind::Punct, "."), tok(Kind::Upper, "Other")]), None);
        assert_eq!(key(&[tok(Kind::Int, "1"), tok(Kind::Punct, "+"), tok(Kind::Int, "1")]), None);
    }
}
