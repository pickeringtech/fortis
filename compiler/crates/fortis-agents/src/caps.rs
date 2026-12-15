//! The part's limits (the design's 3.4; the owner's decision of 9 December): a cell's text on one line with its `|`
//! escaped and cut at its cap, the row caps of each table, and the part's 16 KiB ceiling. Every length is counted in
//! Unicode scalars, or for the ceiling in bytes, never in tokens: both are the same for every reader.

/// Quoted text in a cell: a module's or an error's documentation summary.
pub const QUOTED: usize = 200;
/// The purpose, the entry module's summary.
pub const PURPOSE: usize = 400;
/// Any other cell.
pub const CELL: usize = 120;
/// The rows of Routes, Errors and Modules.
pub const ROWS: usize = 30;
/// The rows of Boundaries, Jobs, Business rules and the ports.
pub const SHORT_ROWS: usize = 15;
/// The counted schemas.
pub const SCHEMAS: usize = 10;
/// The whole part, in bytes.
pub const CEILING: usize = 16 * 1024;

/// Text joined onto one line: every line break and tab a space, runs of spaces one, and the ends trimmed.
pub fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

/// `text` cut to at most `cap` scalars: at the last space before the cap that is outside a code span, ended with `…`
/// (which the cap counts). Text within the cap is returned whole.
pub fn cut(text: &str, cap: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= cap {
        return text.to_string();
    }
    // the spaces outside a code span, by their place among the scalars
    let mut ticks = 0usize;
    let mut last = None;
    for (i, c) in chars.iter().enumerate().take(cap) {
        if *c == '`' {
            ticks += 1;
        } else if *c == ' ' && ticks % 2 == 0 {
            last = Some(i);
        }
    }
    // no space outside a code span: cut inside it, and close it so that the rest of the line stays text
    let end = last.unwrap_or(cap.saturating_sub(2));
    let kept: String = chars[..end].iter().collect();
    let kept = kept.trim_end();
    if kept.chars().filter(|c| *c == '`').count() % 2 == 1 {
        format!("{kept}`…")
    } else {
        format!("{kept}…")
    }
}

/// A table cell's text: on one line, cut at `cap`, and every `|` escaped so that it cannot end the cell.
pub fn cell(text: &str, cap: usize) -> String {
    escape(&cut(&one_line(text), cap))
}

/// `|` escaped as `\|` (a cell may hold one inside a code span too: GitHub's tables read the escape there).
pub fn escape(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The line that ends a table cut at its cap: how many rows it left out and the command that lists them.
pub fn more_line(left: usize, section: &str) -> String {
    format!("and {left} more: `fortis agents --section {section}`")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_joins_breaks_and_runs_of_space() {
        assert_eq!(one_line("  a\n  b\t\tc  "), "a b c");
        assert_eq!(one_line(""), "");
    }

    #[test]
    fn a_cut_ends_at_a_space_outside_code_and_counts_the_ellipsis() {
        assert_eq!(cut("short", 10), "short");
        assert_eq!(cut("one two three four", 10), "one two…");
        // the space inside the code span is not a place to cut
        assert_eq!(cut("ab `c d e f` g", 11), "ab…");
        assert!(cut(&"x".repeat(300), 200).chars().count() <= 200);
        assert_eq!(cut(&"é".repeat(5), 3), "é…");
        // a cut inside a code span closes it
        assert_eq!(cut("`abcdefghij`", 8), "`abcde`…");
        assert_eq!(cut("x `abcdefghij`", 8), "x…");
        for cap in [5, 50, 120, 200] {
            let long = "word `code span` ".repeat(40);
            assert!(cut(&long, cap).chars().count() <= cap, "{cap}");
        }
    }

    #[test]
    fn a_cell_escapes_its_bars() {
        assert_eq!(cell("a | b\nc", 120), "a \\| b c");
    }
}
