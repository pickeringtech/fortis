//! Editions (Language Reference 4.8): the editions this toolchain knows and the forms each one retires, the same
//! table as conformance/tools/editions.py.
//!
//! Fortis 1.0 fixes edition 1, which retires nothing. A manifest without `edition` is edition 1 (X-1244). Each module
//! is judged by its own package's edition, so packages of different editions build together. An edition only refuses
//! forms, each with a diagnostic and a correction; it never disables a check (PROG-FND-04), so the backends never read
//! it.
//!
//! Edition 2 exists only for the tests (X-1245). The unit tests register it with `with_test_edition`, which no command
//! calls. A test that runs the toolchain as a process sets FORTIS_TEST_EDITION=2, and only a build with debug assertions
//! reads it: the development build `cargo test` makes, never a release toolchain, which knows edition 1 alone whatever
//! its environment (X-1328). It retires one form, `export` on the entry module's `main` (4.6), which `fortis fmt`
//! removes, so `fortis migrate` reaches it mechanically.

use std::cell::Cell;

use fortis_syntax::lexer::Token;
use fortis_syntax::view::N;

/// The editions users see. A release that adds an edition appends it here and to editions.py.
pub const EDITIONS: &[u32] = &[1];
pub const TEST_EDITION: u32 = 2;
pub const ENV: &str = "FORTIS_TEST_EDITION";

thread_local! { static TEST: Cell<bool> = const { Cell::new(false) }; }

pub fn test_edition_enabled() -> bool {
    TEST.with(Cell::get) || environment_switch()
}

/// The process-level switch, `FORTIS_TEST_EDITION=2`, read only by a build with debug assertions (X-1328).
fn environment_switch() -> bool {
    cfg!(debug_assertions) && switch(std::env::var(ENV).ok().as_deref())
}

/// Whether the switch's value registers the test-only edition: never in a release toolchain, which knows the editions
/// users see whatever its environment (X-1328).
fn switch(value: Option<&str>) -> bool {
    cfg!(debug_assertions) && value.is_some_and(|v| v == TEST_EDITION.to_string())
}

/// Register the test-only edition for `f`, and restore the table after it, even when `f` unwinds.
pub fn with_test_edition<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST.with(|t| t.set(self.0));
        }
    }
    let _restore = Restore(TEST.with(|t| t.replace(true)));
    f()
}

pub fn known() -> Vec<u32> {
    let mut out = EDITIONS.to_vec();
    if test_edition_enabled() {
        out.push(TEST_EDITION);
    }
    out
}

pub fn latest() -> u32 {
    *known().last().expect("an edition")
}

/// `edition 1`, or `editions 1 and 2`.
pub fn known_text() -> String {
    let k: Vec<String> = known().iter().map(u32::to_string).collect();
    if k.len() == 1 {
        format!("edition {}", k[0])
    } else {
        format!("editions {} and {}", k[..k.len() - 1].join(", "), k[k.len() - 1])
    }
}

/// The edition a manifest's `edition` value states. A value that is not the decimal spelling of an edition this
/// toolchain knows is refused with the correction.
pub fn parse(value: &str) -> Result<u32, String> {
    match known().into_iter().find(|e| e.to_string() == value) {
        Some(e) => Ok(e),
        None => Err(refusal(value)),
    }
}

/// The refusal of an `edition` value, quoting it as the manifest writes it (`edition: [1]`; D-2084), with the
/// correction. editions.py's `refusal`.
pub fn refusal(written: &str) -> String {
    format!(
        "`edition: {written}` is not an edition this toolchain knows; it knows {}: state one of them, or leave `edition` out for edition 1",
        known_text()
    )
}

/// The end column of the edit that removes a retired `export` (`export ` on the entry `main`): the word and the blanks
/// after it, up to the next token on its line (4.8; D-2084). editions.py's `removal_end`.
pub fn removal_end(module: N<'_>, export: &Token) -> usize {
    let toks = module.tokens();
    let next = toks.iter().position(|t| t.line == export.line && t.col == export.col).and_then(|i| toks.get(i + 1));
    match next {
        Some(t) if t.line == export.line => t.col,
        _ => export.col + export.text.chars().count(),
    }
}

/// The refusal of an `edition` key stated twice (4.8): it names the editions this toolchain knows and the correction, as
/// an unknown edition's does (X-1328).
pub fn stated_twice() -> String {
    format!("`edition` is stated twice; this toolchain knows {}: state one of them once, or leave `edition` out for edition 1", known_text())
}

