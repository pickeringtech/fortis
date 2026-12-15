//! fortis-syntax: the lexer and the parser generated from reference/grammar/fortis.ebnf by the DEL-02 generator's
//! Rust backend (`conformance/tools/gen_parser.py --rust`), with the same decisions as the Python parser it emits.

pub mod generated;
pub mod grammar;
pub mod lexer;
pub mod blocks;
pub mod characters;
pub mod iflets;
pub mod limits;
pub mod lists;
pub mod runtime;
pub mod tree;
pub mod check;
pub mod error_codes;
pub mod escapes;
pub mod view;

pub use lexer::{lex, Kind, LexError, Token};
pub use runtime::{ParseError, Parser};
pub use tree::{Child, Node, Parsed};

#[derive(Debug)]
pub enum SyntaxError {
    Lex(LexError),
    Parse(ParseError),
    /// a source quota is exceeded (PROG-SEC-01)
    Limit(limits::Exceeded),
}

impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyntaxError::Lex(e) => write!(f, "{e}"),
            SyntaxError::Parse(e) => write!(f, "does not parse at {}:{}", e.line, e.col),
            SyntaxError::Limit(e) => write!(f, "E-LIM-002: {e}"),
        }
    }
}

/// Lex and parse a whole module, its list literals read as the calls they mean (`lists`).
pub fn parse_module(src: &str) -> Result<Parsed, SyntaxError> {
    parse_from(src, "module")
}

/// `parse_written_from`, its list literals read as the `List.of(...)` calls they mean (LR 6.2, X-1379): the tree that
/// every check and backend reads.
pub fn parse_from(src: &str, start: &str) -> Result<Parsed, SyntaxError> {
    parse_written_from(src, start).map(|p| lists::read(p, start))
}

/// Lex and parse a whole module as written: a list literal stays a `listLit` node (the view's tree, and `fortisc parse`'s).
pub fn parse_written(src: &str) -> Result<Parsed, SyntaxError> {
    parse_written_from(src, "module")
}

/// Lex and parse from the rule `start`, the text as written.
pub fn parse_written_from(src: &str, start: &str) -> Result<Parsed, SyntaxError> {
    limits::source(src).map_err(SyntaxError::Limit)?;
    let toks = lex(src).map_err(SyntaxError::Lex)?;
    limits::tokens(&toks).map_err(SyntaxError::Limit)?;
    let root = Parser::new(&toks).parse(start).map_err(SyntaxError::Parse)?.0;
    Ok(Parsed { toks, root })
}

/// Why a module does not parse (D-1767): the parser's message and place, and the records a lone file's judgement gives
/// for the same text (`check::judge_module`: `E-SYN-001` with its correction, `E-SYN-000` with its expected and found
/// tokens, `E-SYN-002`, `E-LIM-002`), their file left empty until the package names the module
/// (`check::name_records`).
#[derive(Clone, Debug)]
pub struct ModuleError {
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub records: Vec<fortis_diag::Record>,
    /// the codes the module's errors declare, as far as its text can be read (10.3; X-1364)
    pub codes: std::collections::BTreeSet<String>,
    /// the error the module does not parse for want of a code, and the code suggested for it until the package, whose
    /// other errors' codes are taken, names the module (`error_codes::suggest_again`)
    pub unnamed: Option<(String, String)>,
}

/// Lex and parse a module, its list literals read as calls (`lists`); a syntax error is located where the reference recogniser locates it (its furthest
/// position), with the reference's message shape, and carries the file judgement's records for the text.
pub fn parse_module_located(src: &str) -> Result<Parsed, ModuleError> {
    let refused = |message: String, line: usize, col: usize| ModuleError { message, line, col, records: check::judge_module("", src).records, codes: Default::default(), unnamed: None };
    limits::source(src).map_err(|e| refused(format!("E-LIM-002: {e}"), e.line, e.col))?;
    let toks = lex(src).map_err(|e| refused(e.to_string(), e.line, e.col))?;
    limits::tokens(&toks).map_err(|e| refused(format!("E-LIM-002: {e}"), e.line, e.col))?;
    match Parser::new(&toks).parse("module") {
        Ok((root, _, _)) => Ok(lists::read(Parsed { toks, root }, "module")),
        Err(pe) => {
            let (idx, expected): (usize, Vec<String>) = match grammar::Recogniser::new(&toks).recognise("module") {
                Err(f) => (f.token, f.expected.into_iter().collect()),
                Ok(()) => (pe.token, pe.expected.clone()),
            };
            let t = &toks[idx];
            // the error without its code is found where the records' `E-SYN-000` is: past every keyword used as a name,
            // with those keywords read as names (D-2975), as conformance/tools/run.py's `unexpected_record` finds it (D-3058)
            let (_, after, read) = check::keyword_collisions(&toks, (idx, expected.iter().cloned().collect()), "module");
            let (at, scan) = match &after {
                Some((i, _)) => (*i, &read[..]),
                None => (idx, &toks[..]),
            };
            let exp: Vec<String> = expected.into_iter().take(12).collect();
            let codes = error_codes::declared(scan);
            let unnamed = error_codes::without_code(scan, at).map(|name| (name.clone(), error_codes::suggested(&error_codes::file_module(""), &name, &codes)));
            let refused = refused(format!("unexpected {} {} at {}:{}; expected one of: {}", t.kind.as_str(), characters::quote(&t.text), t.line, t.col, exp.join(", ")), t.line, t.col);
            Err(ModuleError { codes, unnamed, ..refused })
        }
    }
}
