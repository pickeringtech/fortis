//! The canonical codec for natively lowered programs (Language Reference 6.10; DEL-39), with the formats of
//! conformance/codec/FORMAT.md and the behaviour of interpreter/codec.py.
//!
//! Every Encodable Rust type implements [`Codec`]: the runtime for primitives and collections, the lowering for
//! classes, enums and records. Refinements are erased from native types (a `type Percent = Int<0..100>` is an
//! `i64`), so each decode receives the [`Refine`] of its position: the bounds its declared type imposes, nested
//! for elements, keys and values.

use crate::failure::{Dyn, Failure, Outcome};
use crate::{Decimal, Duration, OrderedMap, OrderedSet, SortedMap, Timestamp};

pub const MAGIC: &[u8; 4] = b"FTB\x01";

/// LEB128 lengths: an integer, count or code point takes at most 11 seven-bit groups (77 bits, past every integer
/// type); a `Decimal` coefficient has its own limit, 14 groups (98 bits), checked against 2^96 - 1 (FORMAT.md;
/// D-1686), as in the interpreter's codec.
const VARINT_GROUPS: u32 = 11;
const COEFF_GROUPS: u32 = 14;
pub const T_NULL: u8 = 0x00;
pub const T_FALSE: u8 = 0x01;
pub const T_TRUE: u8 = 0x02;
pub const T_INT: u8 = 0x03;
pub const T_FLOAT: u8 = 0x04;
pub const T_DECIMAL: u8 = 0x05;
pub const T_STRING: u8 = 0x06;
pub const T_BYTES: u8 = 0x07;
pub const T_LIST: u8 = 0x08;
pub const T_MAP: u8 = 0x09;
pub const T_RECORD: u8 = 0x0A;
pub const T_VARIANT: u8 = 0x0B;
pub const T_DURATION: u8 = 0x0C;
pub const T_TIMESTAMP: u8 = 0x0D;
pub const T_SCALAR: u8 = 0x0E;
pub const T_FLOAT32: u8 = 0x0F;
pub const T_SET: u8 = 0x10;
pub const T_TUPLE: u8 = 0x11;

/// A decoding failure: its code and detail become the failure value.
#[derive(Debug)]
pub struct Invalid {
    pub code: &'static str,
    pub detail: String,
}

pub type D<T> = Result<T, Invalid>;

pub fn bad<T>(detail: impl Into<String>) -> D<T> {
    Err(Invalid { code: "codec.invalid", detail: detail.into() })
}

fn out_of_range<T>(detail: impl Into<String>) -> D<T> {
    Err(Invalid { code: "refinement.out_of_range", detail: detail.into() })
}

/// The bounds a position's declared type imposes: an integer refinement, a scalar count, a collection length,
/// and the refinements of elements (and map values, tuple items) below it.
#[derive(Clone, Copy, Debug)]
pub struct Refine {
    pub lo: Option<i128>,
    pub hi: Option<i128>,
    pub scalars: Option<(Option<i128>, Option<i128>)>,
    pub length: Option<(Option<i128>, Option<i128>)>,
    /// an `Array[T, N]`'s element count, which the type fixes: any other count is `codec.invalid` (D-2002)
    pub count: Option<usize>,
    pub elem: Option<&'static Refine>,
    pub value: Option<&'static Refine>,
    pub items: &'static [Refine],
}

fn bounds(lo: Option<i128>, hi: Option<i128>) -> String {
    format!("{}..{}", lo.map_or(String::new(), |n| n.to_string()), hi.map_or(String::new(), |n| n.to_string()))
}

impl Refine {
    pub const NONE: Refine = Refine { lo: None, hi: None, scalars: None, length: None, count: None, elem: None, value: None, items: &[] };
    fn elem(&self) -> &'static Refine {
        self.elem.unwrap_or(&Refine::NONE)
    }
    fn value(&self) -> &'static Refine {
        self.value.unwrap_or(&Refine::NONE)
    }
    fn item(&self, i: usize) -> &Refine {
        self.items.get(i).unwrap_or(&Refine::NONE)
    }
    fn check_int(&self, n: i128) -> D<i128> {
        if self.lo.map_or(false, |l| n < l) || self.hi.map_or(false, |h| n > h) {
            return out_of_range(format!("integer outside {}", bounds(self.lo, self.hi)));
        }
        Ok(n)
    }
    fn check_scalars(&self, s: &str) -> D<()> {
        if let Some((lo, hi)) = self.scalars {
            let n = s.chars().count() as i128;
            if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
                return out_of_range(format!("string of {n} scalars outside {}", bounds(lo, hi)));
            }
        }
        Ok(())
    }
    /// An `Array[T, N]` decodes from exactly `N` elements, as the interpreter's and the VM's codecs say (D-2002).
    fn check_count(&self, n: usize) -> D<()> {
        match self.count {
            Some(k) if k != n => bad(format!("expected {k} elements")),
            _ => Ok(()),
        }
    }
    fn check_length(&self, n: usize) -> D<()> {
        if let Some((lo, hi)) = self.length {
            let n = n as i128;
            if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
                return out_of_range(format!("{n} elements outside {}", bounds(lo, hi)));
            }
        }
        Ok(())
    }
}

// ---- the text tree ------------------------------------------------------------------------------------------

/// A parsed JSON value (RFC 8259); integers keep their text so one past every native type still decodes as
/// "does not fit", naming the text as the other backends do (D-2004).
#[derive(Debug)]
pub enum J {
    Obj(Vec<(String, J)>),
    Arr(Vec<J>),
    Str(String),
    Bool(bool),
    Null,
    Int(Option<i128>, String),
    /// a number with a fraction or an exponent, kept as its text: a `Float` and a `Float32` each round it once (D-2133)
    Float(String),
}

