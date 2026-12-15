//! Documentation runs and what their text says (P16; LR 3.7; X-1411): the one reading of a declaration's `//` run that
//! `fortis view`, `fortis trace`, `fortisc doc` and the language server share (LANG-03-07), and the Markdown facts read
//! from it: code spans (the references), fenced blocks, failure claims, the stated complexity and the summary.
//!
//! Everything here reads text; resolving a reference needs the checker's tables and is `crate::model`'s.
//!
//! **The run.** The comment lines directly above a declaration, or above its first aspect, with no blank line between,
//! joined by any comment lines between its aspects and its head. A line's text is what follows `//`, less one space
//! when one follows. An example marker on the run's first line (`// accept`, `// reject: …`, `// execute: …`,
//! `// illustrative`) and a tracing link line (`implements …`, `verifies …`, read as LR 4.1 reads one) are not text.
//! A module's run begins on its first line (after a marker line) and is followed by a blank line, an `import` or the
//! end of the file; a run directly above the module's first declaration is that declaration's.
//!
//! **The Markdown.** Code spans and fenced blocks are read as the documentation site's renderer reads them
//! (conformance/tools/site.py): a fence opens on a line of three or more backticks and a tag of word characters, and
//! closes on a line of at least as many backticks and nothing else; a paragraph's lines are joined with one space,
//! and a code span is a run of backticks, the shortest text after it, and the same run again, neither run touching a
//! further backtick. A span's index among the text's spans is the one a renderer that walks them in order meets.

/// A tracing link line: `implements` or `verifies`, its column, and every word after it with its column (LR 4.1,
/// X-1208). `fortis trace` reads link lines with this function.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub verb: &'static str,
    pub column: usize,
    pub words: Vec<(String, usize)>,
}

/// The link a raw source line holds, or None (tests/cases/trace/links.json). Columns count Unicode scalars from 1.
pub fn link_of(line: &str) -> Option<Link> {
    let chars: Vec<char> = line.chars().collect();
    let space = |c: char| c == ' ' || c == '\t';
    let mut i = chars.iter().take_while(|c| space(**c)).count();
    if chars.get(i) != Some(&'/') || chars.get(i + 1) != Some(&'/') {
        return None;
    }
    i += 2;
    while chars.get(i).is_some_and(|c| space(*c)) {
        i += 1;
    }
    let start = i;
    while chars.get(i).is_some_and(|c| !space(*c)) {
        i += 1;
    }
    let verb: String = chars[start..i].iter().collect();
    let verb = match verb.as_str() {
        "implements" => "implements",
        "verifies" => "verifies",
        _ => return None,
    };
    if !chars.get(i).is_some_and(|c| space(*c)) {
        return None;
    }
    let mut words = Vec::new();
    while i < chars.len() {
        if space(chars[i]) || chars[i] == ',' {
            i += 1;
            continue;
        }
        let at = i;
        while i < chars.len() && !space(chars[i]) && chars[i] != ',' {
            i += 1;
        }
        words.push((chars[at..i].iter().collect::<String>(), at + 1));
    }
    let first = words.first()?;
    if !(first.0.starts_with(|c: char| c.is_ascii_uppercase()) && first.0.contains('-')) {
        return None;
    }
    Some(Link { verb, column: start + 1, words })
}

/// Whether a comment's text (after `//`, trimmed) is an example marker (LR 0): `accept`, `reject: …`, `execute: …` or
/// `illustrative`, alone or before a `:`.
pub fn is_marker(text: &str) -> bool {
    let t = text.trim();
    ["accept", "reject", "execute", "illustrative"].iter().any(|m| t == *m || t.strip_prefix(m).is_some_and(|r| r.starts_with(':')))
}

