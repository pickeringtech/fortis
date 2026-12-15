//! The `regex` binding's engine (Language Reference 16.2; X-145, X-1405): a parser, a checker and a Pike VM.
//!
//! One engine per toolchain language. This is the Rust one, which the VM and native code run and the Rust checker
//! (fortis-types) parses with; `interpreter/patterns.py` is its Python twin. `tests/cases/regex/patterns.json` and
//! `matches.json` hold both to the same answers, record for record.
//!
//! A pattern is a sequence of items: one per scalar of the block's text, and a hole's index for each hole. At run
//! time the generated code passes the text with each hole written `\h` (an escape the checker refuses in source)
//! and the holes' display texts, each matched literally as one atom.
//!
//! Matching never backtracks. The VM runs every thread in step over the text, in the order a backtracking matcher
//! would try them, and keeps one thread per instruction and iteration state, so its time is linear in the text. An
//! iteration of a repetition beyond its minimum that matches nothing ends the repetition (its captures stand), as a
//! backtracking matcher's zero-width check does.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

const WHITE_SPACE: &[(u32, u32)] = &[(0x9, 0xD), (0x20, 0x20), (0x85, 0x85), (0xA0, 0xA0), (0x1680, 0x1680), (0x2000, 0x200A),
    (0x2028, 0x2029), (0x202F, 0x202F), (0x205F, 0x205F), (0x3000, 0x3000)];
const DIGIT: &[(u32, u32)] = &[(0x30, 0x39)];
const WORD: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)];
const MAX_SCALAR: u32 = 0x10FFFF;
/// The compiled size a pattern may have (each atom, group boundary and alternative a step).
pub const STEP_LIMIT: u64 = 10_000;
/// The largest bound of a counted repetition.
pub const BOUND_LIMIT: u64 = 1_000;
/// The longest digit group an integer field may take.
pub const MAX_DIGITS: u64 = 18;
const ESCAPED: &str = "\\.*+?()[]{}|^$-/#";
/// `\h`: a hole's slot in the run-time pattern; never valid in source.
pub const HOLE_ESCAPE: char = 'h';

/// One item of a pattern: a scalar of its text, or a hole (its index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Char(char),
    Hole(usize),
}

/// A refused pattern: `code` E-EMB-002 or E-EMB-003, `offset` the item at fault (None: the opening fence),
/// `construct` what was refused, in a word or two, and `message` the record's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    pub code: &'static str,
    pub offset: Option<usize>,
    pub construct: String,
    pub message: String,
}

/// A named group of a checked pattern: whether it can be left out of a match, when it matches only ASCII digits the
/// most it can match, and the item offset of its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub optional: bool,
    pub digits: Option<u64>,
    pub at: usize,
}

/// A checked pattern: its flags, its named groups in order and its compiled size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analysis {
    pub flags: String,
    pub groups: Vec<Group>,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Start,
    End,
    Bol,
    Eol,
    Word,
    NotWord,
}

#[derive(Clone, Debug)]
enum Node {
    Lit(char),
    Hole(usize, usize),
    Any,
    Class(Vec<(u32, u32)>, bool),
    Assert(Anchor),
    Group(Option<String>, Box<Node>),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Rep(Box<Node>, u64, Option<u64>, bool),
}

fn complement(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut sorted = ranges.to_vec();
    sorted.sort();
    let (mut out, mut lo) = (vec![], 0u32);
    for (a, b) in sorted {
        if a > lo {
            out.push((lo, a - 1));
        }
        lo = lo.max(b + 1);
    }
    if lo <= MAX_SCALAR {
        out.push((lo, MAX_SCALAR));
    }
    out
}

fn merged(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort();
    let mut out: Vec<(u32, u32)> = vec![];
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn shorthand(c: char) -> Option<Vec<(u32, u32)>> {
    let ranges = match c.to_ascii_lowercase() {
        'd' => DIGIT,
        'w' => WORD,
        's' => WHITE_SPACE,
        _ => return None,
    };
    Some(if c.is_ascii_lowercase() { ranges.to_vec() } else { complement(ranges) })
}

fn is_hex(item: Option<Item>) -> bool {
    matches!(item, Some(Item::Char(c)) if c.is_ascii_hexdigit())
}

fn control(c: char) -> Option<char> {
    Some(match c {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        'f' => '\x0c',
        'v' => '\x0b',
        _ => return None,
    })
}

struct Parser<'p> {
    items: &'p [Item],
    i: usize,
    flags: String,
    /// (name, offset of its first scalar)
    groups: Vec<(String, usize)>,
    last_class: Vec<(u32, u32)>,
}

type Parsed<T> = Result<T, PatternError>;

fn refuse<T>(code: &'static str, offset: Option<usize>, construct: &str, message: String) -> Parsed<T> {
    Err(PatternError { code, offset, construct: construct.into(), message })
}

