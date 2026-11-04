//! Snapshot assertions, the module-level rules (Language Reference 14, X-858): `expect value matches snapshot
//! "name"` names its snapshot with a plain literal of ASCII letters, digits, `-`, `_` and `.`, beginning with a letter
//! or digit; a name appears once in a module; and the assertion is refused in a `cases` table's body, a `property`
//! and an attached `examples` block, where every row or generated input would share one file (E-TST-003). The value's
//! type is the typer's rule (`Typer::snapshot_value`). The reference checker's twin is `checker/snapshots.py`; the
//! shared case table `tests/cases/testing/snapshots.json` holds both to the same records.

use std::collections::BTreeMap;

use fortis_diag::Json;
use fortis_syntax::lexer::Token;
use fortis_syntax::view::N;

use crate::decls::DeclChecker;

/// Every snapshot assertion of a module, in source order: its `expectStmt`, its name token, and the refused place
/// it is written in (`cases`, `property`, `examples`), if any.
pub fn assertions<'a>(module: N<'a>) -> Vec<(N<'a>, &'a Token, Option<&'static str>)> {
    fn walk<'a>(node: N<'a>, mut place: Option<&'static str>, out: &mut Vec<(N<'a>, &'a Token, Option<&'static str>)>) {
        match node.name() {
            "examplesBlock" => place = Some("examples"),
            "propertyDecl" if place.is_none() => place = Some("property"),
            "testDecl" if place.is_none() && node.direct_tokens().iter().any(|t| t.text == "cases") => place = Some("cases"),
            _ => {}
        }
        if node.name() == "expectStmt" {
            let ts = node.direct_tokens();
            if ts.len() >= 3 && ts[ts.len() - 3].text == "matches" && ts[ts.len() - 2].text == "snapshot" {
                out.push((node, ts[ts.len() - 1], place));
            }
        }
        for k in node.kids() {
            if let Some(n) = k.node() {
                walk(n, place, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(module, None, &mut out);
    out
}

/// The name a snapshot literal spells, or None when it is not a plain literal (an escape or interpolation).
pub fn literal_name(tok: &Token) -> Option<&str> {
    let body = tok.text.strip_prefix('"')?.strip_suffix('"')?;
    (!body.contains('\\') && !body.contains("${")).then_some(body)
}

fn place_words(place: &str) -> &'static str {
    match place {
        "cases" => "every row of a `cases` table would compare its text with one file",
        "property" => "every generated input of a `property` would compare its text with one file",
        _ => "an attached `examples` block shows its values beside the declaration, not in a snapshot file",
    }
}

/// The E-TST-003 records of one module.
pub fn records<'a>(dc: &mut DeclChecker<'a>, module: N<'a>) {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for (_, tok, place) in assertions(module) {
        let spelled = literal_name(tok);
        let reason = if let Some(place) = place {
            format!("a snapshot assertion is refused here: {} (14)", place_words(place))
        } else if !spelled.map_or(false, fortis_runtime::snapshot::valid_name) {
            "a snapshot name is a plain literal of ASCII letters, digits, `-`, `_` and `.`, beginning with a letter or digit (14)".to_string()
        } else if let Some(line) = seen.get(spelled.unwrap()) {
            format!("snapshot \"{}\" is already named at line {line}; each name appears once in a module (14)", spelled.unwrap())
        } else {
            seen.insert(spelled.unwrap().to_string(), tok.line);
            continue;
        };
        let name = spelled.unwrap_or(&tok.text).to_string();
        dc.rec("E-TST-003", reason.clone(), "LANG-14-07", Some(tok), Json::obj([("name", Json::str(name)), ("reason", Json::str(reason))]), "violated");
    }
}
