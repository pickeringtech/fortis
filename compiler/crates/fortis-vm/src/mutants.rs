//! Mutation testing: `fortisc test --mutants TARGET` (R29; X-852, X-853, X-854). The mutants, their order, their
//! records and their report, as interpreter/mutants.py gives them for `fortis test --mutants`: both read the one
//! operator table, reference/mutants.json. fortisc's command runs them (fortisc/src/mutants.rs).
use fortis_diag::Json;
use fortis_syntax::lexer::{Kind, Token};
use fortis_syntax::tree::{Child, Node};
use std::sync::OnceLock;

fn table() -> &'static Json {
    static TABLE: OnceLock<Json> = OnceLock::new();
    TABLE.get_or_init(|| Json::parse(include_str!("../../../../reference/mutants.json")).unwrap())
}
fn listed(key: &str, name: &str) -> bool {
    table().get(key).and_then(Json::as_arr).unwrap().iter().any(|x| x.as_str() == Some(name))
}
fn order(op: &str) -> usize {
    table().get("operator_order").and_then(Json::as_arr).unwrap().iter().position(|x| x.as_str() == Some(op)).unwrap()
}

/// How a mutant changes the source: one token written as another, or one statement removed (its line breaks kept).
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Replace { line: usize, col: usize, old: String, new: String },
    Remove { line: usize, col: usize, end_line: usize, end_col: usize, end_text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mutant {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub operator: String,
    pub original: String,
    pub mutated: String,
    pub hint: Option<String>,
    pub edit: Edit,
}

impl Mutant {
    pub fn id(&self) -> String {
        format!("{}:{}:{}:{}", self.file, self.line, self.column, self.operator)
    }
}

#[derive(Clone, Copy)]
enum C<'a> {
    T(&'a Token),
    N(&'a Node),
}

fn kids<'a>(n: &'a Node, toks: &'a [Token]) -> Vec<C<'a>> {
    n.children.iter().map(|c| match c { Child::Tok(i) => C::T(&toks[*i]), Child::Node(m) => C::N(m) }).collect()
}
fn name(c: C<'_>) -> Option<&'static str> {
    match c { C::N(n) => Some(n.name()), C::T(_) => None }
}
fn is_tok(c: C<'_>, text: &str) -> bool {
    matches!(c, C::T(t) if t.text == text)
}
fn layout(t: &Token) -> bool {
    matches!(t.kind, Kind::Newline | Kind::Nl | Kind::Eof)
}
fn tokens<'a>(c: C<'a>, toks: &'a [Token]) -> Vec<&'a Token> {
    let mut out = Vec::new();
    fn go<'a>(c: C<'a>, toks: &'a [Token], out: &mut Vec<&'a Token>) {
        match c {
            C::T(t) => { if !layout(t) { out.push(t) } }
            C::N(n) => { for k in kids(n, toks) { go(k, toks, out) } }
        }
    }
    go(c, toks, &mut out);
    out
}

/// Tokens as one line of text: one space where the source had a gap, `replace` written as `new`.
pub fn render(ts: &[&Token], replace: Option<&Token>, new: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<&Token> = None;
    for t in ts {
        if let Some(p) = prev {
            if !(t.line == p.line && t.col == p.col + p.text.chars().count() && !p.text.contains('\n')) {
                out.push(' ');
            }
        }
        out.push_str(if replace.is_some_and(|r| std::ptr::eq(r, *t)) { new } else { &t.text });
        prev = Some(t);
    }
    out.trim_matches(' ').to_string()
}

/// The value of an INT token (decimal, 0x, 0o, 0b, with `_` separators); None beyond u128.
pub fn integer(text: &str) -> Option<u128> {
    let digits: String = text.chars().filter(|c| *c != '_').collect();
    let base = if digits.starts_with('0') && digits.len() > 1 {
        match digits[1..2].to_ascii_lowercase().as_str() { "x" => 16, "o" => 8, "b" => 2, _ => 10 }
    } else {
        10
    };
    u128::from_str_radix(if base == 10 { &digits } else { &digits[2..] }, base).ok()
}

fn strip(mut c: C<'_>) -> C<'_> {
    while let C::N(n) = c {
        match n.children.as_slice() {
            [Child::Node(m)] => c = C::N(m),
            _ => break,
        }
    }
    c
}
fn call_postfix(c: C<'_>, toks: &[Token]) -> bool {
    match c {
        C::N(p) if p.name() == "postfix" => {
            let ks = kids(p, toks);
            !ks.is_empty() && (name(ks[0]) == Some("methodCall") || is_tok(ks[0], "("))
        }
        _ => false,
    }
}
/// A call whose result the statement discards: `f(x)`, `a.m(x)`, `T.of(x)`, `await f(x)`, `editable a.m(x)`.
fn is_call(c: C<'_>, toks: &[Token]) -> bool {
    let C::N(n) = strip(c) else { return false };
    let ks = kids(n, toks);
    if ks.is_empty() {
        return false;
    }
    match n.name() {
        "unaryExpr" if is_tok(ks[0], "await") => is_call(ks[1], toks),
        "postfixExpr" => call_postfix(*ks.last().unwrap(), toks),
        "primaryExpr" => name(ks[0]) == Some("typeRef") && ks.iter().any(|k| is_tok(*k, "(")),
        "markerExpr" => {
            let last = *ks.last().unwrap();
            name(last) == Some("methodCall") || is_tok(last, ")") || call_postfix(last, toks)
        }
        _ => false,
    }
}

fn int_literal(c: C<'_>, toks: &[Token]) -> Option<String> {
    let C::N(n) = strip(c) else { return None };
    if n.name() != "literal" {
        return None;
    }
    match kids(n, toks)[0] {
        C::T(t) if t.kind == Kind::Int => integer(&t.text).map(|v| v.to_string()),
        _ => None,
    }
}
fn int_operand(c: C<'_>, toks: &[Token]) -> Option<String> {
    if let Some(v) = int_literal(c, toks) {
        return Some(v);
    }
    let C::N(n) = strip(c) else { return None };
    let ks = kids(n, toks);
    if n.name() == "unaryExpr" && is_tok(ks[0], "-") {
        return int_literal(ks[1], toks).map(|v| format!("-{v}"));
    }
    None
}
fn place(c: C<'_>, toks: &[Token]) -> bool {
    let ts = tokens(c, toks);
    !ts.is_empty() && ts[0].text != "." && ts.iter().all(|t| t.kind == Kind::Lower || t.text == "self" || t.text == ".")
}

/// Where a boundary mutant differs from the program: the operands equal. A name against an integer names the case.
fn boundary_hint(n: &Node, toks: &[Token]) -> String {
    let ks = kids(n, toks);
    let (left, right) = (ks[0], ks[2]);
    let text = |c| render(&tokens(c, toks), None, "");
    if let (Some(v), true) = (int_operand(right, toks), place(left, toks)) {
        return format!("no test fails; add a case with {} {v}", text(left));
    }
    if let (Some(v), true) = (int_operand(left, toks), place(right, toks)) {
        return format!("no test fails; add a case with {} {v}", text(right));
    }
    format!("no test fails; add a case where {} == {}", text(left), text(right))
}

fn at(n: &Node, parent: Option<&Node>, toks: &[Token], file: &str, out: &mut Vec<Mutant>) {
    let ks = kids(n, toks);
    let mutant = |op: &str, t: &Token, original: String, mutated: String, edit: Edit, hint: Option<String>| Mutant {
        file: file.into(),
        line: t.line,
        column: t.col,
        operator: op.into(),
        original,
        mutated,
        hint,
        edit,
    };
    for op in table().get("operators").and_then(Json::as_arr).unwrap() {
        let s = |k: &str| op.get(k).and_then(Json::as_str);
        if s("rule") != Some(n.name()) || s("parent").is_some_and(|p| parent.map(|q| q.name()) != Some(p)) {
            continue;
        }
        let opname = s("name").unwrap();
        if opname == "statement-removal" {
            let removable = match ks[0] {
                C::N(e) if e.name() == "exprStmt" => is_call(kids(e, toks)[0], toks),
                first => is_tok(first, "report") || (is_tok(first, "discard") && is_call(ks[1], toks)),
            };
            let ts = tokens(C::N(n), toks);
            if removable && !ts.is_empty() {
                let (first, last) = (ts[0], ts[ts.len() - 1]);
                let edit = Edit::Remove { line: first.line, col: first.col, end_line: last.line, end_col: last.col, end_text: last.text.clone() };
                out.push(mutant(opname, first, render(&ts, None, ""), String::new(), edit, None));
            }
            continue;
        }
        if s("kind") == Some("INT") {
            if let C::T(t) = ks[0] {
                if t.kind == Kind::Int {
                    if let Some(v) = integer(&t.text).filter(|v| *v < u128::MAX) {
                        let new = (v + 1).to_string();
                        let edit = Edit::Replace { line: t.line, col: t.col, old: t.text.clone(), new: new.clone() };
                        out.push(mutant(opname, t, t.text.clone(), new, edit, None));
                    }
                }
            }
            continue;
        }
        let ts = tokens(C::N(n), toks);
        let replacements = op.get("tokens").unwrap();
        for (i, k) in ks.iter().enumerate() {
            let C::T(t) = *k else { continue };
            let Some(new) = replacements.get(&t.text).and_then(Json::as_str) else { continue };
            if t.kind == Kind::Str || (opname == "negation" && i != 0) {
                continue;
            }
            let hint = (op.get("hint").and_then(Json::as_str) == Some("boundary")).then(|| boundary_hint(n, toks));
            let edit = Edit::Replace { line: t.line, col: t.col, old: t.text.clone(), new: new.into() };
            out.push(mutant(opname, t, render(&ts, None, ""), render(&ts, Some(t), new), edit, hint));
        }
    }
}

/// Every mutant of one module's program code, in order (line, column, operator).
pub fn enumerate_source(src: &str, file: &str) -> Result<Vec<Mutant>, String> {
    let parsed = fortis_syntax::parse_module(src).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    fn visit(n: &Node, parent: Option<&Node>, active: bool, toks: &[Token], file: &str, out: &mut Vec<Mutant>) {
        if listed("excluded", n.name()) {
            return;
        }
        let active = active || listed("roots", n.name());
        if active {
            at(n, parent, toks, file, out);
        }
        for c in &n.children {
            if let Child::Node(m) = c {
                visit(m, Some(n), active, toks, file, out);
            }
        }
    }
    visit(&parsed.root, None, false, &parsed.toks, file, &mut out);
    out.sort_by_key(|m| (m.line, m.column, order(&m.operator)));
    Ok(out)
}

/// The mutant's source: one token replaced, or one statement removed with its line breaks kept.
pub fn apply(src: &str, m: &Mutant) -> Result<String, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut starts = vec![0usize];
    for (i, c) in chars.iter().enumerate() {
        if *c == '\n' {
            starts.push(i + 1);
        }
    }
    let offset = |line: usize, col: usize| starts.get(line - 1).map(|s| s + col - 1).ok_or_else(|| format!("{}: no line {line}", m.file));
    let text = |a: usize, b: usize| chars[a.min(chars.len())..b.min(chars.len())].iter().collect::<String>();
    match &m.edit {
        Edit::Remove { line, col, end_line, end_col, end_text } => {
            let a = offset(*line, *col)?;
            let b = offset(*end_line, *end_col)? + end_text.chars().count();
            Ok(format!("{}{}{}", text(0, a), text(a, b).chars().filter(|c| *c == '\n').collect::<String>(), text(b, chars.len())))
        }
        Edit::Replace { line, col, old, new } => {
            let a = offset(*line, *col)?;
            let b = a + old.chars().count();
            if text(a, b) != *old {
                return Err(format!("{}:{line}:{col}: the source does not hold {old:?} there", m.file));
            }
            Ok(format!("{}{new}{}", text(0, a), text(b, chars.len())))
        }
    }
}

/// At most `limit` mutants, spread evenly over the list (X-853).
pub fn limited<T: Clone>(items: Vec<T>, limit: Option<usize>) -> Vec<T> {
    match limit {
        Some(n) if items.len() > n => (0..n).map(|i| items[i * items.len() / n].clone()).collect(),
        _ => items,
    }
}

/// A mutant run's verdict from its exit status (None: it ran out of time) and its standard output.
pub fn classify(code: Option<i32>, stdout: &str) -> &'static str {
    let Some(code) = code else { return "timeout" };
    for line in stdout.lines().filter(|l| l.starts_with('{')) {
        if let Ok(r) = Json::parse(line) {
            if r.get("severity").and_then(Json::as_str) == Some("error") && r.get("code").and_then(Json::as_str).is_some_and(|c| !c.is_empty()) {
                return "stillborn";
            }
        }
    }
    if code == 0 { "survived" } else { "killed" }
}

pub const STATUSES: [&str; 5] = ["killed", "survived", "no-coverage", "timeout", "stillborn"];

pub fn counts(statuses: &[&str]) -> [u64; 5] {
    let mut c = [0u64; 5];
    for s in statuses {
        c[STATUSES.iter().position(|x| x == s).unwrap()] += 1;
    }
    c
}

/// (detected, killable): timeouts count as detected; stillborn mutants are not killable (X-854).
pub fn score(c: &[u64; 5]) -> (u64, u64) {
    (c[0] + c[3], c.iter().sum::<u64>() - c[4])
}

/// The score to one decimal place, rounded half up; no killable mutant is 100.0.
pub fn percent(detected: u64, killable: u64) -> String {
    if killable == 0 {
        return "100.0".into();
    }
    let tenths = (detected as u128 * 2000 + killable as u128) / (2 * killable as u128);
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// `--mutants-min N`: 0 to 100 with at most 18 decimal places, as (numerator, denominator).
pub fn parse_min(value: &str) -> Result<(u128, u128), String> {
    let (whole, frac) = value.split_once('.').unwrap_or((value, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(frac) || frac.len() > 18 || whole.len() > 20 {
        return Err("invalid --mutants-min: use 0 to 100 with at most 18 decimal places".into());
    }
    let den = 10u128.pow(frac.len() as u32);
    let num = format!("{whole}{frac}").parse::<u128>().map_err(|_| "invalid --mutants-min: use 0 to 100".to_string())?;
    if num > 100 * den {
        return Err("invalid --mutants-min: use 0 to 100".into());
    }
    Ok((num, den))
}

pub fn below(minimum: Option<(u128, u128)>, detected: u64, killable: u64) -> bool {
    minimum.is_some_and(|(num, den)| killable != 0 && detected as u128 * 100 * den < num * killable as u128)
}

pub fn record(m: &Mutant, status: &str) -> Json {
    let hint = match (&m.hint, status) {
        (Some(h), "survived") => Json::str(h.clone()),
        _ => Json::Null,
    };
    Json::obj([
        ("kind", Json::str("mutant")),
        ("id", Json::str(m.id())),
        ("file", Json::str(m.file.clone())),
        ("line", Json::Int(m.line as i64)),
        ("column", Json::Int(m.column as i64)),
        ("operator", Json::str(m.operator.clone())),
        ("original", Json::str(m.original.clone())),
        ("mutated", Json::str(m.mutated.clone())),
        ("status", Json::str(status)),
        ("hint", hint),
        ("rule", Json::str("PROG-TST-01")),
    ])
}

pub fn summary(statuses: &[&str]) -> Json {
    let c = counts(statuses);
    let (detected, killable) = score(&c);
    let n = |v: u64| Json::Int(v as i64);
    Json::obj([
        ("kind", Json::str("mutation-summary")),
        ("mutants", n(statuses.len() as u64)),
        ("killed", n(c[0])),
        ("survived", n(c[1])),
        ("no_coverage", n(c[2])),
        ("timeout", n(c[3])),
        ("stillborn", n(c[4])),
        ("score", Json::str(percent(detected, killable))),
        ("rule", Json::str("PROG-TST-01")),
    ])
}

fn describe(r: &Json) -> String {
    let s = |k: &str| r.get(k).and_then(Json::as_str).unwrap_or_default().to_string();
    if s("operator") == "statement-removal" {
        format!("removed `{}`", s("original"))
    } else {
        format!("`{}` -> `{}`", s("original"), s("mutated"))
    }
}

/// The report a person reads: the totals, each survivor with its hint, and the lines no test runs.
pub fn text(records: &[Json], total: &Json) -> String {
    let n = |k: &str| total.get(k).and_then(Json::as_i64).unwrap_or(0);
    let mut parts = vec![format!("{} mutants", n("mutants")), format!("{} killed", n("killed")), format!("{} survived", n("survived"))];
    for (key, label) in [("no_coverage", "no coverage"), ("timeout", "timed out"), ("stillborn", "stillborn")] {
        if n(key) != 0 {
            parts.push(format!("{} {label}", n(key)));
        }
    }
    let mut lines = vec![format!("{} ({}%)", parts.join(", "), total.get("score").and_then(Json::as_str).unwrap_or_default())];
    let at = |r: &Json| format!("{}:{}", r.get("file").and_then(Json::as_str).unwrap_or_default(), r.get("line").and_then(Json::as_i64).unwrap_or(0));
    let status = |r: &Json| r.get("status").and_then(Json::as_str).unwrap_or_default().to_string();
    let survivors: Vec<&Json> = records.iter().filter(|r| status(r) == "survived").collect();
    let width = survivors.iter().map(|r| at(r).chars().count()).max().unwrap_or(0) + 2;
    for r in &survivors {
        lines.push(format!("survived: {:<width$}{}", at(r), describe(r)));
        if let Some(h) = r.get("hint").and_then(Json::as_str) {
            lines.push(format!("{}{h}", " ".repeat("survived: ".len())));
        }
    }
    let mut uncovered: Vec<String> = Vec::new();
    for r in records.iter().filter(|r| status(r) == "no-coverage") {
        if !uncovered.contains(&at(r)) {
            uncovered.push(at(r));
        }
    }
    if !uncovered.is_empty() {
        lines.push(format!("no coverage: {}", uncovered.join(", ")));
    }
    lines.join("\n")
}

/// The mutation options taken out of `args`: ((enabled, minimum, limit), the rest). Either value option turns
/// mutation testing on, as `--coverage-min` turns coverage on.
#[allow(clippy::type_complexity)]
pub fn options(args: &[String]) -> Result<((bool, Option<(u128, u128)>, Option<usize>), Vec<String>), String> {
    let (mut enabled, mut minimum, mut limit, mut rest) = (false, None, None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mutants" => enabled = true,
            "--mutants-min" | "--mutants-limit" => {
                let v = it.next().ok_or_else(|| format!("{a} requires a value"))?;
                if a == "--mutants-min" {
                    minimum = Some(parse_min(v)?);
                } else {
                    if v.is_empty() || v.len() > 9 || !v.chars().all(|c| c.is_ascii_digit()) || v.parse::<usize>().unwrap() == 0 {
                        return Err("invalid --mutants-limit: use a whole number from 1".into());
                    }
                    limit = Some(v.parse::<usize>().unwrap());
                }
                enabled = true;
            }
            _ => rest.push(a.clone()),
        }
    }
    Ok(((enabled, minimum, limit), rest))
}

pub fn wanted(args: &[String]) -> bool {
    args.iter().any(|a| matches!(a.as_str(), "--mutants" | "--mutants-min" | "--mutants-limit"))
}

/// Test options that make no sense on every mutant: coverage is measured once, before the mutants run.
pub const REFUSED: [&str; 9] = ["--coverage", "--coverage-min", "--coverage-out", "--fuzz", "--replay", "--corpus", "--budget", "--update-snapshots", "--no-check"];

/// The steps the unmutated run took, from its standard error (`fortis-test-steps: N`, X-870); 0 when absent.
pub fn steps_taken(stderr: &str) -> u64 {
    stderr.lines().rev().find_map(|l| l.trim_start_matches("record: ").strip_prefix("fortis-test-steps: ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// The wall-clock limit of one mutant's test run, in milliseconds, from the unmutated run's: twenty times as long,
/// plus two minutes. The step allowance ends a mutant that never finishes on every runner alike (X-870, X-879), so
/// this is only a backstop for a run the steps cannot bound; at three times plus two seconds, a loaded machine turned
/// verdicts into timeouts (D-1069).
pub fn mutant_millis(base_millis: u64) -> u64 {
    base_millis.saturating_mul(MUTANT_TIME_FACTOR).saturating_add(MUTANT_TIME_MARGIN_MS)
}

/// A mutant's whole test run may take twice the steps of the unmutated run, plus 10,000 (X-870).
pub fn mutant_steps(base: u64) -> u64 {
    base.saturating_mul(2).saturating_add(MUTANT_STEP_MARGIN)
}

/// The largest region the budget does not count that the unmutated run took, from its standard error
/// (`fortis-test-region: R`, X-879); 0 when absent.
pub fn region_taken(stderr: &str) -> u64 {
    stderr.lines().rev().find_map(|l| l.trim_start_matches("record: ").strip_prefix("fortis-test-region: ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// A mutant's ceiling for each region the budget does not count: twice the unmutated run's largest, plus 10,000, at
/// most the case limit (X-879). A mutant that never ends inside an implicit `equals` or an ended case's cleanups
/// runs out of it quickly, on every runner alike, and is killed by the count, never by the clock.
pub fn mutant_ceiling(region: u64) -> u64 {
    mutant_steps(region).min(fortis_runtime::testing::CASE_STEPS)
}

/// The steps a mutant's run may take beyond twice the unmutated run's (X-870).
pub const MUTANT_STEP_MARGIN: u64 = 10_000;
/// A mutant's wall-clock backstop: this many times the unmutated run, plus the margin (D-1069).
pub const MUTANT_TIME_FACTOR: u64 = 20;
pub const MUTANT_TIME_MARGIN_MS: u64 = 120_000;
/// Options that take a value, forwarded with it to every run.
pub const VALUED: [&str; 13] = ["--test", "--case", "--seed", "--cases", "--shrink-budget", "--lint-level", "--lint", "--api-baseline", "--budget", "--corpus", "--replay", "--coverage-min", "--coverage-out"];