impl<'p> Parser<'p> {
    fn at(&self, k: isize) -> Option<Item> {
        let j = self.i as isize + k;
        if j < 0 {
            return None;
        }
        self.items.get(j as usize).copied()
    }
    fn ch(&self, k: isize) -> Option<char> {
        match self.at(k) {
            Some(Item::Char(c)) => Some(c),
            _ => None,
        }
    }
    fn is(&self, k: isize, c: char) -> bool {
        self.at(k) == Some(Item::Char(c))
    }
    fn bad<T>(&self, construct: &str, message: impl Into<String>) -> Parsed<T> {
        refuse("E-EMB-002", Some(self.i), construct, message.into())
    }
    fn bad_at<T>(&self, construct: &str, message: impl Into<String>, offset: usize) -> Parsed<T> {
        refuse("E-EMB-002", Some(offset), construct, message.into())
    }
    fn hole_bad<T>(&self, context: &str, message: &str, offset: usize) -> Parsed<T> {
        refuse("E-EMB-003", Some(offset), context, message.into())
    }

    fn start_flags(&mut self) -> Parsed<()> {
        if !(self.is(0, '(') && self.is(1, '?')) {
            return Ok(());
        }
        let (mut j, mut letters) = (2isize, String::new());
        while let Some(c) = self.ch(j).filter(|c| c.is_ascii_alphabetic()) {
            letters.push(c);
            j += 1;
        }
        if letters.is_empty() || !self.is(j, ')') {
            return Ok(());
        }
        for (k, c) in letters.chars().enumerate() {
            if !"ims".contains(c) {
                return self.bad_at("unknown flag", format!("`{c}` is not a flag: the flags are i, m and s"), 2 + k);
            }
            if letters[..k].contains(c) {
                return self.bad_at("repeated flag", format!("the flag `{c}` is written twice"), 2 + k);
            }
        }
        self.flags = letters;
        self.i = j as usize + 1;
        Ok(())
    }

