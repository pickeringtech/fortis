//! `fortis fmt --claims` (R30, X-856): write `pure` and `noalloc` where the effect report's "could be" column says
//! they would hold, in the canonical modifier order, and nothing else: no layout, no migration, never `try`,
//! `async` or `recovers`.
//!
//! By default only a function or method that is not written `export` receives a claim (a claim on an exported one is
//! an API promise); `--claims=all` includes exported ones. A method that implements an interface member or a mixin's
//! requirement never receives one: its callers through the interface see the interface's claims. A module the
//! checker rejects receives none (inference over a rejected module is not a fact).
//!
//! The result is checked before it is returned, in the module's own context (its package, with the file replaced in
//! memory): the checker must accept it with no record the original lacked, the plan must accept it, every row must
//! keep its inferred effects, and each claim must now be written. If the claims together do not pass, they are
//! tried one function at a time, in source order, and only those that pass are kept.

use fortis_diag::paths::shown;
use fortis_diag::Record;
use fortis_types::check::{check_unit_with, Unit};
use fortis_types::effect_report::{self, Row};
use fortis_types::facts;

use crate::FormatError;

/// Whether a row receives its claims: it has some, it implements no interface or mixin member, and it is not
/// exported unless `all`.
pub fn eligible(row: &Row, all: bool) -> bool {
    !row.adds.is_empty() && !row.implements && (all || !row.exported)
}

fn file_of(unit: Unit) -> String {
    match unit {
        Unit::Alone(file) => file.to_string(),
        Unit::Package { file, .. } => shown(&file),
    }
}

/// The module's records, its rows and its plan records, checked as `unit` says.
fn report(src: &str, unit: Unit) -> Result<(Vec<Record>, Vec<Row>, Vec<Record>), FormatError> {
    // the reading `check` gives a file (X-1226, X-1297): a source it refuses receives no claims
    let file = file_of(unit);
    let parsed = crate::read(src, unit)?;
    let (records, value) = check_unit_with(&parsed, src, unit, |ty| (effect_report::rows(ty, &file), fortis_types::plans::plan_records(ty)));
    let (rows, plans) = value.unwrap_or_default();
    Ok((records, rows, plans))
}

fn errors(records: &[Record]) -> Vec<&Record> {
    records.iter().filter(|r| r.severity == "error").collect()
}

/// The source with `chosen` rows' claims written, if the result checks as the original did; None if it does not.
fn attempt(src: &str, unit: Unit, before: &[Row], plans_before: usize, chosen: &[&Row]) -> Result<Option<String>, FormatError> {
    let parsed = fortis_syntax::parse_module(src).map_err(|e| FormatError::Syntax(format!("{e:?}")))?;
    let text = facts::apply(src, &effect_report::claim_insertions(&parsed, chosen));
    if fortis_syntax::parse_module(&text).is_err() {
        return Err(FormatError::Changed("the added claims do not parse".into()));
    }
    let (records, after, plans) = report(&text, unit)?;
    if !errors(&records).is_empty() || plans.len() > plans_before || after.len() != before.len() {
        return Ok(None);
    }
    for (b, a) in before.iter().zip(&after) {
        let added = chosen.iter().any(|c| c.name == b.name && c.line == b.line);
        let written = if added { &b.could_be } else { &b.written };
        if a.name != b.name || a.line != b.line || a.inferred != b.inferred || &a.written != written {
            return Ok(None);
        }
    }
    Ok(Some(text))
}

/// What `add` did: the text, the rows whose claims it wrote and the eligible rows whose claims it left out because
/// the module would then check differently (rows as the report gave them before).
pub struct Added {
    pub text: String,
    pub written: Vec<Row>,
    pub left: Vec<Row>,
}

/// `src` with the claims written. A module the checker rejects is a `Syntax` error (not formatted); a result that
/// does not parse is a defect (`Changed`).
pub fn add(src: &str, unit: Unit, all: bool) -> Result<Added, FormatError> {
    let (records, rows, plans) = report(src, unit)?;
    if let Some(r) = errors(&records).first() {
        return Err(FormatError::Syntax(format!("the module is rejected ({} at {}:{}): claims are added only to a module the checker accepts", r.code, r.line, r.column)));
    }
    let wanted: Vec<&Row> = rows.iter().filter(|r| eligible(r, all)).collect();
    if wanted.is_empty() {
        return Ok(Added { text: src.to_string(), written: Vec::new(), left: Vec::new() });
    }
    if let Some(text) = attempt(src, unit, &rows, plans.len(), &wanted)? {
        return Ok(Added { text, written: wanted.into_iter().cloned().collect(), left: Vec::new() });
    }
    // a claim a use of the function cannot take (a mutable binding it initialises, later given a function without
    // the claim) changes the check: try each function's claims on top of those already kept
    let (mut text, mut kept, mut left): (String, Vec<&Row>, Vec<Row>) = (src.to_string(), Vec::new(), Vec::new());
    for r in wanted {
        let mut trial = kept.clone();
        trial.push(r);
        match attempt(src, unit, &rows, plans.len(), &trial)? {
            Some(t) => {
                text = t;
                kept = trial;
            }
            None => left.push(r.clone()),
        }
    }
    Ok(Added { text, written: kept.into_iter().cloned().collect(), left })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(src: &str, all: bool) -> String {
        add(src, Unit::Alone("t.ft"), all).unwrap().text
    }

    #[test]
    fn a_private_function_gets_its_claims_in_canonical_order() {
        assert_eq!(added("try func f(x: Int) Int => x\n", false), "pure noalloc try func f(x: Int) Int => x\n");
    }

    #[test]
    fn an_exported_function_waits_for_all() {
        let src = "export func f(x: Int) Int => x\n";
        assert_eq!(added(src, false), src);
        assert_eq!(added(src, true), "export pure noalloc func f(x: Int) Int => x\n");
    }

    #[test]
    fn a_rejected_module_gets_none() {
        assert!(matches!(add("func f(x: Int) Int => x + true\n", Unit::Alone("t.ft"), false), Err(FormatError::Syntax(_))));
    }
}
