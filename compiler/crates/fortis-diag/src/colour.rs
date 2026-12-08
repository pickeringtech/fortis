//! The parts of a record's text, and their colours on a terminal: conformance/tools/record_colour.py for `fortisc`, whose
//! docstring states the rule (X-1363). tests/cases/records/colour.json checks both.

/// A part of the text (`error`, `code`, `place`, ...), or None for plain text, and the text itself.
pub type Span = (Option<&'static str>, String);

fn digits(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// The length of the identifier that starts `s`, or 0.
fn ident(s: &str) -> usize {
    if !s.bytes().next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') {
        return 0;
    }
    s.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count()
}

/// The length of the run of characters that starts `s` before ASCII white space.
fn word(s: &str) -> usize {
    s.bytes().position(|c| matches!(c, b' ' | b'\t'..=b'\r')).unwrap_or(s.len())
}

/// `s` without the number that ends it and the `sep` before that.
fn before_number<'s>(s: &'s str, sep: char) -> Option<&'s str> {
    let t = s.trim_end_matches(|c: char| c.is_ascii_digit());
    if t.len() == s.len() { None } else { t.strip_suffix(sep) }
}

/// Whether `s` is a file with a line and a column: `.+:N:N`.
fn located(s: &str) -> bool {
    before_number(s, ':').and_then(|s| before_number(s, ':')).is_some_and(|f| !f.is_empty())
}

fn level(word: &str) -> &'static str {
    match word {
        "info" => "info",
        "warn" | "warning" => "warning",
        _ => "error",
    }
}

struct Line(Vec<Span>);

impl Line {
    fn put(mut self, part: &'static str, text: &str) -> Line {
        self.0.push((Some(part), text.into()));
        self
    }

    fn plain(mut self, text: &str) -> Line {
        self.0.push((None, text.into()));
        self
    }

    /// A message: what it quotes in backticks, and the rest.
    fn quoted(mut self, mut text: &str) -> Line {
        while let Some((before, rest)) = text.split_once('`') {
            let Some((name, after)) = rest.split_once('`') else { break };
            self = self.plain(before).put("name", &format!("`{name}`"));
            text = after;
        }
        self.plain(text)
    }

    /// `... (name: value, name: value)...`: a log's fields or a failure's payload, at its first such bracket.
    fn pairs(self, text: &str) -> Line {
        let named = |s: &str| { let n = ident(s); n > 0 && s[n..].starts_with(": ") };
        let open = text.match_indices(" (").map(|(i, _)| i).find(|i| named(&text[i + 2..]) && text[i + 2..].rfind(')').is_some_and(|end| end >= ident(&text[i + 2..]) + 2));
        let Some(open) = open else { return self.quoted(text) };
        let inner = &text[open + 2..];
        let end = inner.rfind(')').unwrap_or(inner.len());
        let (mut fields, after) = (&inner[..end], &inner[end + 1..]);
        let mut out = self.quoted(&text[..open]).put("quiet", " (");
        loop {
            let cut = fields.match_indices(", ").map(|(i, _)| i).find(|i| named(&fields[i + 2..]));
            let pair = &fields[..cut.unwrap_or(fields.len())];
            let (name, value) = pair.split_once(": ").unwrap_or((pair, ""));
            out = out.put("label", name).put("quiet", ": ").put("value", value);
            let Some(cut) = cut else { break };
            out = out.put("quiet", ", ");
            fields = &fields[cut + 2..];
        }
        out.put("quiet", ")").quoted(after)
    }
}

/// `FILE:N:N: error CODE [RULE] (CLASS, STATUS): MESSAGE`.
fn diagnostic(line: &str) -> Option<Line> {
    line.match_indices(": ").find_map(|(i, _)| {
        let (place, rest) = (&line[..i], &line[i + 2..]);
        let (severity, rest) = rest.split_once(' ').filter(|(w, _)| matches!(*w, "error" | "warning"))?;
        if !located(place) || !rest.starts_with(['E', 'W']) || !rest[1..].starts_with('-') {
            return None;
        }
        let kind = rest[2..].bytes().take_while(u8::is_ascii_uppercase).count();
        let number = rest[2 + kind..].strip_prefix('-').map(digits).filter(|n| kind > 0 && *n > 0)?;
        let (code, rest) = rest.split_at(2 + kind + 1 + number);
        let class = 2 + rest.strip_prefix(" [")?.find(']')?;
        let inside = rest[class..].strip_prefix("] (")?;
        let end = inside.find(['(', ')']).filter(|e| inside[*e..].starts_with("):"))?;
        let (quiet, message) = rest.split_at(class + 3 + end + 2);
        (message.is_empty() || message.starts_with(' '))
            .then(|| Line(vec![]).put("place", place).put("quiet", ": ").put(level(severity), severity).plain(" ").put("code", code).put("quiet", quiet).quoted(message))
    })
}