/// A comment line's text and the column (scalars, from 1) its text starts at: what follows `//`, less one space when
/// one follows. None for a line that is not a comment line.
pub fn comment_text(line: &str) -> Option<(String, usize)> {
    let lead = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
    let rest: String = line.chars().skip(lead).collect();
    let after = rest.strip_prefix("//")?;
    let (text, skip) = match after.strip_prefix(' ') {
        Some(t) => (t, 1),
        None => (after, 0),
    };
    let text = text.strip_suffix('\r').unwrap_or(text);
    Some((text.to_string(), lead + 3 + skip))
}

/// One documentation run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    /// the text lines joined with `\n`
    pub text: String,
    /// the source line of each text line
    pub lines: Vec<usize>,
    /// the column (scalars, from 1) where each text line starts in its source line
    pub columns: Vec<usize>,
    /// the run's link lines, with their source lines (LR 4.1)
    pub links: Vec<(usize, Link)>,
    /// the source lines the run covers, link lines and a marker included
    pub first: usize,
    pub last: usize,
}

impl Run {
    /// The source place of a character of the text: its text line (from 0) and its column in that line (scalars, from
    /// 0), as a source line and column (from 1).
    pub fn place(&self, line: usize, column: usize) -> (usize, usize) {
        (self.lines.get(line).copied().unwrap_or(self.first), self.columns.get(line).copied().unwrap_or(1) + column)
    }

    fn of(source_lines: &[usize], raw: &[&str]) -> Option<Run> {
        let mut run = Run { first: *source_lines.first()?, last: *source_lines.last()?, ..Default::default() };
        let mut texts = Vec::new();
        for (k, &l) in source_lines.iter().enumerate() {
            let line = raw.get(l - 1).copied().unwrap_or("");
            let Some((text, column)) = comment_text(line) else { continue };
            if k == 0 && is_marker(&text) {
                continue;
            }
            if let Some(link) = link_of(line) {
                run.links.push((l, link));
                continue;
            }
            texts.push(text);
            run.lines.push(l);
            run.columns.push(column);
        }
        run.text = texts.join("\n");
        Some(run)
    }
}

fn is_comment_line(line: &str) -> bool {
    line.trim_start_matches([' ', '\t']).starts_with("//")
}

/// The run of a declaration whose first line, its aspects included, is `start_line` and whose own first line after
/// its aspects is `head_line`: the comment lines directly above `start_line`, then the comment lines between its
/// aspects and its head. None when it has none.
pub fn run_at(raw: &[&str], start_line: usize, head_line: usize) -> Option<Run> {
    let mut first = start_line;
    while first > 1 && raw.get(first - 2).is_some_and(|l| is_comment_line(l)) {
        first -= 1;
    }
    let mut lines: Vec<usize> = (first..start_line).collect();
    lines.extend((start_line..head_line).filter(|l| raw.get(l - 1).is_some_and(|t| is_comment_line(t))));
    if lines.is_empty() {
        return None;
    }
    Run::of(&lines, raw)
}

/// A module's documentation: the comment run that begins on its first line, after a marker line if any, and is
/// followed by a blank line, an `import` or the end of the file. None when the run touches a declaration (it is that
/// declaration's) or there is none.
pub fn module_run(raw: &[&str]) -> Option<Run> {
    let mut at = 1;
    if raw.first().and_then(|l| comment_text(l)).is_some_and(|(t, _)| is_marker(&t)) {
        at = 2;
    }
    let start = at;
    while raw.get(at - 1).is_some_and(|l| is_comment_line(l)) {
        at += 1;
    }
    if at == start {
        return None;
    }
    let next = raw.get(at - 1).map(|l| l.trim());
    let ends = match next {
        None => true,
        Some(t) => t.is_empty() || t == "import" || t.starts_with("import ") || t.starts_with("import\t"),
    };
    if !ends {
        return None;
    }
    let lines: Vec<usize> = (start..at).collect();
    Run::of(&lines, raw).filter(|r| !r.lines.is_empty())
}

