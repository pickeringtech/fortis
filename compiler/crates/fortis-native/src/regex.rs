//! `fortis.regex`'s intrinsics for native code (16.2; X-1405): fortis-runtime's engine, which the VM runs too. A slot
//! is a scalar offset, -1 for a group that took no part. The checker proved every pattern, so a pattern the engine
//! refuses, or a group it proved present that took no part, stops the program as the VM's dynamic check does.
use crate::fixed::Sequence;
use fortis_runtime::regex as engine;
use std::sync::Arc;

/// A list or a view of one, as the lowering passes either.
type Items<'a, T> = &'a dyn Sequence<T>;

fn program(pattern: &str, holes: Items<String>) -> Arc<engine::Program> {
    engine::try_program(pattern, &holes.to_vec()).unwrap_or_else(|e| crate::dynamic(&format!("defect: {e}")))
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

/// The slots of the first match (whole: of the whole text), or None.
pub fn search(pattern: &str, holes: Items<String>, text: &str, whole: bool) -> Option<Vec<i64>> {
    engine::search(&program(pattern, holes), &chars(text), 0, whole)
}

/// The slots of every match, left to right.
pub fn search_all(pattern: &str, holes: Items<String>, text: &str) -> Vec<Vec<i64>> {
    engine::find_all(&program(pattern, holes), &chars(text))
}

/// The text between the matches.
pub fn split_text(pattern: &str, holes: Items<String>, text: &str) -> Vec<String> {
    engine::split(&program(pattern, holes), &chars(text))
}

/// The text with each match replaced by `new`, literally.
pub fn replace_text(pattern: &str, holes: Items<String>, text: &str, new: &str) -> String {
    engine::replace(&program(pattern, holes), &chars(text), new)
}

/// The text of a group the checker proved present.
pub fn group(text: &str, at: Items<i64>, k: i64) -> String {
    engine::group(text, &at.to_vec(), k).unwrap_or_else(|| crate::dynamic("defect: a group the checker proved present took no part"))
}

/// The text of a group, or None when it took no part.
pub fn optional_group(text: &str, at: Items<i64>, k: i64) -> Option<String> {
    engine::group(text, &at.to_vec(), k)
}

/// The number a digit group spells, the group having taken part, as the field's integer type (the checker proved the
/// type admits every number the digits spell).
pub fn digits<T: TryFrom<i64>>(text: &str, at: Items<i64>, k: i64) -> T {
    optional_digits(text, at, k).unwrap_or_else(|| crate::dynamic("defect: a digit group the checker proved present took no part"))
}

/// The number a digit group spells, or None when it took no part.
pub fn optional_digits<T: TryFrom<i64>>(text: &str, at: Items<i64>, k: i64) -> Option<T> {
    engine::digits(text, &at.to_vec(), k).map(|n| T::try_from(n).unwrap_or_else(|_| crate::dynamic("defect: a digit group's number outside its field's type")))
}

/// Slot k of a match.
pub fn offset(at: Items<i64>, k: i64) -> i64 {
    match usize::try_from(k).ok().and_then(|k| at.get(k).copied()) {
        Some(n) if n >= 0 => n,
        _ => crate::dynamic("defect: a slot outside the match"),
    }
}