struct Reader<'s> {
    s: &'s [char],
    i: usize,
    /// the arrays and objects open here, at most fortis-runtime's `MAX_NESTING` (D-1162)
    depth: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], ' ' | '\t' | '\r' | '\n') {
            self.i += 1;
        }
    }
    fn at(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn starts(&self, w: &str) -> bool {
        w.chars().enumerate().all(|(k, c)| self.s.get(self.i + k) == Some(&c))
    }
    fn value(&mut self) -> D<J> {
        self.ws();
        match self.at() {
            None => bad("unexpected end of input"),
            Some('{') => self.nested(Self::obj),
            Some('[') => self.nested(Self::arr),
            Some('"') => Ok(J::Str(self.string()?)),
            _ if self.starts("true") => {
                self.i += 4;
                Ok(J::Bool(true))
            }
            _ if self.starts("false") => {
                self.i += 5;
                Ok(J::Bool(false))
            }
            _ if self.starts("null") => {
                self.i += 4;
                Ok(J::Null)
            }
            _ => self.number(),
        }
    }
    /// An array or object, nested at most `MAX_NESTING` deep: a deeper text is `codec.invalid`, not a recursion
    /// as deep as the text (D-1162).
    fn nested(&mut self, open: fn(&mut Self) -> D<J>) -> D<J> {
        if self.depth >= fortis_runtime::json::MAX_NESTING {
            return bad(format!("nested more than {} deep", fortis_runtime::json::MAX_NESTING));
        }
        self.depth += 1;
        let v = open(self);
        self.depth -= 1;
        v
    }
    fn obj(&mut self) -> D<J> {
        self.i += 1;
        let mut out = vec![];
        self.ws();
        if self.at() == Some('}') {
            self.i += 1;
            return Ok(J::Obj(out));
        }
        loop {
            self.ws();
            let k = self.string()?;
            self.ws();
            if self.at() != Some(':') {
                return bad(format!("expected ':' at {}", self.i));
            }
            self.i += 1;
            out.push((k, self.value()?));
            self.ws();
            let c = self.at();
            self.i += 1;
            match c {
                Some('}') => return Ok(J::Obj(out)),
                Some(',') => {}
                _ => return bad(format!("expected ',' or '}}' at {}", self.i - 1)),
            }
        }
    }
    fn arr(&mut self) -> D<J> {
        self.i += 1;
        let mut out = vec![];
        self.ws();
        if self.at() == Some(']') {
            self.i += 1;
            return Ok(J::Arr(out));
        }
        loop {
            out.push(self.value()?);
            self.ws();
            let c = self.at();
            self.i += 1;
            match c {
                Some(']') => return Ok(J::Arr(out)),
                Some(',') => {}
                _ => return bad(format!("expected ',' or ']' at {}", self.i - 1)),
            }
        }
    }
    /// Exactly four hexadecimal digits (from_str_radix alone also takes a sign).
    fn hex4(&self, at: usize) -> Option<u32> {
        let h = self.s.get(at..at + 4)?;
        if !h.iter().all(char::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(&h.iter().collect::<String>(), 16).ok()
    }
    fn string(&mut self) -> D<String> {
        if self.at() != Some('"') {
            return bad(format!("expected a string at {}", self.i));
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = match self.at() {
                Some(c) => c,
                None => return bad("unterminated string"),
            };
            if c == '"' {
                self.i += 1;
                return Ok(out);
            }
            if c == '\\' {
                let e = self.s.get(self.i + 1).copied();
                let m = match e {
                    Some('"') => Some('"'),
                    Some('\\') => Some('\\'),
                    Some('/') => Some('/'),
                    Some('b') => Some('\u{8}'),
                    Some('f') => Some('\u{c}'),
                    Some('n') => Some('\n'),
                    Some('r') => Some('\r'),
                    Some('t') => Some('\t'),
                    _ => None,
                };
                if let Some(x) = m {
                    out.push(x);
                    self.i += 2;
                } else if e == Some('u') {
                    let mut cp = match self.hex4(self.i + 2) {
                        Some(cp) => cp,
                        None => return bad("bad \\u escape"),
                    };
                    self.i += 6;
                    // a high surrogate pairs only with a low one; any other surrogate is no scalar (X-951)
                    if (0xD800..0xDC00).contains(&cp) && self.starts("\\u") {
                        if let Some(lo) = self.hex4(self.i + 2).filter(|lo| (0xDC00..0xE000).contains(lo)) {
                            cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                            self.i += 6;
                        }
                    }
                    match char::from_u32(cp) {
                        Some(ch) => out.push(ch),
                        None => return bad("bad \\u escape"),
                    }
                } else {
                    return bad("bad escape");
                }
            } else if (c as u32) < 0x20 {
                return bad("control character in string");
            } else {
                out.push(c);
                self.i += 1;
            }
        }
    }
    fn number(&mut self) -> D<J> {
        let mut j = self.i;
        while j < self.s.len() && "+-0123456789.eE".contains(self.s[j]) {
            j += 1;
        }
        let t: String = self.s[self.i..j].iter().collect();
        if t.is_empty() {
            return bad(format!("unexpected {} at {}", fortis_runtime::json::quoted(&self.s[self.i].to_string()), self.i));
        }
        self.i = j;
        // RFC 8259's grammar, one for every backend: `01`, `+1`, `1.` and `.5` are malformed (D-1805)
        if !fortis_runtime::json::number_ok(&t) {
            return bad(format!("bad number {}", fortis_runtime::json::quoted(&t)));
        }
        if t.contains(['.', 'e', 'E']) {
            return match fortis_runtime::float::of_text(&t) {
                Some(_) => Ok(J::Float(t)),
                None => bad(format!("bad number {}", fortis_runtime::json::quoted(&t))),
            };
        }
        let digits = t.trim_start_matches(['+', '-']);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) || t.len() - digits.len() > 1 {
            return bad(format!("bad number {}", fortis_runtime::json::quoted(&t)));
        }
        Ok(J::Int(t.parse::<i128>().ok(), t))
    }
}

/// Parse a whole canonical (or RFC 8259) text.
pub fn parse_text(text: &str) -> D<J> {
    let chars: Vec<char> = text.chars().collect();
    let mut r = Reader { s: &chars, i: 0, depth: 0 };
    let v = r.value()?;
    r.ws();
    if r.i != chars.len() {
        return bad("trailing characters after the value");
    }
    Ok(v)
}

// ---- binary reading and writing ----------------------------------------------------------------------------------

pub struct Bin<'b> {
    d: &'b [u8],
    i: usize,
}

impl<'b> Bin<'b> {
    pub fn peek(&self) -> Option<u8> {
        self.d.get(self.i).copied()
    }
    pub fn skip(&mut self) {
        self.i += 1;
    }
    pub fn byte(&mut self) -> D<u8> {
        match self.d.get(self.i) {
            Some(b) => {
                self.i += 1;
                Ok(*b)
            }
            None => bad("truncated input"),
        }
    }
    pub fn take(&mut self, n: usize) -> D<&'b [u8]> {
        if self.i + n > self.d.len() {
            return bad("truncated input");
        }
        let out = &self.d[self.i..self.i + n];
        self.i += n;
        Ok(out)
    }
    pub fn varint(&mut self) -> D<Option<u128>> {
        self.varint_groups(VARINT_GROUPS)
    }
    /// A `Decimal` coefficient: its own limit of 14 groups, then 2^96 - 1 (D-1686).
    pub fn coefficient(&mut self) -> D<Option<u128>> {
        Ok(self.varint_groups(COEFF_GROUPS)?.filter(|c| *c <= fortis_runtime::decimal::MAX_COEFF))
    }
    /// An unsigned LEB128 of at most `groups` seven-bit groups; None when it exceeds the integers the codec represents.
    pub fn varint_groups(&mut self, groups: u32) -> D<Option<u128>> {
        let (mut n, mut shift, mut over) = (0u128, 0u32, false);
        loop {
            let b = self.byte()?;
            let part = (b & 0x7F) as u128;
            if shift < 128 {
                if shift > 121 && part >> (128 - shift) != 0 {
                    over = true;
                }
                n |= part.checked_shl(shift).unwrap_or(0);
            } else if part != 0 {
                over = true;
            }
            if b & 0x80 == 0 {
                return Ok(if over { None } else { Some(n) });
            }
            shift += 7;
            if shift >= 7 * groups {
                return bad("varint too long");
            }
        }
    }
    pub fn len(&mut self) -> D<usize> {
        match self.varint()?.and_then(|n| usize::try_from(n).ok()) {
            Some(n) => Ok(n),
            None => bad("length out of range"),
        }
    }
    pub fn zigzag(&mut self) -> D<Option<i128>> {
        Ok(self.varint()?.map(|n| if n & 1 == 0 { (n >> 1) as i128 } else { -(((n + 1) >> 1) as i128) }))
    }
    pub fn expect(&mut self, tag: u8, what: &str) -> D<()> {
        let b = self.byte()?;
        if b != tag {
            return bad(format!("expected {what} (tag {tag:#04x}), found tag {b:#04x}"));
        }
        Ok(())
    }
}

pub fn varint(out: &mut Vec<u8>, mut n: u128) {
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            return;
        }
    }
}

pub fn zigzag(n: i128) -> u128 {
    if n >= 0 {
        (n as u128) << 1
    } else {
        (((-(n + 1)) as u128) << 1) + 1
    }
}