/// A code span of a documentation text.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// its index among the text's spans, from 0
    pub index: usize,
    /// its text between the backticks, as written (a line break inside it read as a space)
    pub text: String,
    /// the text line (from 0) and column (scalars, from 0) of its first character after the backticks
    pub line: usize,
    pub column: usize,
    /// the text line and column of its opening backtick
    pub open_line: usize,
    pub open_column: usize,
    /// the paragraph it is in (an index), and the paragraph's text before it since the previous span ended (or the
    /// paragraph began): what a failure claim is read from
    pub paragraph: usize,
    pub before: String,
    /// whether the span lies on one text line
    pub single_line: bool,
}

/// A fenced block of a documentation text.
#[derive(Clone, Debug, PartialEq)]
pub struct Fence {
    /// its tag (`fortis`, `text`), empty when it has none
    pub tag: String,
    /// the text line (from 0) of its opening line, and the column (scalars, from 0) where the tag starts there
    pub line: usize,
    pub tag_column: usize,
    /// its body, the opening line's indentation removed from each line
    pub body: String,
    /// whether a closing line ends it
    pub closed: bool,
}

/// The facts of a documentation text's Markdown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Markdown {
    pub spans: Vec<Span>,
    pub fences: Vec<Fence>,
    /// each text line with its code spans and fenced blocks blanked (each of their characters a space)
    pub prose: Vec<String>,
}

fn opening_fence(line: &str) -> Option<(usize, usize, String, usize)> {
    // (indent, backticks, tag, the tag's column): `^(\s*)(`{3,})([\w-]*)\s*$`, as site.py opens one
    let chars: Vec<char> = line.chars().collect();
    let indent = chars.iter().take_while(|c| c.is_whitespace()).count();
    let ticks = chars[indent..].iter().take_while(|c| **c == '`').count();
    if ticks < 3 {
        return None;
    }
    let at = indent + ticks;
    let tag: String = chars[at..].iter().take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '-').collect();
    let rest = &chars[at + tag.chars().count()..];
    if !rest.iter().all(|c| c.is_whitespace()) {
        return None;
    }
    Some((indent, ticks, tag, at))
}

fn closing_fence(line: &str, ticks: usize) -> bool {
    let t = line.trim();
    t.chars().count() >= ticks && t.chars().all(|c| c == '`')
}

/// Where a list item, a heading, a quote or a table starts a block of its own, so a paragraph ends before it (as
/// site.py's `blocks` ends one).
fn starts_block(line: &str) -> bool {
    let t = line.trim();
    if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
        return true;
    }
    if t.starts_with('>') || t.starts_with('|') || t.starts_with("```") || t.starts_with("<!--") {
        return true;
    }
    let mut cs = t.chars();
    match cs.next() {
        Some('-' | '*' | '+') => cs.next().is_some_and(char::is_whitespace),
        Some(c) if c.is_ascii_digit() => {
            let rest: String = t.chars().skip_while(|c| c.is_ascii_digit()).collect();
            (rest.starts_with('.') || rest.starts_with(')')) && rest.chars().nth(1).is_some_and(char::is_whitespace)
        }
        _ => false,
    }
}

/// The first code span of `chars` at or after `from`: (open, ticks, content start, content end, end), as the regular
/// expression `(`+)(.+?)(?<!`)\1(?!`)` finds it.
fn next_span(chars: &[char], from: usize) -> Option<(usize, usize, usize, usize, usize)> {
    let n = chars.len();
    for i in from..n {
        if chars[i] != '`' {
            continue;
        }
        let run = chars[i..].iter().take_while(|c| **c == '`').count();
        for k in (1..=run).rev() {
            let cs = i + k;
            let mut j = cs + 1;
            while j + k <= n {
                if chars[j..j + k].iter().all(|c| *c == '`') && chars[j - 1] != '`' && (j + k == n || chars[j + k] != '`') {
                    return Some((i, k, cs, j, j + k));
                }
                j += 1;
            }
        }
    }
    None
}

