//! The document outline (`textDocument/documentSymbol`): `fortis view --decls`'s declarations (fortis-view), each
//! class's, interface's and mixin's members under it.

use fortis_diag::Json;

use crate::text::{lsp_pos, Encoding, Range};

/// LSP's `SymbolKind` for a declaration kind of `fortis view --decls`.
pub fn symbol_kind(kind: &str) -> i64 {
    match kind {
        "class" | "mixin" => 5,
        "method" | "extension" => 6,
        "enum" => 10,
        "interface" | "contract" => 11,
        "func" | "aspect" | "test" | "property" => 12,
        "const" => 14,
        "error" => 23,
        "observation" => 24,
        "convert" => 25,
        "type" => 26,
        // `implement`, `extend` and any kind added later
        _ => 3,
    }
}

/// The outline of a module's text: one `DocumentSymbol` per declaration, with members as children. A text that
/// does not parse has none.
pub fn symbols(text: &str, enc: Encoding) -> Json {
    let Some(src) = fortis_view::parse(text) else { return Json::Arr(vec![]) };
    let decls = fortis_view::declarations(text, &src);
    let lines: Vec<&str> = text.split('\n').collect();
    let symbol = |d: &fortis_view::Decl| {
        let last = lines.get(d.end_line.max(1) - 1).map_or(0, |l| l.chars().count());
        let range = Range { start: lsp_pos(text, d.start_line, 1, enc), end: lsp_pos(text, d.end_line, last + 1, enc) };
        // the name's own range, which must lie within the declaration's
        let start = lsp_pos(text, d.line, d.col, enc);
        let end = lsp_pos(text, d.line, d.col + d.name.chars().count(), enc);
        let inside = range.start <= start && end <= range.end;
        let selection = if inside { Range { start, end } } else { Range { start: range.start, end: range.start } };
        vec![
            ("name", Json::str(&d.name)),
            ("detail", Json::str(&d.head)),
            ("kind", Json::Int(symbol_kind(&d.kind))),
            ("range", range.json()),
            ("selectionRange", selection.json()),
        ]
    };
    // a member lies within its owner's lines, and follows it in source order
    struct Top<'d> {
        decl: &'d fortis_view::Decl,
        children: Vec<Json>,
    }
    let mut out: Vec<Top> = Vec::new();
    for d in &decls {
        let owner = d.member_of.as_ref().and_then(|o| {
            out.iter().rposition(|t| t.decl.name == *o && t.decl.start_line <= d.line && d.line <= t.decl.end_line)
        });
        match owner {
            Some(i) => out[i].children.push(Json::obj(symbol(d))),
            None => out.push(Top { decl: d, children: vec![] }),
        }
    }
    Json::Arr(
        out.into_iter()
            .map(|t| {
                let mut fields = symbol(t.decl);
                fields.push(("children", Json::Arr(t.children)));
                Json::obj(fields)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(j: &Json) -> Vec<String> {
        j.as_arr().unwrap().iter().map(|s| s.get("name").and_then(Json::as_str).unwrap().to_string()).collect()
    }

    #[test]
    fn declarations_with_members_under_their_owner() {
        let text = "// A cart.\nexport class Cart {\n  export total: Int\n\n  export pure func count(self) Int => self.total\n}\n\npure func free(n: Int) Int => n\n\ntest \"free\" {\n  expect free(1) == 1\n}\n";
        let out = symbols(text, Encoding::Utf16);
        assert_eq!(names(&out), ["Cart", "free", "\"free\""]);
        let cart = &out.as_arr().unwrap()[0];
        assert_eq!(cart.get("kind"), Some(&Json::Int(5)));
        assert_eq!(names(cart.get("children").unwrap()), ["count"]);
        let count = &cart.get("children").unwrap().as_arr().unwrap()[0];
        assert_eq!(count.get("kind"), Some(&Json::Int(6)));
        // the class's range covers its lines; the method's name is its selection
        let range = Range::from_json(cart.get("range").unwrap()).unwrap();
        assert_eq!((range.start.line, range.end.line), (1, 5));
        let sel = Range::from_json(count.get("selectionRange").unwrap()).unwrap();
        assert_eq!((sel.start.line, sel.start.character, sel.end.character), (4, 19, 24));
        let free = &out.as_arr().unwrap()[1];
        assert_eq!(free.get("kind"), Some(&Json::Int(12)));
        assert_eq!(free.get("detail").and_then(Json::as_str), Some("pure func free(n: Int) Int"));
    }

    /// D-2621 (X-1403, LR 9.9): an `extend` block is a symbol named by its target, as `fortis view` names it, with
    /// its extension methods under it, each a method with its head as its detail.
    #[test]
    fn extension_methods_under_their_block() {
        let text = "extend Int<1..9999> {\n  export pure func isLeapYear(self) Bool => self % 4 == 0\n}\n";
        let out = symbols(text, Encoding::Utf16);
        assert_eq!(names(&out), ["Int"]);
        let block = &out.as_arr().unwrap()[0];
        assert_eq!(block.get("detail").and_then(Json::as_str), Some("extend Int<1..9999>"));
        assert_eq!(names(block.get("children").unwrap()), ["isLeapYear"]);
        let member = &block.get("children").unwrap().as_arr().unwrap()[0];
        assert_eq!(member.get("kind"), Some(&Json::Int(6)));
        assert_eq!(member.get("detail").and_then(Json::as_str), Some("pure func isLeapYear(self) Bool"));
    }

    #[test]
    fn a_text_that_does_not_parse_has_no_outline() {
        assert_eq!(symbols("func (\n", Encoding::Utf16), Json::Arr(vec![]));
    }

    #[test]
    fn every_kind_has_a_symbol_kind() {
        for (kind, n) in [("func", 12), ("method", 6), ("class", 5), ("enum", 10), ("error", 23), ("interface", 11), ("type", 26), ("const", 14), ("implement", 3), ("extend", 3), ("extension", 6), ("convert", 25), ("observation", 24)] {
            assert_eq!(symbol_kind(kind), n, "{kind}");
        }
    }
}
