//! The v0.0.2 rewrite of old forms (X-345): `fortis fmt` drops what the reader can already see, a `Void` return
//! type, an `editable` receiver marker the binding already shows, and the `move` of `return move local`
//! (fortis_types::redundant). The old forms stay accepted; this turns them into the new ones.
//!
//! The rewrite is checked before it is kept: the result must parse, check with the same records (code and line),
//! and leave nothing more to drop. A rewrite that would change the check is a formatter defect, never a changed
//! program.

use fortis_types::redundant::{self, Deletion, Unit};

use crate::FormatError;

/// The source with its old forms rewritten, and what was dropped, for a module checked as `unit` says: the markers of a
/// package module whose imports do not resolve alone are found, and the rewrite verified, in its package.
/// With the number of proved handlers it dropped (`drop_proved_counted`), which `fortis fmt` counts among its rewrites
/// into the reading forms: they keep the program's meaning but not its tree (X-1402).
pub fn rewrite_in_counted(src: &str, unit: Unit) -> Result<(String, Vec<Deletion>, usize), FormatError> {
    let (dropped, proved) = drop_proved_counted(src, unit)?;
    let src = dropped.as_str();
    let Ok(parsed) = fortis_syntax::parse_module(src) else { return Ok((src.to_string(), vec![], proved)) };
    let mut dels = redundant::void_returns(&parsed);
    let (records, markers) = redundant::redundant_markers_in(&parsed, src, unit);
    dels.extend(markers);
    if dels.is_empty() {
        return Ok((src.to_string(), dels, proved));
    }
    let text = redundant::apply(src, &dels);
    let again = fortis_syntax::parse_module(&text).map_err(|e| FormatError::Changed(format!("the rewritten old forms do not parse: {e:?}")))?;
    let (after, left) = redundant::redundant_markers_in(&again, &text, unit);
    if redundant::seen(&records) != redundant::seen(&after) || !left.is_empty() || !redundant::void_returns(&again).is_empty() {
        return Err(FormatError::Changed(format!(
            "rewriting the old forms changes the check: {} records before, {} after, {} markers still redundant",
            records.len(),
            after.len(),
            left.len()
        )));
    }
    Ok((text, dels, proved))
}

/// The proofs the checker no longer needs (P0, LR 6.4, 6.13; X-1402): each warning `E-REF-004` with a correction, in a
/// module the checker accepts, has its handler (and the `as T` of a refinement conversion) removed. The result must
/// parse and check with no error, the same records otherwise, and no such warning left: a removal that would change the
/// check is a formatter defect, never a changed program.
/// Returns the text and the number of handlers dropped.
pub fn drop_proved_counted(src: &str, unit: Unit) -> Result<(String, usize), FormatError> {
    let Ok(parsed) = fortis_syntax::parse_module(src) else { return Ok((src.to_string(), 0)) };
    let (records, _) = fortis_types::check::check_unit_with(&parsed, src, unit, |_| ());
    let edits = proved_edits(&records, unit);
    if edits.is_empty() || records.iter().any(|r| r.severity == "error") {
        return Ok((src.to_string(), 0));
    }
    let (text, _) = fortis_types::migrate::apply(src, &edits);
    let again = fortis_syntax::parse_module(&text).map_err(|e| FormatError::Changed(format!("dropping a proved handler does not parse: {e:?}")))?;
    let (after, _) = fortis_types::check::check_unit_with(&again, &text, unit, |_| ());
    let others = |rs: &[fortis_diag::Record]| {
        let mut codes: Vec<String> = rs.iter().filter(|r| r.code != "E-REF-004").map(|r| r.code.to_string()).collect();
        codes.sort();
        codes
    };
    let left = proved_edits(&after, unit).len();
    if after.iter().any(|r| r.severity == "error") || (left > 0 && left >= edits.len()) || others(&records) != others(&after) {
        return Err(FormatError::Changed(format!("dropping {} proved handlers changes the check: {} records before, {} after", edits.len(), records.len(), after.len())));
    }
    // a handler inside a dropped one's span waits for the next round
    if left == 0 { Ok((text, edits.len())) } else { drop_proved_counted(&text, unit).map(|(t, n)| (t, n + edits.len())) }
}

/// The edits of each `E-REF-004` correction (X-1402) of the module `unit` names, never another module of its package.
fn proved_edits(records: &[fortis_diag::Record], unit: Unit) -> Vec<fortis_types::migrate::Edit> {
    let mine = |named: &str| match unit {
        Unit::Alone(file) => named == file,
        Unit::Package { file, .. } => {
            let at = fortis_diag::paths::canonical(file).ok();
            at.is_some() && fortis_diag::paths::canonical(std::path::Path::new(named)).ok() == at
        }
    };
    let mut out = Vec::new();
    for r in records.iter().filter(|r| fortis_types::redundant::proof_warning(r) && mine(&r.file)) {
        let Some(c) = &r.correction else { continue };
        for e in c.get("edits").and_then(|e| e.as_arr()).map(|v| v.as_slice()).unwrap_or(&[]) {
            let n = |k: &str| e.get(k).and_then(|v| v.as_i64()).unwrap_or(0) as usize;
            let text = e.get("replacement").and_then(|v| v.as_str()).unwrap_or("").to_string();
            out.push(fortis_types::migrate::Edit { from: (n("line"), n("column")), to: (n("end_line"), n("end_column")), text, rule: "P0" });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_module_loses_only_void() {
        let src = "func f() Void {\n  let mut xs = List.of(1)\n  editable xs.push(true)\n}\n";
        let (out, dels, _) = rewrite_in_counted(src, Unit::Alone("t.ft")).unwrap();
        assert_eq!(out, "func f() {\n  let mut xs = List.of(1)\n  editable xs.push(true)\n}\n");
        assert_eq!(dels.len(), 1);
    }

    #[test]
    fn a_proved_handler_is_dropped() {
        let src = "try func next(step: Int<0..10>) Int {\n  return step + 1 or fail\n}\n\nrecovers func half(n: Int<0..10>) Int {\n  return n / 2 catch problem {\n    recover 0\n  }\n}\n";
        let out = rewrite_in_counted(src, Unit::Alone("t.ft")).unwrap().0;
        assert_eq!(out, "try func next(step: Int<0..10>) Int {\n  return step + 1\n}\n\nrecovers func half(n: Int<0..10>) Int {\n  return n / 2\n}\n");
    }

    #[test]
    fn a_proved_conversion_loses_its_as_and_a_needed_one_stays() {
        let src = "try func conv(x: Int) Int<0..100> {\n  if x >= 0 && x <= 10 {\n    return x as Int<0..100> or fail\n  }\n  return x as Int<0..100> or fail\n}\n";
        let out = rewrite_in_counted(src, Unit::Alone("t.ft")).unwrap().0;
        assert_eq!(out, "try func conv(x: Int) Int<0..100> {\n  if x >= 0 && x <= 10 {\n    return x\n  }\n  return x as Int<0..100> or fail\n}\n");
    }

    #[test]
    fn a_rejected_module_keeps_its_handlers() {
        let src = "func next(step: Int<0..10>) Int {\n  return step + 1 or fail\n}\n";
        assert_eq!(rewrite_in_counted(src, Unit::Alone("t.ft")).unwrap().0, src);
    }

    #[test]
    fn an_immutable_receiver_keeps_its_place_in_the_error() {
        let src = "func f() Int {\n  let xs = List.of(1)\n  return xs.count()\n}\n";
        assert_eq!(rewrite_in_counted(src, Unit::Alone("t.ft")).unwrap().0, src);
    }
}