/// The code spans, fenced blocks and prose of a documentation text.
pub fn markdown(text: &str) -> Markdown {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Markdown { prose: lines.iter().map(|l| l.to_string()).collect(), ..Default::default() };
    let blank = |out: &mut Markdown, line: usize, from: usize, to: usize| {
        let chars: Vec<char> = out.prose[line].chars().collect();
        out.prose[line] = chars.iter().enumerate().map(|(k, c)| if k >= from && k < to { ' ' } else { *c }).collect();
    };
    let mut paragraphs: Vec<Vec<usize>> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some((indent, ticks, tag, tag_column)) = opening_fence(lines[i]) {
            let mut j = i + 1;
            while j < lines.len() && !closing_fence(lines[j], ticks) {
                j += 1;
            }
            let body: Vec<String> = lines[i + 1..j.min(lines.len())].iter().map(|l| {
                let lead = l.chars().take_while(|c| c.is_whitespace()).count().min(indent);
                l.chars().skip(lead).collect()
            }).collect();
            out.fences.push(Fence { tag, line: i, tag_column, body: body.join("\n"), closed: j < lines.len() });
            for k in i..=j.min(lines.len() - 1) {
                let len = lines[k].chars().count();
                blank(&mut out, k, 0, len);
            }
            i = j + 1;
            continue;
        }
        if lines[i].trim().is_empty() {
            i += 1;
            continue;
        }
        let mut para = vec![i];
        let mut j = i + 1;
        while j < lines.len() && !lines[j].trim().is_empty() && !starts_block(lines[j]) && opening_fence(lines[j]).is_none() {
            para.push(j);
            j += 1;
        }
        paragraphs.push(para);
        i = j;
    }
    for (p, para) in paragraphs.iter().enumerate() {
        // the paragraph's lines joined with one space, each character's (line, column) kept
        let mut chars: Vec<char> = Vec::new();
        let mut at: Vec<(usize, usize)> = Vec::new();
        for (k, &l) in para.iter().enumerate() {
            if k > 0 {
                chars.push(' ');
                at.push((l, usize::MAX));
            }
            for (c, ch) in lines[l].chars().enumerate() {
                chars.push(ch);
                at.push((l, c));
            }
        }
        let mut from = 0;
        while let Some((open, _, cs, ce, end)) = next_span(&chars, from) {
            let content: String = chars[cs..ce].iter().collect();
            let before: String = chars[from..open].iter().collect();
            let (line, column) = at[cs];
            let (line, column) = if column == usize::MAX { (line, 0) } else { (line, column) };
            let single_line = at[open..end].iter().all(|(l, c)| *l == at[open].0 && *c != usize::MAX);
            out.spans.push(Span { index: out.spans.len(), text: content, line, column, open_line: at[open].0, open_column: at[open].1, paragraph: p, before, single_line });
            for k in open..end {
                let (l, c) = at[k];
                if c != usize::MAX {
                    blank(&mut out, l, c, c + 1);
                }
            }
            from = end;
        }
    }
    out
}

