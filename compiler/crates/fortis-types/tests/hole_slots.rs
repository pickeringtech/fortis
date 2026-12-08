//! D-32: the parse of an interpolation hole is owned by its string token, so it lives exactly as long as the module
//! that holds the token. Before the fix, `hole_tree_at` kept every hole's parse in a thread-local cache of leaked
//! trees, so each check of a long-running process (the development session, the language daemon) grew it without
//! bound. These tests pin the slot: a lexed string token has one per hole, and the parse is made into it once.

use fortis_syntax::lexer::{lex, Kind};
use fortis_types::typer::expr::{hole_sources, hole_tree_at};

fn string_token(src: &str) -> fortis_syntax::lexer::Token {
    lex(src).expect("lexes").into_iter().find(|t| t.kind == Kind::Str && !t.interps.is_empty()).expect("a string token with holes")
}

#[test]
fn a_lexed_string_token_has_one_slot_per_hole() {
    let tk = string_token("let s = \"a ${x + 1} b ${y}\"\n");
    assert_eq!(tk.interps.len(), 2);
    assert_eq!(tk.holes.0.len(), 2);
    assert!(tk.holes.0.iter().all(|slot| slot.get().is_none()), "no hole is parsed before it is used");
}

#[test]
fn a_hole_parse_is_held_in_its_tokens_slot() {
    let tk = string_token("let s = \"a ${x + 1} b ${y}\"\n");
    let sources = hole_sources(&tk);
    let first = hole_tree_at(&tk, 0, &sources[0]).expect("the hole parses") as *const _;
    let held = tk.holes.0[0].get().and_then(|p| p.as_deref()).expect("the parse is in the token's own slot") as *const _;
    assert_eq!(first, held, "the parse is the token's, not a process-wide cache's");
    assert!(tk.holes.0[1].get().is_none(), "the other hole is not parsed until it is used");
    let again = hole_tree_at(&tk, 0, &sources[0]).expect("the hole parses") as *const _;
    assert_eq!(first, again, "a second use reads the same slot");
}