/// `failure CODE in FUNCTION at FILE:N (name: value): MESSAGE`.
fn failure(line: &str) -> Option<Line> {
    let rest = line.strip_prefix("failure ")?;
    let (code, rest) = rest.split_at(word(rest));
    let rest = rest.strip_prefix(" in ").filter(|_| !code.is_empty())?;
    let (function, rest) = rest.split_at(word(rest));
    if function.is_empty() {
        return None;
    }
    let out = Line(vec![]).put("error", "failure").plain(" ").put("code", code).put("quiet", " in ").plain(function);
    let place = rest.strip_prefix(" at ").and_then(|at| {
        let token = &at[..word(at)];
        token.match_indices(':').map(|(i, _)| i).filter(|i| *i > 0 && digits(&token[i + 1..]) > 0).last().map(|i| i + 1 + digits(&token[i + 1..]))
    });
    Some(match place {
        Some(n) => out.put("quiet", " at ").put("place", &rest[4..4 + n]).pairs(&rest[4 + n..]),
        None => out.pairs(rest),
    })
}

/// `access: METHOD ROUTE STATUS in Ns failed CODE [request ID]`.
fn access(line: &str) -> Option<Line> {
    let rest = line.strip_prefix("access: ")?;
    let method = word(rest);
    let route = word(rest.get(method + 1..)?);
    let at = method + 1 + route + 1;
    let (status, after) = (rest.get(at..at + 3)?, rest.get(at + 3..)?);
    let took = word(after.strip_prefix(" in ")?);
    if method == 0 || route == 0 || took == 0 || digits(status) != 3 || !rest[method..].starts_with(' ') || !rest[at - 1..].starts_with(' ') {
        return None;
    }
    let how = match status.as_bytes()[0] { b'4' => "warning", b'5' => "error", _ => "pass" };
    let (time, tail) = after.split_at(4 + took);
    let out = Line(vec![]).put("quiet", "access:").plain(&format!(" {}", &rest[..at])).put(how, status).put("quiet", time);
    Some(match tail.strip_prefix(" failed ").map(|t| t.split_at(word(t))).filter(|(code, _)| !code.is_empty()) {
        Some((code, tail)) => out.put("quiet", " failed ").put("code", code).put("quiet", tail),
        None => out.put("quiet", tail),
    })
}

/// A correction's edit: `      FILE:N:N-N:N -> "TEXT"`.
fn edit(line: &str) -> Option<Line> {
    let rest = line.strip_prefix("      ")?;
    rest.match_indices(" -> ").map(|(i, _)| i).find(|i| {
        before_number(&rest[..*i], ':').and_then(|s| before_number(s, '-')).is_some_and(located)
    }).map(|i| Line(vec![]).plain("      ").put("place", &rest[..i]).put("quiet", " -> ").put("value", &rest[i + 4..]))
}

fn line_spans(line: &str) -> Line {
    let start = || Line(vec![]);
    if let Some(l) = diagnostic(line).or_else(|| failure(line)).or_else(|| access(line)) {
        return l;
    }
    for word in ["info", "warn", "error"] {
        if let Some(rest) = line.strip_prefix(word).and_then(|r| r.strip_prefix(':')).filter(|r| r.starts_with(' ')) {
            return start().put(level(word), word).put("quiet", ":").pairs(rest);
        }
    }
    for word in ["PASS", "FAIL", "ERROR"] {
        if let Some(rest) = line.strip_prefix(word).filter(|r| r.starts_with(' ')) {
            return start().put(if word == "PASS" { "pass" } else { "error" }, word).plain(rest);
        }
    }
    if let Some(l) = edit(line) {
        return l;
    }
    if let Some(rest) = line.strip_prefix("    ") {
        let n = ident(rest);
        if let Some(value) = rest[n..].strip_prefix(':').filter(|v| n > 0 && (v.is_empty() || v.starts_with(' '))) {
            return start().plain("    ").put("label", &rest[..n]).put("quiet", ":").put("value", value);
        }
    }
    for word in ["  note:", "  replay:"] {
        if let Some(rest) = line.strip_prefix(word).filter(|r| r.starts_with(' ')) {
            return start().put("quiet", word).plain(rest);
        }
    }
    match line.strip_prefix("defect") {
        Some(rest) if rest.starts_with(' ') => start().put("error", "defect").plain(rest),
        _ => start().plain(line),
    }
}

/// The parts of a record's text in order, neighbours of one part joined and empty ones left out.
pub fn spans(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let newline = (i > 0).then(|| (None, "\n".to_string()));
        for (part, piece) in newline.into_iter().chain(line_spans(line).0) {
            match out.last_mut() {
                _ if piece.is_empty() => {}
                Some((last, text)) if *last == part => text.push_str(&piece),
                _ => out.push((part, piece)),
            }
        }
    }
    out
}

/// A terminal's own colours, by number: its theme decides the shades.
fn ansi(part: &str) -> &'static str {
    match part {
        "error" => "1;31",
        "warning" => "1;33",
        "info" => "1;34",
        "pass" => "1;32",
        "place" => "36",
        "quiet" => "2",
        "label" => "35",
        "value" => "32",
        _ => "1",
    }
}

pub fn painted(text: &str) -> String {
    spans(text).into_iter().map(|(part, piece)| match part {
        Some(p) => format!("\x1b[{}m{piece}\x1b[0m", ansi(p)),
        None => piece,
    }).collect()
}

/// Whether a terminal shows colours and the reader has not turned them off (no-color.org).
pub fn wanted(terminal: bool) -> bool {
    terminal && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && std::env::var_os("TERM").is_some_and(|t| !t.is_empty() && t != "dumb")
}

/// The text for a stream that is a terminal or is not.
pub fn paint(text: String, terminal: bool) -> String {
    if wanted(terminal) { painted(&text) } else { text }
}