    fn alternation(&mut self, top: bool) -> Parsed<Node> {
        let mut branches = vec![self.concat()?];
        while self.is(0, '|') {
            self.i += 1;
            branches.push(self.concat()?);
        }
        if top && self.i < self.items.len() {
            return self.bad("unbalanced parenthesis", "a `)` with no `(` before it");
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Node::Alt(branches) })
    }

    fn concat(&mut self) -> Parsed<Node> {
        let mut parts = vec![];
        loop {
            match self.at(0) {
                None | Some(Item::Char('|')) | Some(Item::Char(')')) => break,
                _ => parts.push(self.repeat()?),
            }
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Node::Cat(parts) })
    }

    /// The quantifier at the cursor as (min, max, counted, length), or None.
    fn quantifier(&self) -> Option<(u64, Option<u64>, bool, usize)> {
        match self.ch(0) {
            Some('*') => return Some((0, None, false, 1)),
            Some('+') => return Some((1, None, false, 1)),
            Some('?') => return Some((0, Some(1), false, 1)),
            Some('{') => {}
            _ => return None,
        }
        let number = |digits: &str| digits.parse::<u64>().unwrap_or(u64::MAX);
        let mut j = 1isize;
        let mut digits = String::new();
        while let Some(c) = self.ch(j).filter(|c| c.is_ascii_digit()) {
            digits.push(c);
            j += 1;
        }
        if digits.is_empty() {
            return None;
        }
        let low = number(&digits);
        let mut high = Some(low);
        if self.is(j, ',') {
            j += 1;
            let mut more = String::new();
            while let Some(c) = self.ch(j).filter(|c| c.is_ascii_digit()) {
                more.push(c);
                j += 1;
            }
            high = if more.is_empty() { None } else { Some(number(&more)) };
        }
        if !self.is(j, '}') {
            return None;
        }
        Some((low, high, true, j as usize + 1))
    }

    fn repeat(&mut self) -> Parsed<Node> {
        let atom = self.atom()?;
        let Some((low, high, counted, length)) = self.quantifier() else {
            return Ok(atom);
        };
        if matches!(atom, Node::Assert(_)) {
            return self.bad("repetition of an anchor", "an anchor matches no text, so it cannot be repeated");
        }
        let at = self.i;
        if counted {
            if low > BOUND_LIMIT || high.is_some_and(|h| h > BOUND_LIMIT) {
                return self.bad_at("bound over 1,000", "a repetition's bounds are at most 1,000", at);
            }
            if let Some(h) = high.filter(|h| *h < low) {
                return self.bad_at("bounds out of order", format!("the bounds {low} and {h} are out of order"), at);
            }
            if let Some(hole) = first_hole(&atom) {
                return self.hole_bad("counted repetition", "a hole cannot be under a counted repetition; use ?, * or +, or repeat the value in code", hole);
            }
        }
        self.i += length;
        let mut greedy = true;
        if self.is(0, '?') {
            greedy = false;
            self.i += 1;
        }
        if self.is(0, '+') {
            return self.bad("possessive repetition", "possessive repetition is not supported: Fortis patterns never backtrack, so write the repetition plainly");
        }
        if self.quantifier().is_some() {
            return self.bad("repetition of a repetition", "a repetition cannot be repeated directly; put it in a group first");
        }
        Ok(Node::Rep(Box::new(atom), low, high, greedy))
    }

    fn atom(&mut self) -> Parsed<Node> {
        let at = self.i;
        let c = match self.at(0) {
            Some(Item::Hole(k)) => {
                self.i += 1;
                return Ok(Node::Hole(k, at));
            }
            Some(Item::Char(c)) => c,
            None => unreachable!("an atom at the end"),
        };
        match c {
            '\n' | '\r' => self.bad("line end", "a pattern cannot hold a line end; write \\n"),
            '(' => self.group(),
            '[' => self.bracket(),
            '.' => {
                self.i += 1;
                Ok(Node::Any)
            }
            '^' => {
                self.i += 1;
                Ok(Node::Assert(if self.flags.contains('m') { Anchor::Bol } else { Anchor::Start }))
            }
            '$' => {
                self.i += 1;
                Ok(Node::Assert(if self.flags.contains('m') { Anchor::Eol } else { Anchor::End }))
            }
            '\\' => self.escape(false),
            '*' | '+' | '?' => self.bad("repetition of nothing", format!("`{c}` repeats nothing; write \\{c} for the character")),
            '{' => {
                if self.quantifier().is_some() {
                    return self.bad("repetition of nothing", "a counted repetition repeats nothing; write \\{ for the character");
                }
                self.bad("unescaped brace", "a `{` that starts no repetition is written \\{")
            }
            '}' => self.bad("unescaped brace", "a `}` is written \\}"),
            ']' => self.bad("unescaped bracket", "a `]` outside a class is written \\]"),
            _ => {
                self.i += 1;
                Ok(Node::Lit(c))
            }
        }
    }

    fn group(&mut self) -> Parsed<Node> {
        let open_at = self.i;
        if !self.is(1, '?') {
            self.i += 1;
            let inner = self.alternation(false)?;
            self.close(open_at)?;
            return Ok(Node::Group(None, Box::new(inner)));
        }
        let next = self.at(2);
        if next == Some(Item::Char(':')) {
            self.i += 3;
            let inner = self.alternation(false)?;
            self.close(open_at)?;
            return Ok(Node::Group(None, Box::new(inner)));
        }
        if next == Some(Item::Char('<')) && !self.is(3, '=') && !self.is(3, '!') {
            self.i += 3;
            let name_at = self.i;
            let mut name = String::new();
            loop {
                match self.at(0) {
                    None => return self.bad_at("unclosed group name", "a group's name ends with `>`", open_at),
                    Some(Item::Hole(_)) => return self.hole_bad("group name", "a hole cannot be part of a group's name", self.i),
                    Some(Item::Char('>')) => break,
                    Some(Item::Char('\n' | '\r')) => return self.bad("line end", "a pattern cannot hold a line end; write \\n"),
                    Some(Item::Char(c)) => name.push(c),
                }
                self.i += 1;
            }
            self.i += 1;
            self.groups.push((name.clone(), name_at));
            let inner = self.alternation(false)?;
            self.close(open_at)?;
            return Ok(Node::Group(Some(name), Box::new(inner)));
        }
        match next {
            Some(Item::Char('=' | '!')) => self.bad_at("lookahead", "lookahead is not supported: Fortis patterns match in linear time; match more and test the group", open_at),
            Some(Item::Char('<')) => self.bad_at("lookbehind", "lookbehind is not supported: Fortis patterns match in linear time; match more and test the group", open_at),
            Some(Item::Char('>')) => self.bad_at("atomic group", "an atomic group is not supported: Fortis patterns never backtrack, so write the group plainly", open_at),
            Some(Item::Char('(')) => self.bad_at("conditional", "a conditional group is not supported; match each form as an alternative", open_at),
            Some(Item::Char('P')) => self.bad_at("Python-style group", "a named group is written (?<name>…)", open_at),
            Some(Item::Char('#')) => self.bad_at("comment group", "a pattern has no comments; write the comment in Fortis beside the block", open_at),
            Some(Item::Hole(_)) => self.hole_bad("flag group", "a hole cannot be part of a group's flags", self.i + 2),
            Some(Item::Char(c)) if c.is_ascii_alphabetic() || c == '-' => {
                self.bad_at("flag group after the start", "flags are written once, as (?ims) at the very start of the pattern", open_at)
            }
            _ => self.bad_at("unknown group", "`(?` starts no group Fortis patterns have: write (?:…) or (?<name>…)", open_at),
        }
    }

    fn close(&mut self, open_at: usize) -> Parsed<()> {
        if !self.is(0, ')') {
            return self.bad_at("unbalanced parenthesis", "a `(` with no `)` to close it", open_at);
        }
        self.i += 1;
        Ok(())
    }

    fn escape(&mut self, in_class: bool) -> Parsed<Node> {
        let c = match self.at(1) {
            None => return self.bad("trailing backslash", "a `\\` at the end of a pattern escapes nothing"),
            Some(Item::Hole(_)) => return self.hole_bad("after a backslash", "a hole cannot follow `\\`", self.i + 1),
            Some(Item::Char(c)) => c,
        };
        if ESCAPED.contains(c) {
            self.i += 2;
            return Ok(Node::Lit(c));
        }
        if let Some(value) = control(c) {
            self.i += 2;
            return Ok(Node::Lit(value));
        }
        if c == 'x' {
            if is_hex(self.at(2)) && is_hex(self.at(3)) {
                let value = u32::from_str_radix(&format!("{}{}", self.ch(2).unwrap(), self.ch(3).unwrap()), 16).unwrap();
                self.i += 4;
                return Ok(Node::Lit(char::from_u32(value).unwrap()));
            }
            return self.bad("hexadecimal escape", "\\x takes exactly two hexadecimal digits, as \\x41");
        }
        if c == 'u' {
            if self.is(2, '{') {
                let (mut j, mut digits) = (3isize, String::new());
                while is_hex(self.at(j)) && digits.chars().count() < 7 {
                    digits.push(self.ch(j).unwrap());
                    j += 1;
                }
                if (1..=6).contains(&digits.len()) && self.is(j, '}') {
                    let value = u32::from_str_radix(&digits, 16).unwrap();
                    if let Some(scalar) = char::from_u32(value) {
                        self.i += j as usize + 1;
                        return Ok(Node::Lit(scalar));
                    }
                    return self.bad("scalar escape", format!("U+{value:04X} is not a Unicode scalar value"));
                }
            }
            return self.bad("scalar escape", "\\u takes one to six hexadecimal digits in braces, as \\u{1F600}");
        }
        if let Some(ranges) = shorthand(c) {
            self.i += 2;
            return Ok(Node::Class(ranges, false));
        }
        if matches!(c, 'A' | 'z' | 'b' | 'B') {
            if in_class {
                return self.bad("anchor in a class", format!("\\{c} is an anchor, which a class cannot hold"));
            }
            self.i += 2;
            return Ok(Node::Assert(match c {
                'A' => Anchor::Start,
                'z' => Anchor::End,
                'b' => Anchor::Word,
                _ => Anchor::NotWord,
            }));
        }
        if c.is_ascii_digit() {
            return self.bad("backreference", format!("a backreference (`\\{c}`) is not supported: Fortis patterns match in linear time; match the parts and compare them in code"));
        }
        if c == 'k' {
            return self.bad("backreference", "a backreference (`\\k<…>`) is not supported: Fortis patterns match in linear time; match the parts and compare them in code");
        }
        if c == 'p' || c == 'P' {
            return self.bad("Unicode property", format!("a Unicode property (`\\{c}{{…}}`) is not supported; write the class's ranges"));
        }
        if c == 'Z' {
            return self.bad("escape", "\\Z is not an escape of Fortis patterns; write \\z or $ for the end of the text");
        }
        self.bad("escape", format!("\\{c} is not an escape of Fortis patterns"))
    }

    fn bracket(&mut self) -> Parsed<Node> {
        let open_at = self.i;
        self.i += 1;
        let mut negated = false;
        if self.is(0, '^') {
            negated = true;
            self.i += 1;
        }
        let first = self.i;
        let mut ranges = vec![];
        loop {
            let c = match self.at(0) {
                None => return self.bad_at("unclosed class", "a `[` with no `]` to close it", open_at),
                Some(Item::Hole(_)) => return self.hole_bad("class", "a hole cannot stand in a class; to match one of several texts, write an alternation of holes", self.i),
                Some(Item::Char(c)) => c,
            };
            if c == ']' {
                if self.i == first {
                    return self.bad("empty class", "a class needs at least one scalar; write \\] for the character");
                }
                self.i += 1;
                break;
            }
            let item_at = self.i;
            if c == '\n' || c == '\r' {
                return self.bad("line end", "a pattern cannot hold a line end; write \\n");
            }
            if c == '[' {
                return self.bad("unescaped bracket", "a `[` in a class is written \\[");
            }
            if c == '-' && self.i != first && !self.is(1, ']') {
                return self.bad("misplaced hyphen", "a `-` in a class is first, last, or between the two ends of a range");
            }
            let lo = self.class_atom()?;
            if self.is(0, '-') && !self.is(1, ']') && self.at(1).is_some() {
                let Some(lo) = lo else {
                    return self.bad_at("range of a class", "a range's ends are single scalars", item_at);
                };
                self.i += 1;
                if matches!(self.at(0), Some(Item::Hole(_))) {
                    return self.hole_bad("class", "a hole cannot stand in a class; to match one of several texts, write an alternation of holes", self.i);
                }
                let hi_at = self.i;
                if self.is(0, '[') {
                    return self.bad("unescaped bracket", "a `[` in a class is written \\[");
                }
                let Some(hi) = self.class_atom()? else {
                    return self.bad_at("range of a class", "a range's ends are single scalars", hi_at);
                };
                if (hi as u32) < (lo as u32) {
                    return self.bad_at(
                        "range out of order",
                        format!("the range's ends are out of order: U+{:04X} is after U+{:04X}", lo as u32, hi as u32),
                        item_at,
                    );
                }
                ranges.push((lo as u32, hi as u32));
            } else if let Some(lo) = lo {
                ranges.push((lo as u32, lo as u32));
            } else {
                ranges.extend(self.last_class.iter().copied());
            }
        }
        Ok(Node::Class(merged(ranges), negated))
    }

    /// A class member at the cursor: its scalar, or None for a shorthand class (then in `last_class`).
    fn class_atom(&mut self) -> Parsed<Option<char>> {
        let c = self.ch(0);
        if matches!(c, Some('\n' | '\r')) {
            return self.bad("line end", "a pattern cannot hold a line end; write \\n");
        }
        if c == Some('\\') {
            return match self.escape(true)? {
                Node::Class(ranges, _) => {
                    self.last_class = ranges;
                    Ok(None)
                }
                Node::Lit(c) => Ok(Some(c)),
                _ => unreachable!("an escape in a class is a scalar or a class"),
            };
        }
        self.i += 1;
        Ok(c)
    }
}