pub fn json_string(s: &str, out: &mut String) {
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

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&x| x == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let chunks = bytes.len() / 4;
    for (ci, chunk) in bytes.chunks(4).enumerate() {
        let pads = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pads > 2 || (pads > 0 && ci != chunks - 1) {
            return None;
        }
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n = (n << 6) | if i >= 4 - pads { 0 } else { val(c)? };
        }
        out.push((n >> 16) as u8);
        if pads < 2 {
            out.push((n >> 8) as u8);
        }
        if pads < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ---- the trait -------------------------------------------------------------------------------------------------

/// A canonically encodable and decodable native type.
pub trait Codec: Sized {
    fn enc_text(&self, out: &mut String);
    fn enc_bin(&self, out: &mut Vec<u8>);
    fn dec_text(j: &J, r: &Refine) -> D<Self>;
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<Self>;
    /// whether `null` decodes to this type (an optional field may be omitted)
    fn optional() -> bool {
        false
    }
}

fn float_text(x: f64, out: &mut String) {
    if x.is_nan() {
        out.push_str("\"NaN\"");
    } else if x.is_infinite() {
        out.push_str(if x > 0.0 { "\"Infinity\"" } else { "\"-Infinity\"" });
    } else {
        out.push_str(&crate::float::display(x));
    }
}

macro_rules! int_codec {
    ($($t:ty),*) => {$(
        impl Codec for $t {
            fn enc_text(&self, out: &mut String) {
                if wire() {
                    out.push_str(&fortis_runtime::json::int_text(*self as i128));
                } else {
                    out.push_str(&self.to_string());
                }
            }
            fn enc_bin(&self, out: &mut Vec<u8>) {
                out.push(T_INT);
                varint(out, zigzag(*self as i128));
            }
            fn dec_text(j: &J, r: &Refine) -> D<Self> {
                if wire() {
                    let n = match j {
                        J::Int(n, shown) => wire_rule(fortis_runtime::json::int_from_number(*n, shown))?,
                        J::Str(s) => wire_rule(fortis_runtime::json::int_from_string(s, fortis_runtime::json::is_wide(Some(<$t>::MIN as i128), Some(<$t>::MAX as i128))))?,
                        J::Null => return bad("null where an integer is expected"),
                        _ => return bad("expected an integer"),
                    };
                    return match <$t>::try_from(n) {
                        Ok(v) => Ok(r.check_int(n).map(|_| v)?),
                        Err(_) => bad(format!("{n} does not fit {}..{}", <$t>::MIN, <$t>::MAX)),
                    };
                }
                match j {
                    J::Int(Some(n), _) => match <$t>::try_from(*n) {
                        Ok(v) => Ok(r.check_int(*n).map(|_| v)?),
                        Err(_) => bad(format!("{n} does not fit {}..{}", <$t>::MIN, <$t>::MAX)),
                    },
                    J::Int(None, shown) => bad(format!("{} does not fit {}..{}", fortis_runtime::json::integer_text(shown), <$t>::MIN, <$t>::MAX)),
                    J::Null => bad("null where an integer is expected"),
                    _ => bad("expected an integer"),
                }
            }
            fn dec_bin(b: &mut Bin, r: &Refine) -> D<Self> {
                b.expect(T_INT, "an integer")?;
                match b.zigzag()? {
                    Some(n) => match <$t>::try_from(n) {
                        Ok(v) => Ok(r.check_int(n).map(|_| v)?),
                        Err(_) => bad(format!("{n} does not fit {}..{}", <$t>::MIN, <$t>::MAX)),
                    },
                    None => bad("an integer that does not fit"),
                }
            }
        }
    )*};
}
int_codec!(i8, i16, i32, i64, u8, u16, u32, u64);

impl Codec for bool {
    fn enc_text(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(if *self { T_TRUE } else { T_FALSE });
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        match j {
            J::Bool(b) => Ok(*b),
            J::Null => bad("null where a boolean is expected"),
            _ => bad("expected true or false"),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        match b.byte()? {
            T_FALSE => Ok(false),
            T_TRUE => Ok(true),
            _ => bad("expected a boolean"),
        }
    }
}

/// A `Float` (or with `of` a `Float32`) from a JSON number of any size, rounded once from its digits into the type, a
/// signed infinity past it (LR 6.5, 6.10; D-2132, D-2133), or from the string of a non-finite value.
fn float_of<T>(j: &J, of: fn(&str) -> Option<T>, wide: fn(f64) -> T) -> D<T> {
    match j {
        J::Float(s) | J::Int(_, s) => of(s).map_or_else(|| bad(format!("bad number {}", fortis_runtime::json::quoted(s))), Ok),
        _ => float_word(j).map(wide),
    }
}

fn float_word(j: &J) -> D<f64> {
    Ok(match j {
        J::Str(s) if s == "NaN" => f64::NAN,
        J::Str(s) if s == "Infinity" => f64::INFINITY,
        J::Str(s) if s == "-Infinity" => f64::NEG_INFINITY,
        J::Null => return bad("null where a number is expected"),
        _ => return bad("expected a number"),
    })
}

impl Codec for f64 {
    fn enc_text(&self, out: &mut String) {
        float_text(*self, out);
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_FLOAT);
        out.extend_from_slice(&self.to_le_bytes());
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        Ok(crate::float::canon(float_of(j, fortis_runtime::float::of_text, |x| x)?))
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_FLOAT, "a float")?;
        let x = b.take(8)?;
        Ok(crate::float::canon(f64::from_le_bytes([x[0], x[1], x[2], x[3], x[4], x[5], x[6], x[7]])))
    }
}

impl Codec for f32 {
    fn enc_text(&self, out: &mut String) {
        // the shortest digits that read back to the same binary32, as it displays (6.10; D-2003, D-2059)
        if self.is_finite() {
            out.push_str(&fortis_runtime::float::display32(*self));
        } else {
            float_text(*self as f64, out);
        }
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_FLOAT32);
        out.extend_from_slice(&self.to_le_bytes());
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        Ok(crate::float::canon32(float_of(j, fortis_runtime::float::of_text32, |x| x as f32)?))
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_FLOAT32, "a float32")?;
        let x = b.take(4)?;
        Ok(crate::float::canon32(f32::from_le_bytes([x[0], x[1], x[2], x[3]])))
    }
}

impl Codec for Decimal {
    fn enc_text(&self, out: &mut String) {
        json_string(&self.to_string(), out);
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_DECIMAL);
        out.push(if self.neg { 1 } else { 0 });
        out.push(self.scale as u8);
        varint(out, self.coeff);
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        match j {
            // the canonical text only, the grammar of `as Decimal` (LR 6.13; D-1689)
            J::Str(s) => fortis_runtime::convert::canonical_decimal(s).map_or_else(|| bad(format!("bad decimal {}", fortis_runtime::json::quoted(s))), Ok),
            J::Null => bad("null where a decimal is expected"),
            _ => bad("expected a decimal string"),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_DECIMAL, "a decimal")?;
        let neg = b.byte()?;
        let scale = b.byte()?;
        match (neg <= 1, b.coefficient()?.and_then(|c| Decimal::new(neg == 1, c, scale as u32).ok())) {
            (true, Some(d)) => Ok(d),
            _ => bad("bad decimal"),
        }
    }
}

impl Codec for String {
    fn enc_text(&self, out: &mut String) {
        json_string(self, out);
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_STRING);
        varint(out, self.len() as u128);
        out.extend_from_slice(self.as_bytes());
    }
    fn dec_text(j: &J, r: &Refine) -> D<Self> {
        match j {
            J::Str(s) => {
                r.check_scalars(s)?;
                Ok(s.clone())
            }
            J::Null => bad("null where a string is expected"),
            _ => bad("expected a string"),
        }
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<Self> {
        b.expect(T_STRING, "a string")?;
        let n = b.len()?;
        let s = std::str::from_utf8(b.take(n)?).map_err(|_| Invalid { code: "codec.invalid", detail: "invalid UTF-8".into() })?.to_string();
        r.check_scalars(&s)?;
        Ok(s)
    }
}

impl Codec for char {
    fn enc_text(&self, out: &mut String) {
        json_string(&self.to_string(), out);
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_SCALAR);
        varint(out, *self as u128);
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        match j {
            J::Str(s) if s.chars().count() == 1 => Ok(s.chars().next().unwrap()),
            _ => bad("expected a one-scalar string"),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_SCALAR, "a scalar")?;
        match b.varint()?.and_then(|n| u32::try_from(n).ok()).and_then(char::from_u32) {
            Some(c) => Ok(c),
            None => bad("not a Unicode scalar"),
        }
    }
}

