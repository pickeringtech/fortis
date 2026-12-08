//! The one table of what a line, a blank and a character are, for every file the toolchain reads (X-1298, for
//! review): the manifest (`project.yaml`) and lockfile (`fortis.lock`) readers of fortis-names, and the source lexer's
//! messages. conformance/tools/characters.py is the same table for the reference toolchain, and the shared case
//! table tests/cases/syntax/characters.json holds both to it.
//!
//! - **A line** ends at a line feed, or at a carriage return directly before one; the text after a final line end is
//!   no line. Any other carriage return is a character of its line, and a refused one.
//! - **A blank** is what trimming removes around a key or a value: the Unicode `White_Space` characters LR 6 lists that
//!   are not refused below (tab, space, U+00A0, U+1680, U+2000 to U+200A, U+202F, U+205F and U+3000).
//! - **A refused character** is a control character (C0, DEL or C1) other than tab, or a line or paragraph separator
//!   (U+2028, U+2029), which some readers take as a line end. A manifest or a lockfile that holds one is refused, with
//!   a record at its line.
//! - **A character is rendered one way** in a message: `\n`, `\t`, `\r`, `\0`, `\\` and `\'` for those six; `\u{HEX}`
//!   (lower-case hexadecimal, as a failure's text writes a control character, X-1228) for a control character, a
//!   blank other than the space, a line or paragraph separator, and an invisible character: every character of
//!   Unicode's general category Cf (format) and every `Default_Ignorable_Code_Point` (`INVISIBLE`; X-1309, for
//!   review); itself otherwise. A message never holds a character that breaks its line, drives a terminal or cannot be
//!   seen. A message that quotes a manifest's or a lockfile's value passes through `visible`, which writes those
//!   characters so and leaves every other one as it is.

/// The lines of a text: split at each line feed, a carriage return directly before it removed; the empty text after a
/// final line feed is no line.
pub fn lines(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    // the piece after the last line feed ends no line: it is a line only when it holds something
    let last_ended = text.ends_with('\n');
    if last_ended || text.is_empty() {
        out.pop();
    } else if let Some(last) = text.rsplit('\n').next() {
        // the last piece had no line feed after it: a carriage return at its end is a character of it
        *out.last_mut().unwrap() = last;
    }
    out
}