/// The item offset of the first hole under a node.
fn first_hole(node: &Node) -> Option<usize> {
    match node {
        Node::Hole(_, at) => Some(*at),
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().find_map(first_hole),
        Node::Group(_, inner) | Node::Rep(inner, ..) => first_hole(inner),
        _ => None,
    }
}

fn size_of(node: &Node) -> u64 {
    match node {
        Node::Lit(_) | Node::Hole(..) | Node::Any | Node::Class(..) | Node::Assert(_) => 1,
        Node::Group(_, inner) => size_of(inner).saturating_add(2),
        Node::Cat(nodes) => nodes.iter().fold(0u64, |a, n| a.saturating_add(size_of(n))),
        Node::Alt(nodes) => nodes.iter().fold(nodes.len() as u64, |a, n| a.saturating_add(size_of(n))),
        Node::Rep(inner, low, high, _) => size_of(inner).saturating_mul(high.unwrap_or(low + 1)).saturating_add(1),
    }
}

/// (least, most) scalars when every text the node matches is ASCII digits (most None: unbounded), else None.
fn digits_of(node: &Node) -> Option<(u64, Option<u64>)> {
    match node {
        Node::Lit(c) => c.is_ascii_digit().then_some((1, Some(1))),
        Node::Class(ranges, negated) => {
            (!negated && !ranges.is_empty() && ranges.iter().all(|(a, b)| 0x30 <= *a && *b <= 0x39)).then_some((1, Some(1)))
        }
        Node::Assert(_) => Some((0, Some(0))),
        Node::Hole(..) | Node::Any => None,
        Node::Group(_, inner) => digits_of(inner),
        Node::Cat(nodes) | Node::Alt(nodes) => {
            let parts: Option<Vec<_>> = nodes.iter().map(digits_of).collect();
            let parts = parts?;
            let unbounded = parts.iter().any(|p| p.1.is_none());
            if matches!(node, Node::Cat(_)) {
                let least = parts.iter().fold(0u64, |a, p| a.saturating_add(p.0));
                Some((least, if unbounded { None } else { Some(parts.iter().fold(0u64, |a, p| a.saturating_add(p.1.unwrap()))) }))
            } else {
                let least = parts.iter().map(|p| p.0).min().unwrap_or(0);
                Some((least, if unbounded { None } else { parts.iter().map(|p| p.1.unwrap()).max() }))
            }
        }
        Node::Rep(inner, low, high, _) => {
            let (least, most) = digits_of(inner)?;
            let mut top = match (most, high) {
                (Some(m), Some(h)) => Some(m.saturating_mul(*h)),
                _ => None,
            };
            if most == Some(0) {
                top = Some(0);
            }
            Some((least.saturating_mul(*low), top))
        }
    }
}