/// The names of a span's text when it is a name path: names joined by `.`, optionally followed by an argument list in
/// parentheses, which is ignored (`Config.load(environment)`). None for any other text (`List[Line]`, `--file`).
pub fn name_path(text: &str) -> Option<Vec<String>> {
    let t = text.trim();
    let path = match t.find('(') {
        Some(i) => {
            if !t.ends_with(')') {
                return None;
            }
            &t[..i]
        }
        None => t,
    };
    if path.is_empty() {
        return None;
    }
    let names: Vec<String> = path.split('.').map(str::to_string).collect();
    let ident = |n: &str| {
        let mut cs = n.chars();
        cs.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    names.iter().all(|n| ident(n)).then_some(names)
}

/// The indexes of the spans that are failure claims: a span directly after the word `fails` (any case, optionally
/// followed by `with`), or after another claim with only `,`, `or`, `and` and spaces between, in one paragraph.
/// `never fails`, `cannot fails` and `not fails` start none (`not fail` and `cannot fail` have no `fails`).
pub fn claims(spans: &[Span]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for (k, s) in spans.iter().enumerate() {
        let chained = k > 0
            && out.last() == Some(&(k - 1))
            && spans[k - 1].paragraph == s.paragraph
            && s.before.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).all(|w| w == "or" || w == "and");
        let words: Vec<String> = s.before.split_whitespace().map(|w| w.to_lowercase()).collect();
        let mut n = words.len();
        if n > 0 && words[n - 1] == "with" {
            n -= 1;
        }
        let after_fails = n > 0 && words[n - 1] == "fails" && !(n > 1 && matches!(words[n - 2].as_str(), "never" | "not" | "cannot"));
        let fresh = after_fails && !s.before.trim_end().ends_with(',');
        if chained || fresh {
            out.push(k);
        }
    }
    out
}