/// The forms an edition refuses, by name: an edition retires every form an earlier one did.
pub fn retires(edition: u32) -> &'static [&'static str] {
    if edition == TEST_EDITION {
        &["exported-entry-main"]
    } else {
        &[]
    }
}

/// (token, message) for each form of the module that its package's edition retires. `entry` says whether the module
/// is its package's entry module and not one of its exports (an exported entry keeps a library role).
pub fn retired_forms<'a>(module: N<'a>, entry: bool, edition: u32) -> Vec<(&'a Token, String)> {
    let mut out = Vec::new();
    if !(retires(edition).contains(&"exported-entry-main") && entry) {
        return out;
    }
    for decl in module.kids().into_iter().filter_map(|c| c.node()).filter(|d| d.name() == "declaration") {
        let export = decl.kids().into_iter().filter_map(|c| c.tok()).find(|t| t.text == "export");
        let func = decl.kids().into_iter().filter_map(|c| c.node()).find(|n| n.name() == "funcDecl");
        let (Some(export), Some(func)) = (export, func) else { continue };
        let Some(head) = func.find("funcHead") else { continue };
        let head = head.direct_tokens();
        let named_main = head.iter().position(|t| t.text == "func").and_then(|i| head.get(i + 1)).is_some_and(|t| t.text == "main");
        if named_main {
            out.push((export, format!(
                "edition {edition} does not accept `export` on the entry `main`: the runtime calls it and nothing imports it (4.6); remove `export` (`fortis migrate` does)"
            )));
        }
    }
    out
}

/// The manifest with `edition: N` stated: the value of an existing top-level `edition` line replaced, or a line added
/// after `version` (after the last top-level key when there is none). Every other byte is kept.
pub fn edition_line(manifest: &str, edition: u32) -> String {
    let mut lines: Vec<String> = manifest.split('\n').map(str::to_string).collect();
    let line = format!("edition: {edition}");
    let key = |l: &str| l.split_once(':').map(|(k, _)| k.trim().to_string());
    let top: Vec<usize> = lines.iter().enumerate()
        .filter(|(_, l)| l.chars().next().is_some_and(|c| !c.is_whitespace()) && !l.starts_with('#') && l.contains(':'))
        .map(|(i, _)| i).collect();
    let ending = |l: &str| if l.ends_with('\r') { "\r" } else { "" };
    if let Some(&i) = top.iter().find(|&&i| key(&lines[i]).as_deref() == Some("edition")) {
        // a comment after the value is kept, with the blanks before it (X-1328)
        let end = ending(&lines[i]);
        let body = &lines[i][..lines[i].len() - end.len()];
        let kept = crate::project::without_comment(body);
        let comment = &body[kept.len()..];
        let blanks = if comment.is_empty() { "" } else { &kept[kept.trim_end().len()..] };
        lines[i] = format!("{line}{blanks}{comment}{end}");
        return lines.join("\n");
    }
    let at = top.iter().copied().find(|&i| key(&lines[i]).as_deref() == Some("version")).or_else(|| top.last().copied());
    match at {
        None => {
            let sep = if manifest.is_empty() || manifest.ends_with('\n') { "" } else { "\n" };
            format!("{manifest}{sep}{line}\n")
        }
        Some(at) => {
            let end = ending(&lines[at]).to_string();
            lines.insert(at + 1, format!("{line}{end}"));
            lines.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_one_is_the_only_edition_users_see() {
        assert_eq!(known(), vec![1]);
        assert_eq!(latest(), 1);
        assert_eq!(parse("1"), Ok(1));
        assert!(parse("2").unwrap_err().contains("it knows edition 1:"));
    }

    #[test]
    fn the_test_edition_is_registered_only_inside_its_block() {
        let inside = with_test_edition(|| (known(), latest(), parse("2")));
        assert_eq!(inside, (vec![1, 2], 2, Ok(2)));
        assert_eq!(known(), vec![1]);
        let unwound = std::panic::catch_unwind(|| with_test_edition(|| panic!("unwind")));
        assert!(unwound.is_err());
        assert_eq!(known(), vec![1]);
    }

    #[test]
    fn only_a_build_with_debug_assertions_reads_the_environment() {
        assert_eq!(switch(Some("2")), cfg!(debug_assertions));
        for other in [Some("3"), Some(""), Some(" 2"), None] {
            assert!(!switch(other), "{other:?}");
        }
    }

    #[test]
    fn edition_one_retires_nothing() {
        assert!(retires(1).is_empty());
        assert_eq!(retires(TEST_EDITION), &["exported-entry-main"]);
    }
}