fn walk_groups(node: &Node, optional: bool, out: &mut Vec<Group>) {
    match node {
        Node::Group(name, inner) => {
            if let Some(name) = name {
                let digits = digits_of(inner).and_then(|(least, most)| most.filter(|m| least >= 1 && *m <= MAX_DIGITS));
                out.push(Group { name: name.clone(), optional, digits, at: 0 });
            }
            walk_groups(inner, optional, out);
        }
        Node::Cat(nodes) => nodes.iter().for_each(|n| walk_groups(n, optional, out)),
        Node::Alt(nodes) => nodes.iter().for_each(|n| walk_groups(n, true, out)),
        Node::Rep(inner, low, ..) => walk_groups(inner, optional || *low == 0, out),
        _ => {}
    }
}

fn parse(items: &[Item]) -> Parsed<(Node, String, Vec<(String, usize)>)> {
    let mut p = Parser { items, i: 0, flags: String::new(), groups: vec![], last_class: vec![] };
    p.start_flags()?;
    let tree = p.alternation(true)?;
    Ok((tree, p.flags, p.groups))
}

/// The binding's check (LR 16.2): parse, then the groups' names, then the size.
pub fn check(items: &[Item], keywords: &[&str]) -> Result<Analysis, PatternError> {
    let (tree, flags, groups) = parse(items)?;
    let mut seen = HashSet::new();
    for (name, at) in &groups {
        let first = name.chars().next();
        let form = first.is_some_and(|c| c == '_' || c.is_ascii_lowercase()) && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric());
        if !form {
            return refuse("E-EMB-002", Some(*at), "group name", format!("a group's name is a lowercase identifier, as `year`; `{name}` is not"));
        }
        if keywords.contains(&name.as_str()) {
            return refuse("E-EMB-002", Some(*at), "group name", format!("`{name}` is a keyword, so it cannot name a group's field"));
        }
        if !seen.insert(name.clone()) {
            return refuse("E-EMB-002", Some(*at), "repeated group name", format!("two groups are named `{name}`"));
        }
    }
    let size = size_of(&tree);
    if size > STEP_LIMIT {
        return refuse(
            "E-EMB-002",
            None,
            "pattern too large",
            "the pattern's compiled size is over the limit of 10,000 steps; split it, or check part of the text in code".into(),
        );
    }
    let mut found = vec![];
    walk_groups(&tree, false, &mut found);
    for g in &mut found {
        g.at = groups.iter().find(|(n, _)| *n == g.name).map_or(0, |(_, at)| *at);
    }
    Ok(Analysis { flags, groups: found, size })
}