/// The stated complexity: the first `O(…)` of the text's prose (code spans and fenced blocks left out), with balanced
/// parentheses on one line, as written (`O(n log n)`).
pub fn stated(md: &Markdown) -> Option<String> {
    for line in &md.prose {
        let chars: Vec<char> = line.chars().collect();
        for i in 0..chars.len() {
            if chars[i] != 'O' || chars.get(i + 1) != Some(&'(') {
                continue;
            }
            if i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_') {
                continue;
            }
            let mut depth = 0usize;
            for j in i + 1..chars.len() {
                match chars[j] {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(chars[i..=j].iter().collect());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    None
}

/// The summary: the first sentence of the first paragraph of prose, on one line: the text up to the first `. `
/// followed by an upper-case letter outside a code span (`fortis run . Ada` ends no sentence; D-2840), or the whole
/// paragraph.
pub fn summary(text: &str) -> String {
    let mut para: Vec<&str> = Vec::new();
    let mut in_fence: Option<usize> = None;
    for line in text.split('\n') {
        if let Some(t) = in_fence {
            if closing_fence(line, t) {
                in_fence = None;
            }
            continue;
        }
        if let Some((_, t, _, _)) = opening_fence(line) {
            if !para.is_empty() {
                break;
            }
            in_fence = Some(t);
            continue;
        }
        if line.trim().is_empty() {
            if para.is_empty() {
                continue;
            }
            break;
        }
        para.push(line.trim());
    }
    let joined = para.join(" ");
    let chars: Vec<char> = joined.chars().collect();
    let mut code = false;
    for i in 0..chars.len() {
        if chars[i] == '`' {
            code = !code;
        }
        if !code && chars[i] == '.' && chars.get(i + 1) == Some(&' ') && chars.get(i + 2).is_some_and(|c| c.is_uppercase()) {
            return chars[..=i].iter().collect();
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<&str> {
        s.split('\n').collect()
    }

    #[test]
    fn a_run_is_the_comment_lines_above_and_between_aspects() {
        let src = "// accept\n// A box.\n//\n//   indented\n@mark\n// between\nexport class Box {}\n";
        let run = run_at(&lines(src), 5, 7).unwrap();
        assert_eq!(run.text, "A box.\n\n  indented\nbetween");
        assert_eq!(run.lines, vec![2, 3, 4, 6]);
        assert_eq!(run.columns, vec![4, 3, 4, 4]);
        // a blank line ends a run
        assert!(run_at(&lines("// gone\n\nfunc f() {}\n"), 3, 3).is_none());
    }

    #[test]
    fn markers_and_link_lines_are_not_text() {
        let src = "// reject: E-TYP-001\n// Does it.\n// implements SHOP-1, SHOP-2\n// verifies is a word here\nfunc f() {}\n";
        let run = run_at(&lines(src), 5, 5).unwrap();
        assert_eq!(run.text, "Does it.\nverifies is a word here");
        assert_eq!(run.links.len(), 1);
        assert_eq!(run.links[0].1.words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), vec!["SHOP-1", "SHOP-2"]);
        // a marker is only a marker on the run's first line
        assert_eq!(run_at(&lines("// A.\n// accept\nfunc f() {}\n"), 3, 3).unwrap().text, "A.\naccept");
    }

    #[test]
    fn a_module_run_ends_at_a_blank_line_or_an_import() {
        assert_eq!(module_run(&lines("// The module.\nimport fortis.host\n")).unwrap().text, "The module.");
        assert_eq!(module_run(&lines("// accept\n// The module.\n\nfunc f() {}\n")).unwrap().lines, vec![2]);
        assert_eq!(module_run(&lines("// The module.\n")).unwrap().text, "The module.");
        // directly above the first declaration: the declaration's
        assert!(module_run(&lines("// f's.\nfunc f() {}\n")).is_none());
        assert!(module_run(&lines("func f() {}\n")).is_none());
    }

    #[test]
    fn spans_are_read_as_the_site_reads_them() {
        let md = markdown("See `A.b` and ``x ` y``,\nthen `Config.load(\nenvironment)`.\n\n```fortis\nlet `q` = 1\n```\n- `item`");
        let got: Vec<(usize, &str, usize, usize)> = md.spans.iter().map(|s| (s.index, s.text.as_str(), s.line, s.column)).collect();
        assert_eq!(got, vec![(0, "A.b", 0, 5), (1, "x ` y", 0, 16), (2, "Config.load( environment)", 1, 6), (3, "item", 7, 3)]);
        assert_eq!(md.fences.len(), 1);
        assert_eq!((md.fences[0].tag.as_str(), md.fences[0].line, md.fences[0].body.as_str()), ("fortis", 4, "let `q` = 1"));
        assert_eq!(md.prose[0], "See       and          ,");
    }

    #[test]
    fn name_paths_and_their_arguments() {
        assert_eq!(name_path("AccountName.parse"), Some(vec!["AccountName".into(), "parse".into()]));
        assert_eq!(name_path(" toJson() "), Some(vec!["toJson".into()]));
        assert_eq!(name_path("Config.load(environment, files)"), Some(vec!["Config".into(), "load".into()]));
        for text in ["List[Line]", "assets:bank:current", "-42", "--file", "a.", "", "f(x"] {
            assert_eq!(name_path(text), None, "{text}");
        }
    }

    #[test]
    fn failure_claims_follow_fails() {
        let md = markdown("Fails `A` or `B`, and `C`; see `D`. It never fails `E`. It fails with `F` and then `G` fails `H`.");
        let claimed: Vec<String> = claims(&md.spans).into_iter().map(|k| md.spans[k].text.clone()).collect();
        assert_eq!(claimed, vec!["A", "B", "C", "F", "H"]);
    }

    #[test]
    fn the_stated_complexity_and_the_summary() {
        let md = markdown("Sorted, stable: O(n log n) calls of `O(1)`.\n\nThen O(1).");
        assert_eq!(stated(&md), Some("O(n log n)".into()));
        assert_eq!(stated(&markdown("`O(n)` only, and FOO(1)")), None);
        assert_eq!(summary("A validated name. Built only by `parse`.\nMore."), "A validated name.");
        assert_eq!(summary("One line\ncontinued, e.g. this.\n\nSecond."), "One line continued, e.g. this.");
        assert_eq!(summary("```text\nx\n```\nAfter the block."), "After the block.");
        // D-2840: a sentence does not end inside a code span
        assert_eq!(summary("Greets whoever you name: `fortis run . Ada`. Then more."), "Greets whoever you name: `fortis run . Ada`.");
        assert_eq!(summary("Run `a. B` and `c`. Done."), "Run `a. B` and `c`.");
    }
}
