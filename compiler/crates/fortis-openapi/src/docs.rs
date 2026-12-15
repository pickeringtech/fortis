//! What the document reads from a module's text rather than from the typed IR: each declaration's documentation (the
//! run of `//` lines directly above it, its aspects included, LR 3.7) and where each declaration's first aspect is
//! written, the place of an `E-HTTP-006` record about its route. A declaration is keyed by its owner (`""` at the top
//! level, else the class, enum or model that holds it) and its name; an enum's variants and a class's or a model's
//! fields and methods are members.

use std::collections::HashMap;

use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::view::N;

/// The documentation and aspect positions of one module.
#[derive(Clone, Debug, Default)]
pub struct Docs {
    docs: HashMap<(String, String), String>,
    aspects: HashMap<(String, String), (usize, usize)>,
    /// each labelled argument of the declaration's aspects, as written: its label and its tokens' texts
    arguments: HashMap<(String, String), Vec<(String, Vec<String>)>>,
    /// where the declaration calls `ApiKeys.header`, in the order written
    key_calls: HashMap<(String, String), Vec<(usize, usize)>>,
}

/// Where a declaration's text calls `ApiKeys.header(`: the `ApiKeys` tokens' positions. The typed IR's lines are the
/// elaborated module's, which a head's kit lengthens, so a record about a call is placed by the text as written.
fn key_calls(n: N) -> Vec<(usize, usize)> {
    let toks: Vec<&Token> = n.tokens().into_iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
    // `ApiKeys.header` and `ApiKeys.scoped` (X-1417), counted together as `security::scan` counts them
    toks.windows(4).filter(|w| w[0].text == "ApiKeys" && w[1].text == "." && matches!(w[2].text.as_str(), "header" | "scoped") && w[3].text == "(").map(|w| (w[0].line, w[0].col)).collect()
}

/// The words a documentation tool reads as a fenced example's marker, never as documentation (LR 3.7, section 0).
const MARKERS: [&str; 4] = ["accept", "reject", "execute", "illustrative"];

fn is_marker(text: &str) -> bool {
    MARKERS.iter().any(|m| text == *m || text.strip_prefix(m).is_some_and(|rest| rest.starts_with(':')))
}

/// The comment lines directly above line `line` (1-based), without their `//` and markers, joined by line feeds.
fn doc_above(lines: &[&str], line: usize) -> String {
    let mut out = Vec::new();
    let mut l = line;
    while l > 1 {
        let Some(c) = lines.get(l - 2).map_or("", |s| s.trim()).strip_prefix("//") else { break };
        let c = c.trim();
        if !is_marker(c) {
            out.push(c.to_string());
        }
        l -= 1;
    }
    out.reverse();
    out.join("\n").trim().to_string()
}

fn first_line(n: N) -> Option<usize> {
    n.tokens().into_iter().find(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).map(|t| t.line)
}

/// The token after the first token whose text is `word`.
fn after<'a>(toks: &[&'a Token], word: &str) -> Option<&'a Token> {
    let at = toks.iter().position(|t| t.text == word)?;
    toks.get(at + 1).copied()
}

/// A method head's name: its `memberName`, which may be a keyword (LR 3.4).
fn method_name(head: N) -> Option<String> {
    head.child_node("memberName").and_then(|m| m.first_token()).or_else(|| after(&head.direct_tokens(), "func")).map(|t| t.text.clone())
}

/// A member's name: a field's, a method's, a constant's, an injected slot's or a model key's.
fn member_name(m: N) -> Option<String> {
    for kid in m.kids().into_iter().filter_map(|c| c.node()) {
        match kid.name() {
            "fieldDecl" => return kid.first_token().map(|t| t.text.clone()),
            "methodHead" => return method_name(kid),
            "constDecl" => return after(&kid.direct_tokens(), "const").map(|t| t.text.clone()),
            "injectDecl" => return kid.direct_tokens().into_iter().find(|t| t.kind == Kind::Lower).map(|t| t.text.clone()),
            "modelKey" => return after(&kid.direct_tokens(), "key").map(|t| t.text.clone()),
            "modelMethod" => return kid.child_node("methodHead").and_then(method_name),
            _ => {}
        }
    }
    None
}

/// The labelled arguments of one aspect use, `@get("/o", auth: A.Read)`: each label with its value's tokens.
fn labelled(aspect: N) -> Vec<(String, Vec<String>)> {
    let toks: Vec<&Token> = aspect.tokens().into_iter().filter(|t| !matches!(t.kind, Kind::Nl | Kind::Newline)).collect();
    let Some(open) = toks.iter().position(|t| t.text == "(") else { return vec![] };
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut piece: Vec<String> = Vec::new();
    let mut flush = |piece: &mut Vec<String>| {
        if piece.len() > 2 && piece[1] == ":" {
            out.push((piece[0].clone(), piece[2..].to_vec()));
        }
        piece.clear();
    };
    for t in &toks[open + 1..] {
        match t.text.as_str() {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" if depth == 0 => break,
            ")" | "}" | "]" => depth -= 1,
            "," if depth == 0 => {
                flush(&mut piece);
                continue;
            }
            _ => {}
        }
        piece.push(t.text.clone());
    }
    flush(&mut piece);
    out
}