/// The items of a block's text: one per scalar.
pub fn items_of(text: &str) -> Vec<Item> {
    text.chars().map(Item::Char).collect()
}

// ---------------------------------------------------------------- run time: compile

/// The items of a run-time pattern: `\h` is the next hole, any other escape stays a pair.
fn runtime_items(pattern: &str) -> (Vec<Item>, usize) {
    let chars: Vec<char> = pattern.chars().collect();
    let (mut items, mut k, mut i) = (vec![], 0, 0);
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == HOLE_ESCAPE {
                items.push(Item::Hole(k));
                k += 1;
            } else {
                items.push(Item::Char('\\'));
                items.push(Item::Char(chars[i + 1]));
            }
            i += 2;
            continue;
        }
        items.push(Item::Char(chars[i]));
        i += 1;
    }
    (items, k)
}

#[derive(Clone, Debug)]
enum Inst {
    Char(char),
    Chars(char, char),
    Class(Vec<(u32, u32)>, bool, bool),
    Any(bool),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Mark(usize),
    Assert(Anchor),
    Check(usize, usize),
    Match,
}

/// A compiled pattern. `enclosing[pc]`: the registers of the iterations instruction pc is inside. Two threads at one
/// instruction and position are interchangeable when each of those iterations has, or has not, matched something in
/// both; the earlier keeps its place (a backtracking matcher would try it first) and the later is dropped.
#[derive(Debug)]
pub struct Program {
    code: Vec<Inst>,
    slots: usize,
    registers: usize,
    enclosing: Vec<Vec<usize>>,
    /// The named groups, in order: group k's slots are 2k + 2 and 2k + 3.
    pub names: Vec<String>,
}

fn fold(c: char) -> Option<char> {
    if c.is_ascii_lowercase() {
        Some(c.to_ascii_uppercase())
    } else if c.is_ascii_uppercase() {
        Some(c.to_ascii_lowercase())
    } else {
        None
    }
}

fn nullable(node: &Node) -> bool {
    match node {
        Node::Lit(_) | Node::Any | Node::Class(..) => false,
        Node::Hole(..) | Node::Assert(_) => true,
        Node::Group(_, inner) => nullable(inner),
        Node::Cat(nodes) => nodes.iter().all(nullable),
        Node::Alt(nodes) => nodes.iter().any(nullable),
        Node::Rep(inner, low, ..) => *low == 0 || nullable(inner),
    }
}

struct Compiler<'h> {
    code: Vec<Inst>,
    fold: bool,
    dotall: bool,
    holes: &'h [String],
    names: Vec<String>,
    registers: usize,
    active: Vec<usize>,
    enclosing: Vec<Vec<usize>>,
}

impl<'h> Compiler<'h> {
    fn emit(&mut self, inst: Inst) -> usize {
        self.code.push(inst);
        self.enclosing.push(self.active.clone());
        self.code.len() - 1
    }
    fn char(&mut self, c: char) {
        match fold(c).filter(|_| self.fold) {
            Some(other) => self.emit(Inst::Chars(c, other)),
            None => self.emit(Inst::Char(c)),
        };
    }
    fn node(&mut self, node: &Node) {
        match node {
            Node::Lit(c) => self.char(*c),
            Node::Hole(k, _) => {
                let text = self.holes[*k].clone();
                text.chars().for_each(|c| self.char(c));
            }
            Node::Any => {
                self.emit(Inst::Any(self.dotall));
            }
            Node::Class(ranges, negated) => {
                self.emit(Inst::Class(ranges.clone(), *negated, self.fold));
            }
            Node::Assert(kind) => {
                self.emit(Inst::Assert(*kind));
            }
            Node::Group(None, inner) => self.node(inner),
            Node::Group(Some(name), inner) => {
                let k = self.names.iter().position(|n| n == name).unwrap() + 1;
                self.emit(Inst::Save(2 * k));
                self.node(inner);
                self.emit(Inst::Save(2 * k + 1));
            }
            Node::Cat(nodes) => nodes.iter().for_each(|n| self.node(n)),
            Node::Alt(branches) => {
                let mut jumps = vec![];
                for branch in &branches[..branches.len() - 1] {
                    let split = self.emit(Inst::Split(0, 0));
                    let first = self.code.len();
                    self.node(branch);
                    jumps.push(self.emit(Inst::Jmp(0)));
                    self.code[split] = Inst::Split(first, self.code.len());
                }
                self.node(branches.last().unwrap());
                let end = self.code.len();
                for j in jumps {
                    self.code[j] = Inst::Jmp(end);
                }
            }
            Node::Rep(child, low, high, greedy) => self.repeat(child, *low, *high, *greedy),
        }
    }
    fn repeat(&mut self, child: &Node, low: u64, high: Option<u64>, greedy: bool) {
        for _ in 0..low {
            self.node(child);
        }
        let register = nullable(child).then(|| {
            self.registers += 1;
            self.registers - 1
        });
        let mut checks = vec![];
        let split_to = |body: usize, out: usize| if greedy { Inst::Split(body, out) } else { Inst::Split(out, body) };
        let out = match high {
            None => {
                let head = self.emit(Inst::Split(0, 0));
                let body = self.code.len();
                self.iteration(child, register, &mut checks);
                self.emit(Inst::Jmp(head));
                let out = self.code.len();
                self.code[head] = split_to(body, out);
                out
            }
            Some(high) => {
                let mut splits = vec![];
                for _ in low..high {
                    let split = self.emit(Inst::Split(0, 0));
                    splits.push((split, self.code.len()));
                    self.iteration(child, register, &mut checks);
                }
                let out = self.code.len();
                for (split, body) in splits {
                    self.code[split] = split_to(body, out);
                }
                out
            }
        };
        for pc in checks {
            if let Inst::Check(r, _) = self.code[pc] {
                self.code[pc] = Inst::Check(r, out);
            }
        }
    }
    /// One iteration beyond the minimum. When the child can match nothing, its start is marked and a check after it
    /// ends the repetition if it did (the check's exit is patched by the caller).
    fn iteration(&mut self, child: &Node, register: Option<usize>, checks: &mut Vec<usize>) {
        if let Some(r) = register {
            self.active.push(r);
            self.emit(Inst::Mark(r));
        }
        self.node(child);
        if let Some(r) = register {
            checks.push(self.emit(Inst::Check(r, 0)));
            self.active.pop();
        }
    }
}

