//! A failure's message (Language Reference 10.3): the `message` of an `error` declaration is a template, stored
//! as written between its quotes, and rendered when the failure is displayed. Each `${name}` that names a payload
//! field becomes that field's text, as the record's `payload` shows it; any other text is kept as it is. The
//! development VM and native code render through this one function; the interpreter's `render_message` is the
//! same rule (D-340).

/// A program's own exit statuses, the same on the interpreter, the VM and native code (D-59.2; X-1217). They are
/// not the toolchain's (Programme 9.2): 0 success, 1 a failure escapes `main` (LR 4.6), 2 a dynamic check stopped
/// the program, 3 a defect (LR 10.8).
pub const EXIT_FAILURE: i32 = 1;
pub const EXIT_DYNAMIC: i32 = 2;
pub const EXIT_DEFECT: i32 = 3;

/// The rule a `runtime-failure` record cites on every backend: a failure's code, payload, origin and causes (LR 10.3)
/// and its report (LR 10.6). A `defect` record cites LANG-10-06 (D-57.1).
pub const FAILURE_RULE: &str = "LANG-10-07";

/// The text a person reads for a `runtime-failure` record, carrying nothing the record does not (PROG-DIA-07):
/// `failure CODE in FUNCTION at FILE:LINE (FIELD: VALUE, …): MESSAGE`, then one `  note: …` line per annotation,
/// oldest first (LR 10.6; D-57.10). The place is left out for a failure with no line in the program, the payload when
/// it is empty and the message when it is empty. Every text in it goes through `text_value`, the code and the place
/// as well as the payload, the message and the notes: an `error`'s code is the program's text too (X-1295; D-1961).
/// The interpreter's `records.render` is the same rule.
pub fn failure_text<K: AsRef<str>, V: AsRef<str>, A: AsRef<str>>(code: &str, function: &str, place: Option<(&str, u32)>, payload: &[(K, V)], message: &str, annotations: &[A]) -> String {
    let mut out = format!("failure {} in {}", text_value(code), text_value(function));
    if let Some((file, line)) = place.filter(|(_, line)| *line > 0) {
        out.push_str(&format!(" at {}:{line}", text_value(file)));
    }
    if !payload.is_empty() {
        let shown: Vec<String> = payload.iter().map(|(k, v)| format!("{}: {}", k.as_ref(), text_value(v.as_ref()))).collect();
        out.push_str(&format!(" ({})", shown.join(", ")));
    }
    if !message.is_empty() {
        out.push_str(&format!(": {}", text_value(message)));
    }
    for a in annotations {
        out.push_str(&format!("\n  note: {}", text_value(a.as_ref())));
    }
    out
}

/// A program's text as a record's text form shows it (LR 10.3, 13; X-1228, D-1759): each control character and each
/// line or paragraph separator is escaped, so the text of one record never breaks a line, starts another record's line
/// or drives the terminal. The line feed, tab, carriage return and NUL are written as Fortis writes them (`\n`, `\t`,
/// `\r`, `\0`, LR 3.5); any other control character, C0, DEL or C1, and U+2028 and U+2029, as `\u{HEX}` (X-1295;
/// D-1962). Everything else, a backslash included, is kept. The JSON record keeps the characters themselves. The
/// interpreter's `records.text_value` is the same rule.
pub fn text_value(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(escaped) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if escaped(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Whether a record's text escapes `c` (`text_value`): a control character (Unicode category Cc: C0, DEL and C1, the
/// next line U+0085 among them), or the line separator U+2028 or the paragraph separator U+2029 (categories Zl and Zp),
/// which are not control characters but end a line for a reader that splits on Unicode's line boundaries (X-1295).
pub fn escaped(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// The template with each `${name}` that names a payload field replaced by that field's text.
pub fn render_message<K: AsRef<str>, V: AsRef<str>>(template: &str, payload: &[(K, V)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match payload.iter().find(|(k, _)| k.as_ref() == name) {
                    Some((_, v)) => out.push_str(v.as_ref()),
                    None => {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[at..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::render_message;

    #[test]
    fn renders_payload_fields() {
        let p = [("n", "3"), ("who", "ann")];
        assert_eq!(render_message("late ${n}", &p), "late 3");
        assert_eq!(render_message("${who} is ${n} late, ${n}", &p), "ann is 3 late, 3");
        assert_eq!(render_message("no ${field} here", &p), "no ${field} here");
        assert_eq!(render_message("open ${n", &p), "open ${n");
        assert_eq!(render_message("", &p), "");
    }
}