impl Docs {
    /// Read a module's text; a text that does not parse has none (the check before the document refuses it).
    pub fn read(text: &str) -> Docs {
        let mut docs = Docs::default();
        let Ok(parsed) = fortis_syntax::parse_written(text) else { return docs };
        let lines: Vec<&str> = text.split('\n').collect();
        let root = N::new(&parsed.root, &parsed.toks);
        for decl in root.child_nodes("declaration") {
            let Some(inner) = decl.kids().into_iter().filter_map(|c| c.node()).find(|n| n.name() != "aspectUse" && n.name() != "examplesBlock") else { continue };
            let toks = inner.direct_tokens();
            let name = match inner.name() {
                "funcDecl" => inner.child_node("funcHead").and_then(|h| after(&h.direct_tokens(), "func")),
                "headBlock" => toks.iter().copied().find(|t| t.kind == Kind::Upper).or_else(|| toks.get(1).copied()),
                "constDecl" => after(&toks, "const"),
                _ => toks.iter().copied().find(|t| t.kind == Kind::Upper),
            };
            let Some(name) = name.map(|t| t.text.clone()) else { continue };
            docs.put("", &name, decl, &decl.child_nodes("aspectUse"), &lines);
            if !matches!(inner.name(), "classDecl" | "enumDecl" | "headBlock") {
                continue;
            }
            for member in inner.walk() {
                match member.name() {
                    "classMember" | "modelMember" => {
                        if let Some(m) = member_name(member) {
                            let mut aspects = member.child_nodes("aspectUse");
                            if let Some(method) = member.child_node("modelMethod") {
                                aspects.extend(method.child_nodes("aspectUse"));
                            }
                            docs.put(&name, &m, member, &aspects, &lines);
                        }
                    }
                    "variant" => {
                        if let Some(t) = member.first_token() {
                            docs.put(&name, &t.text.clone(), member, &[], &lines);
                        }
                    }
                    _ => {}
                }
            }
        }
        docs
    }

    fn put(&mut self, owner: &str, name: &str, node: N, aspects: &[N], lines: &[&str]) {
        let key = (owner.to_string(), name.to_string());
        if let Some(line) = first_line(node) {
            let doc = doc_above(lines, line);
            if !doc.is_empty() {
                self.docs.entry(key.clone()).or_insert(doc);
            }
        }
        if let Some(t) = aspects.first().and_then(|a| a.first_token()) {
            self.aspects.entry(key.clone()).or_insert((t.line, t.col));
        }
        let args: Vec<(String, Vec<String>)> = aspects.iter().flat_map(|a| labelled(*a)).collect();
        if !args.is_empty() {
            self.arguments.entry(key.clone()).or_insert(args);
        }
        let calls = key_calls(node);
        if !calls.is_empty() {
            self.key_calls.entry(key).or_insert(calls);
        }
    }

    /// Where the declaration's `n`th call of `ApiKeys.header` is written.
    pub fn key_call(&self, owner: &str, name: &str, n: usize) -> Option<(usize, usize)> {
        self.key_calls.get(&(owner.to_string(), name.to_string())).and_then(|c| c.get(n)).copied()
    }

    /// The labelled arguments of a declaration's aspects, as written (`auth`, `limits`), first aspect first.
    pub fn arguments(&self, owner: &str, name: &str) -> Vec<(String, Vec<String>)> {
        self.arguments.get(&(owner.to_string(), name.to_string())).cloned().unwrap_or_default()
    }

    /// The documentation of a declaration (owner `""`) or a member.
    pub fn doc(&self, owner: &str, name: &str) -> Option<&str> {
        self.docs.get(&(owner.to_string(), name.to_string())).map(String::as_str)
    }

    /// Where the declaration's first aspect is written: (line, column).
    pub fn aspect(&self, owner: &str, name: &str) -> Option<(usize, usize)> {
        self.aspects.get(&(owner.to_string(), name.to_string())).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::Docs;

    #[test]
    fn the_run_above_a_declaration_and_its_aspects_is_its_documentation() {
        let src = "// accept\n\n// An order.\n// Placed once.\nexport class Order {\n  // its key\n  export id: Int\n\n  // Looks one up.\n  @get(\"/o/{id}\")\n  export PublicApi func find(self, id: Int) Int => id\n}\n\n// The states.\nenum State {\n  // not yet\n  Open\n  Shut\n}\n\n// reject: E-TYP-001\n// Ships it.\n@post(\"/ship\")\nexport PublicApi func ship() Int => 1\n\nfunc plain() Int => 1\n";
        let d = Docs::read(src);
        assert_eq!(d.doc("", "Order"), Some("An order.\nPlaced once."));
        assert_eq!(d.doc("Order", "id"), Some("its key"));
        assert_eq!(d.doc("Order", "find"), Some("Looks one up."));
        assert_eq!(d.aspect("Order", "find"), Some((10, 3)));
        assert_eq!(d.doc("", "State"), Some("The states."));
        assert_eq!(d.doc("State", "Open"), Some("not yet"));
        assert_eq!(d.doc("State", "Shut"), None);
        assert_eq!(d.doc("", "ship"), Some("Ships it."));
        assert_eq!(d.aspect("", "ship"), Some((23, 1)));
        assert_eq!(d.doc("", "plain"), None);
        let src = "class B {\n  @get(\"/b\", auth: Access.Read, limits: { timeout: 5s, rate: { requests: 5, per: 1min } })\n  export PublicApi func b(self) Int => 1\n}\n";
        let d = Docs::read(src);
        let args = d.arguments("B", "b");
        assert_eq!(args[0], ("auth".to_string(), vec!["Access".to_string(), ".".to_string(), "Read".to_string()]));
        assert_eq!(args[1].0, "limits");
        assert_eq!(args[1].1.join(" "), "{ timeout : 5s , rate : { requests : 5 , per : 1min } }");
    }
}
