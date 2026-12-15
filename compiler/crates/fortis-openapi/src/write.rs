//! The document's JSON: a value whose objects keep their keys in the order they were built, written with two spaces of
//! indentation, `": "` between a key and its value, a line feed after each line and at the end. These are the bytes
//! Python's `json.dumps(value, indent=2, ensure_ascii=False) + "\n"` writes for the same value, so a tool may read the
//! document and write it back to compare it.

/// A JSON value; an object is its members in order, each key once.
#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Int(i128),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    pub fn str(s: impl Into<String>) -> J {
        J::Str(s.into())
    }

    pub fn obj() -> J {
        J::Obj(Vec::new())
    }

    /// The object with `key` set to `value`: a key it holds keeps its place.
    pub fn with(mut self, key: &str, value: J) -> J {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: &str, value: J) {
        if let J::Obj(members) = self {
            match members.iter_mut().find(|(k, _)| k == key) {
                Some(m) => m.1 = value,
                None => members.push((key.to_string(), value)),
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut J> {
        match self {
            J::Obj(members) => members.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<J> {
        match self {
            J::Obj(members) => members.iter().position(|(k, _)| k == key).map(|i| members.remove(i).1),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The document's text.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        write(self, 0, &mut out);
        out.push('\n');
        out
    }

    /// One line, with Python's default separators (`", "` and `": "`), for messages and tests.
    pub fn line(&self) -> String {
        let mut out = String::new();
        write_line(self, &mut out);
        out
    }
}

impl J {
    /// Read a JSON text whose numbers are integers (a document, a case table): its objects keep their keys' order.
    pub fn parse(text: &str) -> Result<J, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        let v = value(&chars, &mut i)?;
        space(&chars, &mut i);
        if i != chars.len() {
            return Err(format!("text after the value at {i}"));
        }
        Ok(v)
    }

    pub fn as_arr(&self) -> Option<&Vec<J>> {
        match self {
            J::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&Vec<(String, J)>> {
        match self {
            J::Obj(members) => Some(members),
            _ => None,
        }
    }

    /// Objects compared as sets of members, as JSON compares them.
    pub fn same(&self, other: &J) -> bool {
        match (self, other) {
            (J::Obj(a), J::Obj(b)) => a.len() == b.len() && a.iter().all(|(k, v)| other.get(k).is_some_and(|w| v.same(w))),
            (J::Arr(a), J::Arr(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y)),
            _ => self == other,
        }
    }
}

fn space(c: &[char], i: &mut usize) {
    while *i < c.len() && c[*i].is_whitespace() {
        *i += 1;
    }
}

fn value(c: &[char], i: &mut usize) -> Result<J, String> {
    space(c, i);
    let word = |i: &mut usize, w: &str, v: J| -> Result<J, String> {
        if c[*i..].iter().take(w.len()).collect::<String>() == w {
            *i += w.len();
            Ok(v)
        } else {
            Err(format!("unexpected text at {i}"))
        }
    };
    match c.get(*i) {
        None => Err("no value".into()),
        Some('{') => {
            *i += 1;
            let mut members = Vec::new();
            space(c, i);
            if c.get(*i) == Some(&'}') {
                *i += 1;
                return Ok(J::Obj(members));
            }
            loop {
                space(c, i);
                let J::Str(k) = value(c, i)? else { return Err(format!("a key at {i}")) };
                space(c, i);
                if c.get(*i) != Some(&':') {
                    return Err(format!("`:` at {i}"));
                }
                *i += 1;
                members.push((k, value(c, i)?));
                space(c, i);
                match c.get(*i) {
                    Some(',') => *i += 1,
                    Some('}') => {
                        *i += 1;
                        return Ok(J::Obj(members));
                    }
                    _ => return Err(format!("`,` or `}}` at {i}")),
                }
            }
        }
        Some('[') => {
            *i += 1;
            let mut items = Vec::new();
            space(c, i);
            if c.get(*i) == Some(&']') {
                *i += 1;
                return Ok(J::Arr(items));
            }
            loop {
                items.push(value(c, i)?);
                space(c, i);
                match c.get(*i) {
                    Some(',') => *i += 1,
                    Some(']') => {
                        *i += 1;
                        return Ok(J::Arr(items));
                    }
                    _ => return Err(format!("`,` or `]` at {i}")),
                }
            }
        }
        Some('"') => {
            *i += 1;
            let mut s = String::new();
            while let Some(&ch) = c.get(*i) {
                *i += 1;
                match ch {
                    '"' => return Ok(J::Str(s)),
                    '\\' => {
                        let e = c.get(*i).copied().ok_or("an escape")?;
                        *i += 1;
                        match e {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            'b' => s.push('\u{8}'),
                            'f' => s.push('\u{c}'),
                            'u' => {
                                let hex: String = c[*i..(*i + 4).min(c.len())].iter().collect();
                                *i += 4;
                                let mut n = u32::from_str_radix(&hex, 16).map_err(|e| e.to_string())?;
                                if (0xD800..0xDC00).contains(&n) && c.get(*i) == Some(&'\\') {
                                    let low: String = c[(*i + 2).min(c.len())..(*i + 6).min(c.len())].iter().collect();
                                    *i += 6;
                                    let low = u32::from_str_radix(&low, 16).map_err(|e| e.to_string())?;
                                    n = 0x10000 + ((n - 0xD800) << 10) + (low - 0xDC00);
                                }
                                s.push(char::from_u32(n).ok_or("a scalar")?);
                            }
                            other => s.push(other),
                        }
                    }
                    other => s.push(other),
                }
            }
            Err("an unterminated string".into())
        }
        Some('t') => word(i, "true", J::Bool(true)),
        Some('f') => word(i, "false", J::Bool(false)),
        Some('n') => word(i, "null", J::Null),
        Some(_) => {
            let start = *i;
            while *i < c.len() && (c[*i] == '-' || c[*i].is_ascii_digit()) {
                *i += 1;
            }
            let t: String = c[start..*i].iter().collect();
            t.parse::<i128>().map(J::Int).map_err(|e| format!("number `{t}` at {start}: {e}"))
        }
    }
}

fn indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write(v: &J, depth: usize, out: &mut String) {
    match v {
        J::Arr(items) if !items.is_empty() => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                indent(depth + 1, out);
                write(item, depth + 1, out);
            }
            out.push('\n');
            indent(depth, out);
            out.push(']');
        }
        J::Obj(members) if !members.is_empty() => {
            out.push('{');
            for (i, (k, item)) in members.iter().enumerate() {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                indent(depth + 1, out);
                string(k, out);
                out.push_str(": ");
                write(item, depth + 1, out);
            }
            out.push('\n');
            indent(depth, out);
            out.push('}');
        }
        _ => write_line(v, out),
    }
}

fn write_line(v: &J, out: &mut String) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Int(i) => out.push_str(&i.to_string()),
        J::Str(s) => string(s, out),
        J::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_line(item, out);
            }
            out.push(']');
        }
        J::Obj(members) => {
            out.push('{');
            for (i, (k, item)) in members.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                string(k, out);
                out.push_str(": ");
                write_line(item, out);
            }
            out.push('}');
        }
    }
}