impl Codec for Duration {
    fn enc_text(&self, out: &mut String) {
        if wire() {
            out.push_str(&fortis_runtime::json::int_text(self.0 as i128));
        } else {
            out.push_str(&self.0.to_string());
        }
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_DURATION);
        varint(out, zigzag(self.0 as i128));
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        if wire() {
            let n = match j {
                J::Int(n, shown) => wire_rule(fortis_runtime::json::int_from_number(*n, shown))?,
                J::Str(s) => wire_rule(fortis_runtime::json::int_from_string(s, true))?,
                _ => return bad("expected nanoseconds"),
            };
            return i64::try_from(n).map(Duration).map_err(|_| Invalid { code: "numeric.overflow", detail: "duration out of range".into() });
        }
        match j {
            J::Int(Some(n), _) => i64::try_from(*n).map(Duration).map_err(|_| Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
            J::Int(None, _) => Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
            _ => bad("expected nanoseconds"),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_DURATION, "a duration")?;
        match b.zigzag()?.and_then(|n| i64::try_from(n).ok()) {
            Some(ns) => Ok(Duration(ns)),
            None => Err(Invalid { code: "numeric.overflow", detail: "duration out of range".into() }),
        }
    }
}

fn parse_rfc3339(t: &str) -> D<i64> {
    let b = t.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> { t.get(a..a + n).filter(|s| s.bytes().all(|c| c.is_ascii_digit())).and_then(|s| s.parse().ok()) };
    let shape = b.len() >= 20 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' && b[b.len() - 1] == b'Z';
    let (y, mo, da, h, mi, s) = match (shape, num(0, 4), num(5, 2), num(8, 2), num(11, 2), num(14, 2), num(17, 2)) {
        (true, Some(y), Some(mo), Some(da), Some(h), Some(mi), Some(s)) => (y, mo, da, h, mi, s),
        _ => return bad(format!("not an RFC 3339 UTC timestamp: {}", fortis_runtime::json::quoted(t))),
    };
    let frac = &t[19..t.len() - 1];
    let frac_ns = if frac.is_empty() {
        0
    } else if (2..=10).contains(&frac.len()) && frac.starts_with('.') && frac[1..].bytes().all(|c| c.is_ascii_digit()) {
        format!("{:0<9}", &frac[1..]).parse::<i64>().unwrap_or(0)
    } else {
        return bad(format!("not an RFC 3339 UTC timestamp: {}", fortis_runtime::json::quoted(t)));
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=9999).contains(&y) || !(1..=12).contains(&mo) || da < 1 || da > dim[(mo - 1) as usize] || h > 23 || mi > 59 || s > 59 {
        return bad(format!("bad date {}", fortis_runtime::json::quoted(t)));
    }
    let (yy, m) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * m + 2) / 5 + da - 1;
    let days = era * 146097 + doe - 719468;
    // an instant outside the signed 64-bit nanosecond range is no Timestamp, as in the binary form (D-2135)
    let ns = (days * 86400 + h * 3600 + mi * 60 + s) as i128 * 1_000_000_000 + frac_ns as i128;
    i64::try_from(ns).or_else(|_| bad("timestamp out of range"))
}

impl Codec for Timestamp {
    fn enc_text(&self, out: &mut String) {
        json_string(&fortis_runtime::time::display_timestamp(self.0), out);
    }
    fn enc_bin(&self, out: &mut Vec<u8>) {
        out.push(T_TIMESTAMP);
        varint(out, zigzag(self.0 as i128));
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Self> {
        match j {
            J::Str(s) => parse_rfc3339(s).map(Timestamp),
            _ => bad("expected an RFC 3339 string"),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Self> {
        b.expect(T_TIMESTAMP, "a timestamp")?;
        match b.zigzag()?.and_then(|n| i64::try_from(n).ok()) {
            Some(ns) => Ok(Timestamp(ns)),
            None => bad("timestamp out of range"),
        }
    }
}

/// `Bytes` is a byte vector natively; the codec writes it as base64 text or a byte string, never as a list.
pub struct BytesCodec;

impl BytesCodec {
    pub fn enc_text(v: &[u8], out: &mut String) {
        if wire() {
            json_string(&fortis_runtime::json::base64url_encode(v), out);
        } else {
            json_string(&base64_encode(v), out);
        }
    }
    pub fn enc_bin(v: &[u8], out: &mut Vec<u8>) {
        out.push(T_BYTES);
        varint(out, v.len() as u128);
        out.extend_from_slice(v);
    }
}

// ---- shapes: how each position's value is written and read -------------------------------------------------------

/// How a position's value is written and read (6.10; D-2001). A native type can stand for more than one Fortis type
/// (`Vec<u8>` is both `Bytes` and `List[Byte]`), so the lowering names the shape of every position whose Fortis type
/// holds a `Bytes`: each `Bytes` in it goes through [`BytesCodec`] ([`AsBytes`]), at any depth of lists, arrays,
/// optionals, maps, sets, fixed collections and tuples, as the interpreter and the VM write it. [`Plain`] is the
/// value's own [`Codec`]. Each collection's rule is written once, here, for every element shape: the collections'
/// `Codec` impls are their shapes over [`Plain`].
pub trait Shape<T> {
    fn enc_text(v: &T, out: &mut String);
    fn enc_bin(v: &T, out: &mut Vec<u8>);
    fn dec_text(j: &J, r: &Refine) -> D<T>;
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<T>;
    /// whether `null` decodes to this shape (an optional field may be omitted)
    fn optional() -> bool {
        false
    }
}

/// A position whose value is written by its own [`Codec`].
pub struct Plain;
/// A `Bytes` position: base64 text (base64url in the wire format) or a byte string, never a list of integers.
pub struct AsBytes;
/// A `List[T]`, `Array[T, N]` or `FixedList[T, N]` of elements of shape `S`.
pub struct ListOf<S>(std::marker::PhantomData<S>);
/// A `T?` of shape `S`.
pub struct OptionOf<S>(std::marker::PhantomData<S>);
/// A `Map`, `OrderedMap` or `FixedMap` of keys of shape `K` and values of shape `V`.
pub struct MapOf<K, V>(std::marker::PhantomData<(K, V)>);
/// A `Set[T]` of elements of shape `S`.
pub struct SetOf<S>(std::marker::PhantomData<S>);
/// A tuple whose items have the shapes of the tuple `S`.
pub struct TupleOf<S>(std::marker::PhantomData<S>);

impl<T: Codec> Shape<T> for Plain {
    fn enc_text(v: &T, out: &mut String) {
        v.enc_text(out)
    }
    fn enc_bin(v: &T, out: &mut Vec<u8>) {
        v.enc_bin(out)
    }
    fn dec_text(j: &J, r: &Refine) -> D<T> {
        // a `null` where the type is not optional: one wording for every position and backend (D-2004)
        if matches!(j, J::Null) && !T::optional() {
            return bad(NULL_VALUE);
        }
        T::dec_text(j, r)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<T> {
        T::dec_bin(b, r)
    }
    fn optional() -> bool {
        T::optional()
    }
}

/// The detail of a `null` where a value is expected, on every backend (D-2004).
pub const NULL_VALUE: &str = "null where a value is expected";

impl Shape<Vec<u8>> for AsBytes {
    fn enc_text(v: &Vec<u8>, out: &mut String) {
        BytesCodec::enc_text(v, out)
    }
    fn enc_bin(v: &Vec<u8>, out: &mut Vec<u8>) {
        BytesCodec::enc_bin(v, out)
    }
    fn dec_text(j: &J, _r: &Refine) -> D<Vec<u8>> {
        match j {
            J::Null => bad(NULL_VALUE),
            _ => dec_bytes_text(j),
        }
    }
    fn dec_bin(b: &mut Bin, _r: &Refine) -> D<Vec<u8>> {
        dec_bytes_bin(b)
    }
}

/// A list's elements in text: `[x,y]`.
fn enc_items_text<'a, T: 'a, S: Shape<T>>(items: impl Iterator<Item = &'a T>, out: &mut String) {
    out.push('[');
    for (i, x) in items.enumerate() {
        if i > 0 {
            out.push(',');
        }
        S::enc_text(x, out);
    }
    out.push(']');
}

/// A map's pairs in text: `[[k,v],…]`.
fn enc_pairs_text<'a, K: 'a, V: 'a, KS: Shape<K>, VS: Shape<V>>(pairs: impl Iterator<Item = &'a (K, V)>, out: &mut String) {
    out.push('[');
    for (i, (k, v)) in pairs.enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        KS::enc_text(k, out);
        out.push(',');
        VS::enc_text(v, out);
        out.push(']');
    }
    out.push(']');
}

/// A map's pairs in binary, after the map tag and count.
fn enc_pairs_bin<'a, K: 'a, V: 'a, KS: Shape<K>, VS: Shape<V>>(n: usize, pairs: impl Iterator<Item = &'a (K, V)>, out: &mut Vec<u8>) {
    out.push(T_MAP);
    varint(out, n as u128);
    for (k, v) in pairs {
        KS::enc_bin(k, out);
        VS::enc_bin(v, out);
    }
}

/// A list's elements from text, each by its shape: the interpreter's order, every element decoded before the count
/// is judged (D-2002).
fn dec_items_text<T, S: Shape<T>>(j: &J, r: &Refine) -> D<Vec<T>> {
    match j {
        J::Arr(xs) => xs.iter().map(|x| S::dec_text(x, r.elem())).collect(),
        J::Null => bad(NULL_VALUE),
        _ => bad("expected an array"),
    }
}

fn dec_items_bin<T, S: Shape<T>>(b: &mut Bin, r: &Refine) -> D<Vec<T>> {
    b.expect(T_LIST, "a list")?;
    let n = b.len()?;
    let mut v = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        v.push(S::dec_bin(b, r.elem())?);
    }
    Ok(v)
}