/// The program of a checked pattern and its holes' texts. A pattern the checker refused never reaches here; one that
/// does is a toolchain defect, reported as an error.
pub fn compile(pattern: &str, holes: &[String]) -> Result<Program, String> {
    let (items, slots) = runtime_items(pattern);
    if slots != holes.len() {
        return Err(format!("the pattern has {slots} hole slots but {} holes were given", holes.len()));
    }
    let (tree, flags, groups) = parse(&items).map_err(|e| format!("a checked pattern was refused at run time: {}", e.message))?;
    let mut c = Compiler {
        code: vec![],
        fold: flags.contains('i'),
        dotall: flags.contains('s'),
        holes,
        names: groups.into_iter().map(|(n, _)| n).collect(),
        registers: 0,
        active: vec![],
        enclosing: vec![],
    };
    c.emit(Inst::Save(0));
    c.node(&tree);
    c.emit(Inst::Save(1));
    c.emit(Inst::Match);
    Ok(Program { slots: 2 * (c.names.len() + 1), registers: c.registers, code: c.code, enclosing: c.enclosing, names: c.names })
}

type Cache = HashMap<(String, Vec<String>), Arc<Program>>;
const CACHE_LIMIT: usize = 512;

/// The compiled program, cached per process: a block without holes compiles once (16.2). A pattern that does not
/// compile is the runtime-invariant defect of LR 10.8.
pub fn program(pattern: &str, holes: &[String]) -> Arc<Program> {
    try_program(pattern, holes).unwrap_or_else(|e| panic!("defect: {e}"))
}

/// The compiled program, cached per process, or why a pattern the checker should have refused does not compile.
pub fn try_program(pattern: &str, holes: &[String]) -> Result<Arc<Program>, String> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (pattern.to_string(), holes.to_vec());
    if let Some(found) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(found.clone());
    }
    let made = Arc::new(compile(pattern, holes)?);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(key, made.clone());
    Ok(made)
}

/// The number a digit group spells (at most 18 ASCII digits, as the checker proved), or None when it took no part or
/// holds other text.
pub fn digits(text: &str, at: &[i64], k: i64) -> Option<i64> {
    let g = group(text, at, k)?;
    (!g.is_empty() && g.len() <= 18 && g.bytes().all(|b| b.is_ascii_digit())).then(|| g.parse().ok()).flatten()
}

/// The text of group k (0: the whole match) of a match's slots, or None when it took no part or the slots hold no
/// such group.
pub fn group(text: &str, at: &[i64], k: i64) -> Option<String> {
    let k = usize::try_from(k).ok()?;
    let (s, e) = (*at.get(2 * k)?, *at.get(2 * k + 1)?);
    (s >= 0 && e >= s).then(|| text.chars().skip(s as usize).take((e - s) as usize).collect())
}

// ---------------------------------------------------------------- run time: the Pike VM

fn is_word(text: &[char], i: isize) -> bool {
    i >= 0 && (i as usize) < text.len() && {
        let c = text[i as usize];
        c == '_' || c.is_ascii_alphanumeric()
    }
}

fn holds(kind: Anchor, text: &[char], pos: usize) -> bool {
    match kind {
        Anchor::Start => pos == 0,
        Anchor::End => pos == text.len(),
        Anchor::Bol => pos == 0 || text[pos - 1] == '\n',
        Anchor::Eol => pos == text.len() || text[pos] == '\n',
        Anchor::Word | Anchor::NotWord => {
            let boundary = is_word(text, pos as isize - 1) != is_word(text, pos as isize);
            boundary == (kind == Anchor::Word)
        }
    }
}

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let o = c as u32;
    let k = ranges.partition_point(|(a, _)| *a <= o);
    k > 0 && o <= ranges[k - 1].1
}