/// A blank: trimmed around a key or a value.
pub fn blank(c: char) -> bool {
    matches!(c, '\t' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// `s` without its leading and trailing blanks.
pub fn trim(s: &str) -> &str {
    s.trim_matches(blank)
}

/// `s` without its leading blanks.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(blank)
}

/// A control character: C0, DEL or C1 (U+0000 to U+001F, U+007F to U+009F).
pub fn control(c: char) -> bool {
    matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

/// A refused character: a control character other than tab, or a line or paragraph separator.
pub fn refused(c: char) -> bool {
    (control(c) && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}')
}

/// The first refused character of a text, as (line, column, the character), both from 1, the column in characters.
pub fn first_refused(text: &str) -> Option<(usize, usize, char)> {
    lines(text).iter().enumerate().find_map(|(i, line)| line.chars().enumerate().find(|(_, c)| refused(*c)).map(|(j, c)| (i + 1, j + 1, c)))
}

/// The message a reader gives for a refused character: `control character '\u{1f}' at column 11`.
pub fn refused_message(column: usize, c: char) -> String {
    let what = if control(c) { "control character" } else { "line separator" };
    format!("{what} {} at column {column}", quote(&c.to_string()))
}

/// The text of a file that is not UTF-8, as every reader words it: the place of its first byte that is not, after
/// `prefix`, the text before that byte (`not UTF-8 at line 2, column 12`).
pub fn not_utf8(prefix: &str) -> String {
    let line = prefix.matches('\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!("not UTF-8 at line {line}, column {column}")
}

/// Bytes as text, or the one wording of where they are not UTF-8 (`not_utf8`).
pub fn decode(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|e| {
        let valid = e.utf8_error().valid_up_to();
        not_utf8(std::str::from_utf8(&e.as_bytes()[..valid]).unwrap_or(""))
    })
}

/// The invisible characters, as inclusive ranges: Unicode's general category Cf (format) and its
/// Default_Ignorable_Code_Point property, the same in Unicode 15 and 16 (D-2035). conformance/tools/characters.py's
/// `INVISIBLE` is this list.
pub const INVISIBLE: &[(u32, u32)] = &[
    (0xAD, 0xAD), (0x34F, 0x34F), (0x600, 0x605), (0x61C, 0x61C), (0x6DD, 0x6DD), (0x70F, 0x70F),
    (0x890, 0x891), (0x8E2, 0x8E2), (0x115F, 0x1160), (0x17B4, 0x17B5), (0x180B, 0x180F), (0x200B, 0x200F),
    (0x202A, 0x202E), (0x2060, 0x206F), (0x3164, 0x3164), (0xFE00, 0xFE0F), (0xFEFF, 0xFEFF), (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFFB), (0x110BD, 0x110BD), (0x110CD, 0x110CD), (0x13430, 0x1343F), (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A), (0xE0000, 0xE0FFF),
];

/// A format character (general category Cf) or a default-ignorable code point: one no reader can see.
pub fn invisible(c: char) -> bool {
    INVISIBLE.iter().any(|&(lo, hi)| (lo..=hi).contains(&(c as u32)))
}

/// Whether a message writes `c` as `\u{HEX}` (or one of the named escapes): a control character, a blank other than
/// the space, a line or paragraph separator, or an invisible character.
fn escaped(c: char) -> bool {
    control(c) || (blank(c) && c != ' ') || matches!(c, '\u{2028}' | '\u{2029}') || invisible(c)
}

/// One character as a message writes it.
pub fn render(c: char) -> String {
    match c {
        '\n' => "\\n".into(),
        '\t' => "\\t".into(),
        '\r' => "\\r".into(),
        '\0' => "\\0".into(),
        '\\' => "\\\\".into(),
        '\'' => "\\'".into(),
        c if escaped(c) => format!("\\u{{{:x}}}", c as u32),
        c => c.to_string(),
    }
}

/// A text as a message quotes it: between single quotes, each character rendered.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.chars().map(render).collect::<String>())
}

/// A message's text with each character `render` escapes written so, every other character as it is: what a
/// manifest's or a lockfile's refusal quotes from the file can neither break the record's line nor hide (D-2035).
pub fn visible(s: &str) -> String {
    s.chars().map(|c| if escaped(c) { render(c) } else { c.to_string() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_ends_at_a_line_feed_and_a_carriage_return_before_one() {
        assert_eq!(lines("a\nb\r\nc"), ["a", "b", "c"]);
        assert_eq!(lines("a\n"), ["a"]);
        assert_eq!(lines(""), Vec::<&str>::new());
        assert_eq!(lines("a\rb\n"), ["a\rb"]);
        assert_eq!(lines("a\r"), ["a\r"]);
        assert_eq!(lines("\n\n"), ["", ""]);
    }

    #[test]
    fn a_refused_character_is_found_at_its_line_and_column() {
        assert_eq!(first_refused("name: shop\nversion: 1\u{1f}\n"), Some((2, 11, '\u{1f}')));
        assert_eq!(first_refused("a\tb\r\n"), None);
        assert_eq!(first_refused("a\rb\n"), Some((1, 2, '\r')));
        assert_eq!(first_refused("x\u{2028}"), Some((1, 2, '\u{2028}')));
        assert_eq!(first_refused("\u{85}"), Some((1, 1, '\u{85}')));
    }

    #[test]
    fn a_character_is_rendered_one_way() {
        assert_eq!(quote("\u{1f}"), "'\\u{1f}'");
        assert_eq!(quote("'"), "'\\''");
        assert_eq!(quote("\0\u{7f}\u{a0}\u{200b}\u{202e}\u{feff}"), "'\\0\\u{7f}\\u{a0}\\u{200b}\\u{202e}\\u{feff}'");
        assert_eq!(quote("€é😀 "), "'€é😀 '");
    }

    #[test]
    fn every_invisible_character_is_escaped() {
        // Unicode tags, the Arabic number sign, a variation selector, the Hangul fillers, the combining grapheme joiner
        for c in ['\u{e0001}', '\u{e007f}', '\u{e0000}', '\u{e0fff}', '\u{600}', '\u{fe0f}', '\u{3164}', '\u{34f}', '\u{115f}', '\u{180e}', '\u{2065}', '\u{ffa0}', '\u{1d173}'] {
            assert_eq!(render(c), format!("\\u{{{:x}}}", c as u32), "{c:?}");
        }
        assert_eq!(render('\u{e1000}'), "\u{e1000}");
        assert_eq!(render('\u{2800}'), "\u{2800}");
    }

    #[test]
    fn visible_escapes_only_what_cannot_be_seen() {
        assert_eq!(visible("dependency `shop\u{200b}` and 'it\\s' \u{1f}"), "dependency `shop\\u{200b}` and 'it\\s' \\u{1f}");
        assert_eq!(visible("a\nb\tc"), "a\\nb\\tc");
        assert_eq!(visible("café €"), "café €");
    }
}
