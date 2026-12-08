//! Unicode case mapping (LR 6.6): `Text.upper` and `Text.lower`, the full default case mappings of Unicode 15.1 from
//! the tables in unicode_data.rs. They are language independent, take SpecialCasing's unconditional mappings (so
//! `ß` becomes `SS`), and `lower` maps a capital sigma in the Final_Sigma context to `ς`. The interpreter's
//! interpreter/unicode_text.py is the same algorithm over the same tables; no host Unicode library is asked.
use crate::unicode_data as data;

const SIGMA: char = '\u{3a3}';

fn mapping(table: &'static [(char, &'static str)], c: char) -> Option<&'static str> {
    table.binary_search_by_key(&c, |&(k, _)| k).ok().map(|i| table[i].1)
}

fn within(ranges: &[(u32, u32)], c: char) -> bool {
    let n = c as u32;
    let i = ranges.partition_point(|&(first, _)| first <= n);
    i > 0 && n <= ranges[i - 1].1
}

fn push(out: &mut String, table: &'static [(char, &'static str)], c: char) {
    match mapping(table, c) {
        Some(m) => out.push_str(m),
        None => out.push(c),
    }
}

/// `Text.upper`: the full uppercase mapping of each scalar.
pub fn upper(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        push(&mut out, data::UPPERCASE, c);
    }
    out
}

/// `Text.lower`: the full lowercase mapping of each scalar, a capital sigma in the Final_Sigma context to `ς`.
pub fn lower(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    if !text.contains(SIGMA) {
        for c in text.chars() {
            push(&mut out, data::LOWERCASE, c);
        }
        return out;
    }
    let scalars: Vec<char> = text.chars().collect();
    for (i, &c) in scalars.iter().enumerate() {
        if c == SIGMA {
            out.push(if final_sigma(&scalars, i) { '\u{3c2}' } else { '\u{3c3}' });
        } else {
            push(&mut out, data::LOWERCASE, c);
        }
    }
    out
}

/// Table 3-17: before `i`, a cased scalar and then any case-ignorable ones; after it, not any case-ignorable
/// scalars and then a cased one. A scalar that is both cased and case-ignorable counts as cased.
pub fn final_sigma(scalars: &[char], i: usize) -> bool {
    let mut before = false;
    for &c in scalars[..i].iter().rev() {
        if within(data::CASED, c) {
            before = true;
            break;
        }
        if !within(data::CASE_IGNORABLE, c) {
            return false;
        }
    }
    if !before {
        return false;
    }
    for &c in &scalars[i + 1..] {
        if within(data::CASED, c) {
            return false;
        }
        if !within(data::CASE_IGNORABLE, c) {
            return true;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_mappings_change_the_length() {
        assert_eq!(upper("straße"), "STRASSE");
        assert_eq!(upper("ﬁ"), "FI");
        assert_eq!(lower("\u{130}"), "i\u{307}");
        assert_eq!(upper(""), "");
        assert_eq!(lower("ASCII Only"), "ascii only");
    }

    #[test]
    fn mappings_are_language_independent() {
        assert_eq!(lower("I"), "i");
        assert_eq!(upper("i"), "I");
        assert_eq!(upper("\u{131}"), "I");
    }

    #[test]
    fn final_sigma_follows_table_3_17() {
        assert_eq!(lower("ΟΔΟΣ"), "οδος");
        assert_eq!(lower("Σ"), "σ");
        assert_eq!(lower("ΑΣΑ"), "ασα");
        assert_eq!(lower("ΑΣ."), "ας.");
        assert_eq!(lower("Α'Σ"), "α'ς");
        assert_eq!(lower("ΑΣ'Α"), "ασ'α");
        assert_eq!(lower("1Σ"), "1σ");
        // U+02B0 is both cased and case-ignorable, so it counts as the cased scalar on either side
        assert_eq!(lower("\u{2b0}Σ"), "\u{2b0}ς");
        assert_eq!(lower("ΑΣ\u{2b0}"), "ασ\u{2b0}");
    }

    #[test]
    fn every_scalar_maps_through_the_table() {
        for c in (0..0x110000u32).filter_map(char::from_u32) {
            let s = c.to_string();
            assert_eq!(upper(&s), mapping(data::UPPERCASE, c).map_or(s.clone(), str::to_string));
            if c != SIGMA {
                assert_eq!(lower(&s), mapping(data::LOWERCASE, c).map_or(s.clone(), str::to_string));
            }
        }
    }
}