fn in_class(ranges: &[(u32, u32)], negated: bool, fold_case: bool, c: char) -> bool {
    let mut hit = in_ranges(ranges, c);
    if !hit && fold_case {
        hit = fold(c).is_some_and(|other| in_ranges(ranges, other));
    }
    hit != negated
}

struct Threads {
    list: Vec<(usize, Vec<i64>)>,
    plain: Vec<bool>,
    keyed: HashSet<(usize, Vec<bool>)>,
}

impl Threads {
    fn new(size: usize) -> Threads {
        Threads { list: vec![], plain: vec![false; size], keyed: HashSet::new() }
    }
}

/// The slots of the first match at or after `start` (whole: anchored at `start` and the text's end), each a scalar
/// offset or -1 for a group that took no part, or None when there is no match.
pub fn search(prog: &Program, text: &[char], start: usize, whole: bool) -> Option<Vec<i64>> {
    let n = text.len();
    let base = vec![-1i64; prog.slots + prog.registers];
    let nslots = prog.slots;
    let add = |threads: &mut Threads, pc: usize, pos: usize, slots: Vec<i64>| {
        let mut stack = vec![(pc, slots)];
        while let Some((pc, mut slots)) = stack.pop() {
            let inside = &prog.enclosing[pc];
            let fresh = if inside.is_empty() {
                !std::mem::replace(&mut threads.plain[pc], true)
            } else {
                threads.keyed.insert((pc, inside.iter().map(|r| slots[nslots + r] == pos as i64).collect()))
            };
            if !fresh {
                continue;
            }
            match &prog.code[pc] {
                Inst::Jmp(to) => stack.push((*to, slots)),
                Inst::Split(a, b) => {
                    stack.push((*b, slots.clone()));
                    stack.push((*a, slots));
                }
                Inst::Save(k) => {
                    slots[*k] = pos as i64;
                    stack.push((pc + 1, slots));
                }
                Inst::Mark(r) => {
                    slots[nslots + r] = pos as i64;
                    stack.push((pc + 1, slots));
                }
                Inst::Assert(kind) => {
                    if holds(*kind, text, pos) {
                        stack.push((pc + 1, slots));
                    }
                }
                // an iteration that matched nothing ends the repetition
                Inst::Check(r, exit) => stack.push((if slots[nslots + r] == pos as i64 { *exit } else { pc + 1 }, slots)),
                _ => threads.list.push((pc, slots)),
            }
        }
    };
    let mut matched: Option<Vec<i64>> = None;
    let mut current = Threads::new(prog.code.len());
    let mut pos = start;
    loop {
        if matched.is_none() && (!whole || pos == start) {
            add(&mut current, 0, pos, base.clone());
        }
        if current.list.is_empty() && (matched.is_some() || whole) {
            break; // no thread is left, and none will start
        }
        let mut next = Threads::new(prog.code.len());
        let c = text.get(pos).copied();
        for (pc, slots) in std::mem::take(&mut current.list) {
            let ok = match (&prog.code[pc], c) {
                (Inst::Match, _) => {
                    if whole && pos != n {
                        continue;
                    }
                    matched = Some(slots);
                    break; // lower-priority threads are cut
                }
                (_, None) => false,
                (Inst::Char(a), Some(c)) => c == *a,
                (Inst::Chars(a, b), Some(c)) => c == *a || c == *b,
                (Inst::Any(all), Some(c)) => *all || c != '\n',
                (Inst::Class(ranges, negated, fold_case), Some(c)) => in_class(ranges, *negated, *fold_case, c),
                _ => false,
            };
            if ok {
                add(&mut next, pc + 1, pos + 1, slots);
            }
        }
        if pos >= n {
            break;
        }
        current = next;
        pos += 1;
    }
    matched.map(|mut m| {
        m.truncate(nslots);
        m
    })
}

/// The matches left to right, none overlapping; an empty match where the previous match ended is skipped.
pub fn find_all(prog: &Program, text: &[char]) -> Vec<Vec<i64>> {
    let (mut out, mut pos, mut last) = (vec![], 0usize, -1i64);
    while pos <= text.len() {
        let Some(m) = search(prog, text, pos, false) else { break };
        let (s, e) = (m[0], m[1]);
        if s == e && e == last {
            pos = s as usize + 1;
            continue;
        }
        last = e;
        pos = if e > s { e as usize } else { e as usize + 1 };
        out.push(m);
    }
    out
}

fn piece(text: &[char], from: i64, to: i64) -> String {
    text[from as usize..to as usize].iter().collect()
}

/// The text between the matches of find_all, left to right, empty pieces kept.
pub fn split(prog: &Program, text: &[char]) -> Vec<String> {
    let (mut pieces, mut prev) = (vec![], 0i64);
    for m in find_all(prog, text) {
        pieces.push(piece(text, prev, m[0]));
        prev = m[1];
    }
    pieces.push(piece(text, prev, text.len() as i64));
    pieces
}

/// A copy of the text with each match of find_all replaced by `new`, literally.
pub fn replace(prog: &Program, text: &[char], new: &str) -> String {
    let (mut out, mut prev) = (String::new(), 0i64);
    for m in find_all(prog, text) {
        out.push_str(&piece(text, prev, m[0]));
        out.push_str(new);
        prev = m[1];
    }
    out.push_str(&piece(text, prev, text.len() as i64));
    out
}