/// A map's text pairs, each judged a pair only when it is reached, as the interpreter reads them: `capacity` refuses
/// more than a fixed map holds before any pair is read.
fn text_pairs<'j>(j: &'j J, capacity: Option<usize>) -> D<impl Iterator<Item = D<(&'j J, &'j J)>>> {
    let pairs = match j {
        J::Arr(xs) => xs,
        J::Null => return bad(NULL_VALUE),
        _ => return bad("expected an array of pairs"),
    };
    if capacity.is_some_and(|n| pairs.len() > n) {
        return bad("fixed capacity exceeded");
    }
    Ok(pairs.iter().map(|p| match p {
        J::Arr(kv) if kv.len() == 2 => Ok((&kv[0], &kv[1])),
        _ => bad("expected a [key, value] pair"),
    }))
}

impl<T, S: Shape<T>> Shape<Vec<T>> for ListOf<S> {
    fn enc_text(v: &Vec<T>, out: &mut String) {
        enc_items_text::<T, S>(v.iter(), out)
    }
    fn enc_bin(v: &Vec<T>, out: &mut Vec<u8>) {
        out.push(T_LIST);
        varint(out, v.len() as u128);
        for x in v {
            S::enc_bin(x, out);
        }
    }
    fn dec_text(j: &J, r: &Refine) -> D<Vec<T>> {
        let v = dec_items_text::<T, S>(j, r)?;
        r.check_count(v.len())?;
        r.check_length(v.len())?;
        Ok(v)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<Vec<T>> {
        let v = dec_items_bin::<T, S>(b, r)?;
        r.check_count(v.len())?;
        r.check_length(v.len())?;
        Ok(v)
    }
}

impl<T, S: Shape<T>, const N: usize> Shape<crate::fixed::FixedList<T, N>> for ListOf<S> {
    fn enc_text(v: &crate::fixed::FixedList<T, N>, out: &mut String) {
        enc_items_text::<T, S>(v.iter(), out)
    }
    fn enc_bin(v: &crate::fixed::FixedList<T, N>, out: &mut Vec<u8>) {
        out.push(T_LIST);
        varint(out, v.len() as u128);
        for x in v.iter() {
            S::enc_bin(x, out);
        }
    }
    fn dec_text(j: &J, r: &Refine) -> D<crate::fixed::FixedList<T, N>> {
        Self::fill(dec_items_text::<T, S>(j, r)?, r)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<crate::fixed::FixedList<T, N>> {
        Self::fill(dec_items_bin::<T, S>(b, r)?, r)
    }
}

impl<S> ListOf<S> {
    /// A fixed list of the decoded elements: more than `N` is `fixed capacity exceeded` (6.7; X-1176).
    fn fill<T, const N: usize>(items: Vec<T>, r: &Refine) -> D<crate::fixed::FixedList<T, N>> {
        if items.len() > N {
            return bad("fixed capacity exceeded");
        }
        let mut out = crate::fixed::FixedList::new();
        for x in items {
            if out.push(x).is_err() {
                return bad("fixed capacity exceeded");
            }
        }
        r.check_length(out.len())?;
        Ok(out)
    }
}

impl<T, S: Shape<T>> Shape<Option<T>> for OptionOf<S> {
    fn enc_text(v: &Option<T>, out: &mut String) {
        match v {
            Some(v) => S::enc_text(v, out),
            None => out.push_str("null"),
        }
    }
    fn enc_bin(v: &Option<T>, out: &mut Vec<u8>) {
        match v {
            Some(v) => S::enc_bin(v, out),
            None => out.push(T_NULL),
        }
    }
    fn dec_text(j: &J, r: &Refine) -> D<Option<T>> {
        match j {
            J::Null => Ok(None),
            _ => S::dec_text(j, r).map(Some),
        }
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<Option<T>> {
        if b.peek() == Some(T_NULL) {
            b.skip();
            return Ok(None);
        }
        S::dec_bin(b, r).map(Some)
    }
    fn optional() -> bool {
        true
    }
}

/// A `Map`: the pairs in insertion order; a key twice is refused before its value is read (6.10).
impl<K: std::hash::Hash + Eq + Clone, V, KS: Shape<K>, VS: Shape<V>> Shape<OrderedMap<K, V>> for MapOf<KS, VS> {
    fn enc_text(v: &OrderedMap<K, V>, out: &mut String) {
        enc_pairs_text::<K, V, KS, VS>(v.iter(), out)
    }
    fn enc_bin(v: &OrderedMap<K, V>, out: &mut Vec<u8>) {
        enc_pairs_bin::<K, V, KS, VS>(v.count() as usize, v.iter(), out)
    }
    fn dec_text(j: &J, r: &Refine) -> D<OrderedMap<K, V>> {
        let mut m = OrderedMap::new();
        for pair in text_pairs(j, None)? {
            let (k, v) = pair?;
            let key = KS::dec_text(k, r.elem())?;
            if m.get(&key).is_some() {
                return bad("duplicate map key");
            }
            let val = VS::dec_text(v, r.value())?;
            m.set(key, val);
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<OrderedMap<K, V>> {
        b.expect(T_MAP, "a map")?;
        let n = b.len()?;
        let mut m = OrderedMap::new();
        for _ in 0..n {
            let key = KS::dec_bin(b, r.elem())?;
            if m.get(&key).is_some() {
                return bad("duplicate map key");
            }
            let val = VS::dec_bin(b, r.value())?;
            m.set(key, val);
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
}

/// An `OrderedMap`: a `Map`'s array of pairs, in key order; decoding puts the pairs in key order, so they may come in
/// any order, and refuses a key twice once its value is read, as the interpreter does (6.7; X-1174).
impl<K: PartialOrd, V, KS: Shape<K>, VS: Shape<V>> Shape<SortedMap<K, V>> for MapOf<KS, VS> {
    fn enc_text(v: &SortedMap<K, V>, out: &mut String) {
        enc_pairs_text::<K, V, KS, VS>(v.iter(), out)
    }
    fn enc_bin(v: &SortedMap<K, V>, out: &mut Vec<u8>) {
        enc_pairs_bin::<K, V, KS, VS>(v.count() as usize, v.iter(), out)
    }
    fn dec_text(j: &J, r: &Refine) -> D<SortedMap<K, V>> {
        let mut m = SortedMap::new();
        for pair in text_pairs(j, None)? {
            let (k, v) = pair?;
            let key = KS::dec_text(k, r.elem())?;
            let val = VS::dec_text(v, r.value())?;
            if m.contains_key::<K>(&key) {
                return bad("duplicate map key");
            }
            m.set(key, val);
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<SortedMap<K, V>> {
        b.expect(T_MAP, "a map")?;
        let n = b.len()?;
        let mut m = SortedMap::new();
        for _ in 0..n {
            let key = KS::dec_bin(b, r.elem())?;
            let val = VS::dec_bin(b, r.value())?;
            if m.contains_key::<K>(&key) {
                return bad("duplicate map key");
            }
            m.set(key, val);
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
}

/// A `FixedMap`: a `Map`'s pairs, refused before any is read when there are more than `N` (6.7; X-1176).
impl<K: PartialEq, V, KS: Shape<K>, VS: Shape<V>, const N: usize> Shape<crate::fixed::FixedMap<K, V, N>> for MapOf<KS, VS> {
    fn enc_text(v: &crate::fixed::FixedMap<K, V, N>, out: &mut String) {
        enc_pairs_text::<K, V, KS, VS>(v.iter(), out)
    }
    fn enc_bin(v: &crate::fixed::FixedMap<K, V, N>, out: &mut Vec<u8>) {
        enc_pairs_bin::<K, V, KS, VS>(v.count() as usize, v.iter(), out)
    }
    fn dec_text(j: &J, r: &Refine) -> D<crate::fixed::FixedMap<K, V, N>> {
        let mut m = crate::fixed::FixedMap::new();
        for pair in text_pairs(j, Some(N))? {
            let (k, v) = pair?;
            let key = KS::dec_text(k, r.elem())?;
            if m.get(&key).is_some() {
                return bad("duplicate map key");
            }
            let val = VS::dec_text(v, r.value())?;
            if m.set(key, val).is_err() {
                return bad("fixed capacity exceeded");
            }
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<crate::fixed::FixedMap<K, V, N>> {
        b.expect(T_MAP, "a map")?;
        let n = b.len()?;
        if n > N {
            return bad("fixed capacity exceeded");
        }
        let mut m = crate::fixed::FixedMap::new();
        for _ in 0..n {
            let key = KS::dec_bin(b, r.elem())?;
            if m.get(&key).is_some() {
                return bad("duplicate map key");
            }
            let val = VS::dec_bin(b, r.value())?;
            if m.set(key, val).is_err() {
                return bad("fixed capacity exceeded");
            }
        }
        r.check_length(m.count() as usize)?;
        Ok(m)
    }
}

impl<T: std::hash::Hash + Eq + Clone, S: Shape<T>> Shape<OrderedSet<T>> for SetOf<S> {
    fn enc_text(v: &OrderedSet<T>, out: &mut String) {
        enc_items_text::<T, S>(v.iter(), out)
    }
    fn enc_bin(v: &OrderedSet<T>, out: &mut Vec<u8>) {
        out.push(T_SET);
        varint(out, v.count() as u128);
        for x in v.iter() {
            S::enc_bin(x, out);
        }
    }
    fn dec_text(j: &J, r: &Refine) -> D<OrderedSet<T>> {
        let xs = match j {
            J::Arr(xs) => xs,
            J::Null => return bad(NULL_VALUE),
            _ => return bad("expected an array"),
        };
        let items: Vec<T> = xs.iter().map(|x| S::dec_text(x, r.elem())).collect::<D<_>>()?;
        let mut s = OrderedSet::new();
        for x in items {
            if !s.add(x) {
                return bad("duplicate set element");
            }
        }
        r.check_length(s.count() as usize)?;
        Ok(s)
    }
    fn dec_bin(b: &mut Bin, r: &Refine) -> D<OrderedSet<T>> {
        b.expect(T_SET, "a set")?;
        let n = b.len()?;
        let mut s = OrderedSet::new();
        for _ in 0..n {
            if !s.add(S::dec_bin(b, r.elem())?) {
                return bad("duplicate set element");
            }
        }
        r.check_length(s.count() as usize)?;
        Ok(s)
    }
}

macro_rules! tuple_shape {
    ($n:expr; $($t:ident $s:ident $i:tt),+) => {
        impl<$($t, $s: Shape<$t>),+> Shape<($($t,)+)> for TupleOf<($($s,)+)> {
            fn enc_text(v: &($($t,)+), out: &mut String) {
                out.push('[');
                let mut first = true;
                $(
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    $s::enc_text(&v.$i, out);
                )+
                let _ = first;
                out.push(']');
            }
            fn enc_bin(v: &($($t,)+), out: &mut Vec<u8>) {
                out.push(T_TUPLE);
                varint(out, $n);
                $( $s::enc_bin(&v.$i, out); )+
            }
            fn dec_text(j: &J, r: &Refine) -> D<($($t,)+)> {
                match j {
                    J::Arr(xs) if xs.len() == $n => Ok(($($s::dec_text(&xs[$i], r.item($i))?,)+)),
                    J::Null => bad(NULL_VALUE),
                    _ => bad(format!("expected {} elements", $n)),
                }
            }
            fn dec_bin(b: &mut Bin, r: &Refine) -> D<($($t,)+)> {
                b.expect(T_TUPLE, "a tuple")?;
                if b.len()? != $n {
                    return bad("wrong tuple arity");
                }
                Ok(($($s::dec_bin(b, r.item($i))?,)+))
            }
        }
        impl<$($t: Codec),+> Codec for ($($t,)+) {
            fn enc_text(&self, out: &mut String) {
                <TupleOf<($(plain!($t),)+)> as Shape<($($t,)+)>>::enc_text(self, out)
            }
            fn enc_bin(&self, out: &mut Vec<u8>) {
                <TupleOf<($(plain!($t),)+)> as Shape<($($t,)+)>>::enc_bin(self, out)
            }
            fn dec_text(j: &J, r: &Refine) -> D<Self> {
                <TupleOf<($(plain!($t),)+)> as Shape<($($t,)+)>>::dec_text(j, r)
            }
            fn dec_bin(b: &mut Bin, r: &Refine) -> D<Self> {
                <TupleOf<($(plain!($t),)+)> as Shape<($($t,)+)>>::dec_bin(b, r)
            }
        }
    };
}
macro_rules! plain {
    ($t:ident) => {
        Plain
    };
}
tuple_shape!(2; A SA 0, B SB 1);
tuple_shape!(3; A SA 0, B SB 1, C SC 2);
tuple_shape!(4; A SA 0, B SB 1, C SC 2, E SE 3);

/// A collection's own codec: its shape over elements written by their own codecs.
macro_rules! plain_codec {
    (impl[$($g:tt)*] $ty:ty => $shape:ty) => {
        impl<$($g)*> Codec for $ty {
            fn enc_text(&self, out: &mut String) {
                <$shape as Shape<$ty>>::enc_text(self, out)
            }
            fn enc_bin(&self, out: &mut Vec<u8>) {
                <$shape as Shape<$ty>>::enc_bin(self, out)
            }
            fn dec_text(j: &J, r: &Refine) -> D<Self> {
                <$shape as Shape<$ty>>::dec_text(j, r)
            }
            fn dec_bin(b: &mut Bin, r: &Refine) -> D<Self> {
                <$shape as Shape<$ty>>::dec_bin(b, r)
            }
            fn optional() -> bool {
                <$shape as Shape<$ty>>::optional()
            }
        }
    };
}
plain_codec!(impl[T: Codec] Vec<T> => ListOf<Plain>);
plain_codec!(impl[T: Codec] Option<T> => OptionOf<Plain>);
plain_codec!(impl[K: Codec + std::hash::Hash + Eq + Clone, V: Codec] OrderedMap<K, V> => MapOf<Plain, Plain>);
plain_codec!(impl[K: Codec + PartialOrd, V: Codec] SortedMap<K, V> => MapOf<Plain, Plain>);
plain_codec!(impl[T: Codec + std::hash::Hash + Eq + Clone] OrderedSet<T> => SetOf<Plain>);
plain_codec!(impl[T: Codec, const N: usize] crate::fixed::FixedList<T, N> => ListOf<Plain>);
plain_codec!(impl[K: Codec + PartialEq, V: Codec, const N: usize] crate::fixed::FixedMap<K, V, N> => MapOf<Plain, Plain>);

// ---- helpers for the generated impls (classes, records, enums) ----------------------------------------------------

/// The fields of an object, by name, with unknown and duplicate keys refused (6.10).
pub fn fields<'j>(j: &'j J, names: &[&str]) -> D<Vec<Option<&'j J>>> {
    let items = match j {
        J::Obj(items) => items,
        J::Null => return bad("null where an object is expected"),
        _ => return bad("expected an object"),
    };
    let mut out: Vec<Option<&J>> = vec![None; names.len()];
    for (k, v) in items {
        let i = match names.iter().position(|n| n == k) {
            Some(i) => i,
            None if lenient() => continue,
            None => return Err(Invalid { code: "codec.unknown_field", detail: k.clone() }),
        };
        if out[i].is_some() {
            return bad(format!("duplicate field {}", fortis_runtime::json::quoted(k)));
        }
        out[i] = Some(v);
    }
    Ok(out)
}

/// A variant's payload fields: in the wire format the variant's object without its `kind` (Platform 4.5).
pub fn payload_fields<'j>(j: &'j J, names: &[&str]) -> D<Vec<Option<&'j J>>> {
    if !wire() {
        return fields(j, names);
    }
    let items = match j {
        J::Obj(items) => items,
        _ => return bad("expected an object"),
    };
    let mut out: Vec<Option<&J>> = vec![None; names.len()];
    for (k, v) in items {
        if k == "kind" {
            continue;
        }
        let i = match names.iter().position(|n| n == k) {
            Some(i) => i,
            None if lenient() => continue,
            None => return Err(Invalid { code: "codec.unknown_field", detail: k.clone() }),
        };
        if out[i].is_some() {
            return bad(format!("duplicate field {}", fortis_runtime::json::quoted(k)));
        }
        out[i] = Some(v);
    }
    Ok(out)
}

/// A variant's opening in text: `{"Variant":{` canonically, `{"kind":"Variant",` in the wire format.
pub fn variant_open(name: &str, out: &mut String) {
    out.push('{');
    if wire() {
        text_field_name("kind", out);
        json_string(name, out);
        out.push(',');
    } else {
        text_field_name(name, out);
        out.push('{');
    }
}

/// A variant's closing in text, after its payload fields.
pub fn variant_close(out: &mut String) {
    out.push_str(if wire() { "}" } else { "}}" });
}

/// One field of an object: decoded when present, else its default, else `null` for an optional, else missing.
pub fn field<T: Codec>(v: Option<&J>, name: &str, r: &Refine, default: Option<fn() -> T>) -> D<T> {
    match v {
        Some(j) => <Plain as Shape<T>>::dec_text(j, r),
        None => match default {
            Some(d) => Ok(d()),
            None if T::optional() => T::dec_text(&J::Null, r),
            None => bad(format!("missing field {}", fortis_runtime::json::quoted(name))),
        },
    }
}

pub fn record_header(b: &mut Bin, n: usize) -> D<()> {
    b.expect(T_RECORD, "a record")?;
    if b.len()? != n {
        return bad("wrong field count");
    }
    Ok(())
}

pub fn text_field_name(name: &str, out: &mut String) {
    json_string(name, out);
    out.push(':');
}

// ---- entry points ------------------------------------------------------------------------------------------------

pub fn to_text<T: Codec>(v: &T) -> String {
    let mut out = String::new();
    v.enc_text(&mut out);
    out
}

thread_local! {
    /// (wire, lenient): the JSON wire format of Platform 4.5 instead of the canonical text, and whether object keys a
    /// type does not declare are ignored; set for the extent of one `to_json` or `from_json` (X-903)
    static MODE: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

fn wire() -> bool {
    MODE.with(|m| m.get().0)
}

fn lenient() -> bool {
    MODE.with(|m| m.get().1)
}

struct Mode((bool, bool));

impl Mode {
    fn set(wire: bool, lenient: bool) -> Mode {
        Mode(MODE.with(|m| m.replace((wire, lenient))))
    }
}

impl Drop for Mode {
    fn drop(&mut self) {
        MODE.with(|m| m.set(self.0));
    }
}

fn wire_rule<T>(r: Result<T, fortis_runtime::json::Invalid>) -> D<T> {
    r.map_err(|e| Invalid { code: e.code, detail: e.detail })
}

/// `v.toJson()`: the JSON wire text (Platform 4.5; X-903).
pub fn to_json<T: Codec>(v: &T) -> String {
    let _mode = Mode::set(true, false);
    to_text(v)
}

/// `Bytes` in the JSON wire format: base64url without padding.
pub fn bytes_to_json(v: &[u8]) -> String {
    let _mode = Mode::set(true, false);
    bytes_to_text(v)
}

/// `T.fromJson(s)`: the value, or `codec.invalid`, `codec.unknown_field` or a refinement failure (X-903).
pub fn from_json<T: Codec>(s: &str, r: &Refine, origin: &'static str) -> Outcome<T> {
    let _mode = Mode::set(true, false);
    from_text(s, r, origin)
}

/// A request body's value of `T`: `lenient` ignores object keys `T` does not declare (the `http` property `lenient`).
pub fn from_json_body<T: Codec>(s: &str, r: &Refine, lenient: bool, origin: &'static str) -> Outcome<T> {
    let _mode = Mode::set(true, lenient);
    from_text(s, r, origin)
}

/// A request parameter's value from its JSON wire text (Platform 4.5; v0.3 R5, X-923): `lenient` ignores object
/// keys `T` does not declare. The codec's own failure, for the dispatcher's 422 problem.
pub fn from_json_param<T: Codec>(s: &str, r: &Refine, lenient: bool) -> D<T> {
    from_json_param_as::<Plain, T>(s, r, lenient)
}

pub fn to_bytes<T: Codec>(v: &T) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    v.enc_bin(&mut out);
    out
}

/// `v.toText()`, `toBytes()` and `toJson()` of a position of shape `S` (D-2001).
pub fn to_text_as<S: Shape<T>, T>(v: &T) -> String {
    let mut out = String::new();
    S::enc_text(v, &mut out);
    out
}

pub fn to_bytes_as<S: Shape<T>, T>(v: &T) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    S::enc_bin(v, &mut out);
    out
}

pub fn to_json_as<S: Shape<T>, T>(v: &T) -> String {
    let _mode = Mode::set(true, false);
    to_text_as::<S, T>(v)
}

/// A field or payload of a generated impl written or read by its shape (D-2001).
pub fn enc_text_as<S: Shape<T>, T>(v: &T, out: &mut String) {
    S::enc_text(v, out)
}

pub fn enc_bin_as<S: Shape<T>, T>(v: &T, out: &mut Vec<u8>) {
    S::enc_bin(v, out)
}

pub fn dec_bin_as<S: Shape<T>, T>(b: &mut Bin, r: &Refine) -> D<T> {
    S::dec_bin(b, r)
}

/// One field of an object by its shape: decoded when present, else its default, else `null` for an optional, else
/// missing (as [`field`]).
pub fn field_as<S: Shape<T>, T>(v: Option<&J>, name: &str, r: &Refine, default: Option<fn() -> T>) -> D<T> {
    match v {
        Some(j) => S::dec_text(j, r),
        None => match default {
            Some(d) => Ok(d()),
            None if S::optional() => S::dec_text(&J::Null, r),
            None => bad(format!("missing field {}", fortis_runtime::json::quoted(name))),
        },
    }
}

/// `T.fromText(s)`, `fromBytes(b)` and `fromJson(s)` of a position of shape `S` (D-2001).
pub fn from_text_as<S: Shape<T>, T>(s: &str, r: &Refine, origin: &'static str) -> Outcome<T> {
    parse_text(s).and_then(|j| S::dec_text(&j, r)).map_err(|e| failure(e, origin))
}

pub fn from_json_as<S: Shape<T>, T>(s: &str, r: &Refine, origin: &'static str) -> Outcome<T> {
    let _mode = Mode::set(true, false);
    from_text_as::<S, T>(s, r, origin)
}

pub fn from_json_param_as<S: Shape<T>, T>(s: &str, r: &Refine, lenient: bool) -> D<T> {
    let _mode = Mode::set(true, lenient);
    parse_text(s).and_then(|j| S::dec_text(&j, r))
}

pub fn from_bytes_as<S: Shape<T>, T>(data: &[u8], r: &Refine, origin: &'static str) -> Outcome<T> {
    if data.len() < 4 || &data[..4] != MAGIC {
        return Err(failure(Invalid { code: "codec.invalid", detail: "missing canonical binary header FTB\\x01".into() }, origin));
    }
    let mut b = Bin { d: data, i: 4 };
    let v = S::dec_bin(&mut b, r).map_err(|e| failure(e, origin))?;
    if b.i != data.len() {
        return Err(failure(Invalid { code: "codec.invalid", detail: "trailing bytes after the value".into() }, origin));
    }
    Ok(v)
}

fn failure(e: Invalid, origin: &'static str) -> Failure {
    Failure::new(e.code, origin).with("detail", Dyn::Str(e.detail))
}

/// `T.fromText(s)`: the value, or `codec.invalid`, `codec.unknown_field` or a refinement failure.
pub fn from_text<T: Codec>(s: &str, r: &Refine, origin: &'static str) -> Outcome<T> {
    from_text_as::<Plain, T>(s, r, origin)
}

/// `T.fromBytes(b)`.
pub fn from_bytes<T: Codec>(data: &[u8], r: &Refine, origin: &'static str) -> Outcome<T> {
    from_bytes_as::<Plain, T>(data, r, origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_refinement_details() {
        use fortis_testkit::{read_cases, Json};
        for row in read_cases("codec/refinement_details.json") {
            let input = &row.input;
            let lo = input.get("lo").and_then(Json::as_i64).map(i128::from);
            let hi = input.get("hi").and_then(Json::as_i64).map(i128::from);
            let value = input.get("value").unwrap();
            let refinement = Refine { lo, hi, scalars: Some((lo, hi)), length: Some((lo, hi)), ..Refine::NONE };
            let result = match input.get("kind").and_then(Json::as_str).unwrap() {
                "int" => refinement.check_int(value.as_i64().unwrap() as i128).map(|_| ()),
                "string" => refinement.check_scalars(value.as_str().unwrap()),
                "length" => refinement.check_length(value.as_i64().unwrap() as usize),
                _ => unreachable!(),
            };
            let error = result.err().expect("refinement must fail");
            assert_eq!(error.code, "refinement.out_of_range", "{}", row.name);
            assert_eq!(error.detail, row.expect.as_str().unwrap(), "{}", row.name);
        }
    }



    #[test]
    fn primitives_round_trip_in_both_formats() {
        let v: Vec<(i64, String)> = vec![(1, "a".into()), (-300, "é\n".into())];
        let t = to_text(&v);
        assert_eq!(t, "[[1,\"a\"],[-300,\"é\\n\"]]");
        assert_eq!(from_text::<Vec<(i64, String)>>(&t, &Refine::NONE, "t").ok(), Some(v.clone()));
        let b = to_bytes(&v);
        assert_eq!(from_bytes::<Vec<(i64, String)>>(&b, &Refine::NONE, "t").ok(), Some(v));
    }

    #[test]
    fn refinements_and_ranges_fail_with_their_codes() {
        const PERCENT: Refine = Refine { lo: Some(0), hi: Some(100), ..Refine::NONE };
        assert_eq!(from_text::<i64>("101", &PERCENT, "t").err().map(|f| f.code), Some("refinement.out_of_range"));
        assert_eq!(from_text::<i64>("99999999999999999999", &Refine::NONE, "t").err().map(|f| f.code), Some("codec.invalid"));
        assert_eq!(from_text::<i64>("\"1\"", &Refine::NONE, "t").err().map(|f| f.code), Some("codec.invalid"));
        assert_eq!(from_text::<i64>("1 x", &Refine::NONE, "t").err().map(|f| f.code), Some("codec.invalid"));
    }

    #[test]
    fn base64_is_strict() {
        assert_eq!(base64_decode(&base64_encode(b"foobar")).as_deref(), Some(&b"foobar"[..]));
        assert!(base64_decode("Zm9").is_none());
    }
}

/// A `Bytes` field or value: base64 text, or a byte string.
pub fn dec_bytes_text(j: &J) -> D<Vec<u8>> {
    match j {
        J::Str(s) if wire() => fortis_runtime::json::base64url_decode(s).ok_or(Invalid { code: "codec.invalid", detail: "bad base64url".into() }),
        J::Str(s) => base64_decode(s).ok_or(Invalid { code: "codec.invalid", detail: "bad base64".into() }),
        _ => bad("expected base64 text"),
    }
}

pub fn dec_bytes_bin(b: &mut Bin) -> D<Vec<u8>> {
    b.expect(T_BYTES, "bytes")?;
    let n = b.len()?;
    Ok(b.take(n)?.to_vec())
}

/// `Bytes.toText()` / `toBytes()` (a byte vector is not a list in the canonical formats).
pub fn bytes_to_text(v: &[u8]) -> String {
    let mut out = String::new();
    BytesCodec::enc_text(v, &mut out);
    out
}

pub fn bytes_to_bytes(v: &[u8]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    BytesCodec::enc_bin(v, &mut out);
    out
}

pub use fortis_runtime::json::quoted;

/// Why a variant does not decode, in the interpreter's and the VM's words (D-2004): a bare name that is no
/// payload-free variant, a wire object whose `kind` is no variant with a payload, or a one-key object that names no
/// variant at all.
pub fn no_variant<T>(name: &str, body: Option<&J>) -> D<T> {
    match body {
        None => bad(format!("no payload-free variant {}", quoted(name))),
        Some(_) if wire() => bad(format!("no variant with a payload {}", quoted(name))),
        Some(_) => bad(format!("no variant {}", quoted(name))),
    }
}

/// Whether a one-key object may give a payload-free variant (`{"Idle":{}}`): the canonical text reads it as the
/// variant, with no fields, as the interpreter and the VM do; the wire format names a variant with a payload only.
pub fn canonical_text() -> bool {
    !wire()
}

/// A variant's tag in an object (`{"Variant":{...}}`): the only key, and its body.
pub fn variant(j: &J) -> D<(&str, Option<&J>)> {
    if wire() {
        // `{"kind": "Variant", field: ...}` (Platform 4.5): the body is the object; `payload_fields` skips `kind`
        if let J::Obj(items) = j {
            let kinds: Vec<&J> = items.iter().filter(|(k, _)| k == "kind").map(|(_, v)| v).collect();
            return match kinds.as_slice() {
                [J::Str(v)] => Ok((v.as_str(), Some(j))),
                _ => bad("a variant with a payload names its variant in one `kind` string"),
            };
        }
    }
    match j {
        J::Str(s) => Ok((s.as_str(), None)),
        J::Obj(items) if items.len() == 1 => Ok((items[0].0.as_str(), Some(&items[0].1))),
        _ => bad("expected a variant"),
    }
}