/// A JSON string as Python writes it without `ensure_ascii`: `"` and `\` escaped, the control characters U+0000 to
/// U+001F by their short escapes or `\u00XX`, every other scalar as itself.
fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::J;

    #[test]
    fn it_writes_what_python_writes_with_two_spaces() {
        let v = J::obj()
            .with("b", J::Int(1))
            .with("a", J::Arr(vec![J::str("x\"\n\u{1}é"), J::Null, J::Bool(true)]))
            .with("e", J::obj())
            .with("f", J::Arr(vec![]))
            .with("g", J::obj().with("h", J::Int(-9223372036854775808)));
        // json.dumps({"b": 1, "a": ["x\"\n\u0001é", None, True], "e": {}, "f": [], "g": {"h": -9223372036854775808}}, indent=2, ensure_ascii=False)
        let want = "{\n  \"b\": 1,\n  \"a\": [\n    \"x\\\"\\n\\u0001é\",\n    null,\n    true\n  ],\n  \"e\": {},\n  \"f\": [],\n  \"g\": {\n    \"h\": -9223372036854775808\n  }\n}\n";
        assert_eq!(v.pretty(), want);
    }

    #[test]
    fn what_it_writes_it_reads_back() {
        let v = J::obj().with("a", J::Arr(vec![J::Int(18446744073709551615), J::Int(-1), J::str("q\"\\\n\u{1}é😀"), J::Null, J::Bool(false)])).with("b", J::obj());
        assert_eq!(J::parse(&v.pretty()), Ok(v.clone()));
        assert_eq!(J::parse("\"\\ud83d\\ude00\""), Ok(J::str("😀")));
        assert!(J::parse("{\"a\": 1} x").is_err());
        assert!(J::parse("{\"b\": 1, \"a\": 2}").unwrap().same(&J::parse("{\"a\": 2, \"b\": 1}").unwrap()));
    }

    #[test]
    fn a_key_set_twice_keeps_its_first_place() {
        let v = J::obj().with("a", J::Int(1)).with("b", J::Int(2)).with("a", J::Int(3));
        assert_eq!(v.line(), "{\"a\": 3, \"b\": 2}");
    }
}
