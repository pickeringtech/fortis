//! The service's JSON: reading an item body (`{"name": ..., "stock": ...}`) with the outcomes the contract fixes, and
//! writing responses and records. No JSON crate is vendored, so this is a strict RFC 8259 reader for what the service
//! accepts.

/// Why a body was refused: the 422 problem's `code`.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// not JSON, not an object, a key missing or repeated, or a value of the wrong type
    Invalid,
    /// a key that is not a field of the body
    UnknownField,
    /// a value outside its field's range
    OutOfRange,
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::Invalid => "codec.invalid",
            Refusal::UnknownField => "codec.unknown_field",
            Refusal::OutOfRange => "refinement.out_of_range",
        }
    }
}

/// An item body: `name` has 1 to 40 Unicode scalar values, `stock` is 0 to 1,000,000.
#[derive(Debug, PartialEq, Eq)]
pub struct ItemBody {
    pub name: String,
    pub stock: i64,
}

pub const NAME_SCALARS: std::ops::RangeInclusive<usize> = 1..=40;
pub const STOCK: std::ops::RangeInclusive<i64> = 0..=1_000_000;

enum Value {
    Str(String),
    Int(i64),
    Other,
}

/// Reads an item body. An unknown key is reported before anything else; then each field in declaration order
/// (`name`, then `stock`) is decoded and its range checked.
pub fn item_body(text: &[u8]) -> Result<ItemBody, Refusal> {
    let text = std::str::from_utf8(text).map_err(|_| Refusal::Invalid)?;
    let mut r = Reader { s: text.as_bytes(), i: 0 };
    r.ws();
    let members = r.object().ok_or(Refusal::Invalid)?;
    r.ws();
    if r.i != r.s.len() {
        return Err(Refusal::Invalid);
    }
    if members.iter().any(|(k, _)| k != "name" && k != "stock") {
        return Err(Refusal::UnknownField);
    }
    // each field exactly once; the values are moved into a slot per field, counted, and never copied or collected
    let (mut name, mut names, mut stock, mut stocks) = (None, 0u32, None, 0u32);
    for (k, v) in members {
        if k == "name" {
            name = Some(v);
            names += 1;
        } else {
            stock = Some(v);
            stocks += 1;
        }
    }
    let one = |found: Option<Value>, seen: u32| if seen == 1 { found.ok_or(Refusal::Invalid) } else { Err(Refusal::Invalid) };
    let name = match one(name, names)? {
        Value::Str(s) => s,
        _ => return Err(Refusal::Invalid),
    };
    if !NAME_SCALARS.contains(&name.chars().count()) {
        return Err(Refusal::OutOfRange);
    }
    let stock = match one(stock, stocks)? {
        Value::Int(n) => n,
        _ => return Err(Refusal::Invalid),
    };
    if !STOCK.contains(&stock) {
        return Err(Refusal::OutOfRange);
    }
    Ok(ItemBody { name, stock })
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn object(&mut self) -> Option<Vec<(String, Value)>> {
        if !self.eat(b'{') {
            return None;
        }
        let mut out = Vec::new();
        self.ws();
        if self.eat(b'}') {
            return Some(out);
        }
        loop {
            self.ws();
            let key = self.string()?;
            self.ws();
            if !self.eat(b':') {
                return None;
            }
            self.ws();
            let value = self.value(0)?;
            out.push((key, value));
            self.ws();
            if self.eat(b',') {
                continue;
            }
            return if self.eat(b'}') { Some(out) } else { None };
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > 64 {
            return None;
        }
        match self.peek()? {
            b'"' => self.string().map(Value::Str),
            b'{' => {
                self.nested(b'{', b'}', depth)?;
                Some(Value::Other)
            }
            b'[' => {
                self.nested(b'[', b']', depth)?;
                Some(Value::Other)
            }
            b't' => self.word(b"true"),
            b'f' => self.word(b"false"),
            b'n' => self.word(b"null"),
            _ => self.number(),
        }
    }

    fn word(&mut self, w: &[u8]) -> Option<Value> {
        if self.s[self.i..].starts_with(w) {
            self.i += w.len();
            Some(Value::Other)
        } else {
            None
        }
    }

    /// An array or an object inside the body: read for its validity only.
    fn nested(&mut self, open: u8, close: u8, depth: usize) -> Option<()> {
        self.eat(open);
        self.ws();
        if self.eat(close) {
            return Some(());
        }
        loop {
            self.ws();
            if open == b'{' {
                self.string()?;
                self.ws();
                if !self.eat(b':') {
                    return None;
                }
                self.ws();
            }
            self.value(depth + 1)?;
            self.ws();
            if self.eat(b',') {
                continue;
            }
            return if self.eat(close) { Some(()) } else { None };
        }
    }

    /// A number: an integer that fits 64 bits is an `Int`; a fraction, an exponent or a larger integer is valid JSON
    /// but not an `Int`.
    fn number(&mut self) -> Option<Value> {
        let start = self.i;
        self.eat(b'-');
        match self.peek()? {
            b'0' => self.i += 1,
            b'1'..=b'9' => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return None,
        }
        let mut integral = true;
        if self.eat(b'.') {
            integral = false;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            integral = false;
            self.i += 1;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            self.digits()?;
        }
        let text = std::str::from_utf8(&self.s[start..self.i]).ok()?;
        Some(if integral { text.parse::<i64>().map_or(Value::Other, Value::Int) } else { Value::Other })
    }

    fn digits(&mut self) -> Option<()> {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        (self.i > start).then_some(())
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = String::new();
        loop {
            let start = self.i;
            while let Some(b) = self.peek() {
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                self.i += 1;
            }
            out.push_str(std::str::from_utf8(&self.s[start..self.i]).ok()?);
            match self.peek()? {
                b'"' => {
                    self.i += 1;
                    return Some(out);
                }
                b'\\' => {
                    self.i += 1;
                    let e = self.peek()?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let c = if (0xD800..0xDC00).contains(&hi) {
                                if !(self.eat(b'\\') && self.eat(b'u')) {
                                    return None;
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return None;
                                }
                                char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))?
                            } else {
                                char::from_u32(hi)?
                            };
                            out.push(c);
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = self.s.get(self.i..self.i + 4)?;
        let v = u32::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        self.i += 4;
        Some(v)
    }
}

/// Appends `s` as a JSON string: `"` and `\` escaped, the short escapes for `\b \f \n \r \t`, `\u00XX` for every
/// other control character, and everything else as it is (Fortis's codec writes `/` and non-ASCII text unescaped).
pub fn push_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// An item as the service writes it: `{"id":...,"name":...,"stock":...}`.
pub fn item(id: i64, name: &str, stock: i64) -> String {
    let mut out = format!("{{\"id\":{id},\"name\":");
    push_str(&mut out, name);
    out.push_str(&format!(",\"stock\":{stock}}}"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(name: &str, stock: i64) -> Result<ItemBody, Refusal> {
        Ok(ItemBody { name: name.into(), stock })
    }

    #[test]
    fn reads_a_valid_body_in_any_key_order_and_spacing() {
        assert_eq!(item_body(br#"{"name":"tea","stock":5}"#), body("tea", 5));
        assert_eq!(item_body(b" {\"stock\":2 , \"name\" : \"z\"}\n"), body("z", 2));
        assert_eq!(item_body(br#"{"name":"a","stock":-0}"#), body("a", 0));
        assert_eq!(item_body(br#"{"name":"a","stock":1000000}"#), body("a", 1_000_000));
    }

    #[test]
    fn decodes_escapes_and_counts_scalars() {
        let escaped = concat!(r#"{"name":"a\"b\\c\/d"#, "\\", "u00e9", r#"\n"#, "\\", "ud83d", "\\", "ude00", r#"","stock":1}"#);
        assert_eq!(item_body(escaped.as_bytes()), body("a\"b\\c/d\u{e9}\n\u{1F600}", 1));
        let forty = format!("{{\"name\":\"{}\",\"stock\":1}}", "\u{e9}".repeat(40));
        assert_eq!(item_body(forty.as_bytes()), body(&"\u{e9}".repeat(40), 1));
    }

    #[test]
    fn refuses_with_the_contract_codes() {
        let cases: &[(&[u8], Refusal)] = &[
            (b"nope", Refusal::Invalid),
            (b"[]", Refusal::Invalid),
            (b"", Refusal::Invalid),
            (br#"{"stock":5}"#, Refusal::Invalid),
            (br#"{"name":"a"}"#, Refusal::Invalid),
            (br#"{"name":"a","stock":"5"}"#, Refusal::Invalid),
            (br#"{"name":"a","stock":5.0}"#, Refusal::Invalid),
            (br#"{"name":"a","stock":1e2}"#, Refusal::Invalid),
            (br#"{"name":null,"stock":1}"#, Refusal::Invalid),
            (br#"{"name":"a","name":"b","stock":1}"#, Refusal::Invalid),
            (br#"{"name":"a","stock":99999999999999999999}"#, Refusal::Invalid),
            (br#"{"name":"\ud800","stock":1}"#, Refusal::Invalid),
            (br#"{"name":"a","stock":5} x"#, Refusal::Invalid),
            (br#"{"name":"a","stock":5,"x":1}"#, Refusal::UnknownField),
            (br#"{"x":1}"#, Refusal::UnknownField),
            (br#"{"name":"","stock":5,"x":1}"#, Refusal::UnknownField),
            (br#"{"name":"","stock":5}"#, Refusal::OutOfRange),
            (br#"{"name":"a","stock":-1}"#, Refusal::OutOfRange),
            (br#"{"name":"a","stock":1000001}"#, Refusal::OutOfRange),
            (br#"{"name":"","stock":"a"}"#, Refusal::OutOfRange),
        ];
        for (text, want) in cases {
            assert_eq!(item_body(text).as_ref().err(), Some(want), "{}", String::from_utf8_lossy(text));
        }
        let long = format!("{{\"name\":\"{}\",\"stock\":1}}", "x".repeat(41));
        assert_eq!(item_body(long.as_bytes()), Err(Refusal::OutOfRange));
    }

    #[test]
    fn writes_items_as_the_fortis_codec_does() {
        assert_eq!(item(1, "tea", 5), r#"{"id":1,"name":"tea","stock":5}"#);
        assert_eq!(item(2, "a\"b\\c/d\u{e9}\n\u{1}\u{2028}\u{7f}", 0), "{\"id\":2,\"name\":\"a\\\"b\\\\c/d\u{e9}\\n\\u0001\u{2028}\u{7f}\",\"stock\":0}");
    }
}
