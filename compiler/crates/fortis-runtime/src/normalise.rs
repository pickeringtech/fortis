//! Unicode normalisation (LR 6.6): UAX #15's canonical forms NFC and NFD from the Unicode 15.1 tables in
//! unicode_data.rs, for `Text.nfc`, `Text.nfd` and the request paths of Platform 4.1. The interpreter's
//! interpreter/unicode_text.py is the same algorithm over the same tables; no host Unicode library is asked.
use crate::unicode_data as data;

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// The canonical combining class of a scalar.
pub fn class(c: char) -> u8 {
    let n = c as u32;
    let table = data::COMBINING_CLASS;
    let i = table.partition_point(|&(first, _, _)| first <= n);
    if i > 0 && n <= table[i - 1].1 { table[i - 1].2 } else { 0 }
}

fn scalar(n: u32) -> char {
    char::from_u32(n).expect("a Hangul syllable or jamo is a scalar")
}

/// The full canonical decomposition of one scalar onto `out`.
fn decompose(c: char, out: &mut Vec<char>) {
    let s = (c as u32).wrapping_sub(S_BASE);
    if s < S_COUNT {
        out.push(scalar(L_BASE + s / N_COUNT));
        out.push(scalar(V_BASE + s % N_COUNT / T_COUNT));
        if s % T_COUNT != 0 {
            out.push(scalar(T_BASE + s % T_COUNT));
        }
        return;
    }
    match data::DECOMPOSITION.binary_search_by_key(&c, |&(k, _)| k) {
        Ok(i) => out.extend(data::DECOMPOSITION[i].1.chars()),
        Err(_) => out.push(c),
    }
}

/// The decomposed scalars, each run of non-starters stably sorted by class (the canonical ordering).
fn decomposed(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        decompose(c, &mut out);
    }
    let mut i = 0;
    while i < out.len() {
        if class(out[i]) == 0 {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < out.len() && class(out[j]) != 0 {
            j += 1;
        }
        out[i..j].sort_by_key(|&c| class(c));
        i = j;
    }
    out
}

/// The primary composite of a pair, if there is one.
fn pair(first: char, second: char) -> Option<char> {
    let (a, b) = (first as u32, second as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return Some(scalar(S_BASE + ((a - L_BASE) * V_COUNT + b - V_BASE) * T_COUNT));
    }
    let s = a.wrapping_sub(S_BASE);
    if s < S_COUNT && s % T_COUNT == 0 && T_BASE < b && b < T_BASE + T_COUNT {
        return Some(scalar(a + b - T_BASE));
    }
    data::COMPOSITION.binary_search_by(|&(x, y, _)| (x, y).cmp(&(first, second))).ok().map(|i| data::COMPOSITION[i].2)
}

/// UAX #15's canonical composition: each scalar joins the last starter when nothing between them blocks it (a
/// scalar between of class 0, or of a class not below its own) and the pair has a primary composite.
fn composed(points: Vec<char>) -> String {
    let mut out: Vec<char> = Vec::with_capacity(points.len());
    let (mut starter, mut last) = (None::<usize>, 0u8);
    for c in points {
        let k = class(c);
        if let Some(s) = starter {
            if out.len() - 1 == s || last < k {
                if let Some(joined) = pair(out[s], c) {
                    out[s] = joined;
                    continue;
                }
            }
        }
        if k == 0 {
            starter = Some(out.len());
        }
        last = k;
        out.push(c);
    }
    out.into_iter().collect()
}

/// `Text.nfd`: canonical decomposition, then canonical ordering.
pub fn nfd(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    decomposed(text).into_iter().collect()
}

/// `Text.nfc`: canonical decomposition and ordering, then canonical composition.
pub fn nfc(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    composed(decomposed(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_and_decomposes_the_usual_marks() {
        assert_eq!(nfc("e\u{301}"), "\u{e9}");
        assert_eq!(nfd("\u{e9}"), "e\u{301}");
        assert_eq!(nfc(""), "");
        assert_eq!(nfd("plain"), "plain");
    }

    #[test]
    fn orders_marks_by_class_and_composes_past_a_lower_class() {
        // dot below (220) sorts before acute (230); the dot composes with a, and the acute is not blocked by it
        assert_eq!(nfd("a\u{301}\u{323}"), "a\u{323}\u{301}");
        assert_eq!(nfc("a\u{301}\u{323}"), "\u{1ea1}\u{301}");
        // two marks of one class keep their order, and the second is blocked by the first
        assert_eq!(nfc("a\u{301}\u{300}"), "\u{e1}\u{300}");
    }

    #[test]
    fn hangul_is_algorithmic() {
        assert_eq!(nfd("\u{d55c}"), "\u{1112}\u{1161}\u{11ab}");
        assert_eq!(nfc("\u{1112}\u{1161}\u{11ab}"), "\u{d55c}");
        assert_eq!(nfc("\u{ac00}\u{11a8}"), "\u{ac01}");
        // an LVT syllable takes no second trailing consonant
        assert_eq!(nfc("\u{ac01}\u{11a8}"), "\u{ac01}\u{11a8}");
    }

    #[test]
    fn exclusions_and_singletons_never_compose() {
        assert_eq!(nfc("\u{212b}"), "\u{c5}"); // ANGSTROM SIGN, a singleton
        assert_eq!(nfc("\u{958}"), "\u{915}\u{93c}"); // a composition exclusion
        assert_eq!(nfc("\u{344}"), "\u{308}\u{301}"); // a non-starter decomposition
        assert_eq!(nfc("\u{b47}\u{b3e}"), "\u{b4b}"); // two starters compose when adjacent
    }

    #[test]
    fn every_scalar_is_stable_under_its_own_forms() {
        for c in (0..0x110000u32).filter_map(char::from_u32) {
            let s = c.to_string();
            let (composed, decomposed) = (nfc(&s), nfd(&s));
            assert_eq!(nfd(&composed), decomposed, "U+{:04X}", c as u32);
            assert_eq!(nfc(&decomposed), composed, "U+{:04X}", c as u32);
            assert_eq!(nfc(&composed), composed, "U+{:04X}", c as u32);
        }
    }
}
