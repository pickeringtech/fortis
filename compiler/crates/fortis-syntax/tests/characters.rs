//! X-1298: the one table of what a line, a blank and a character are, for every file the toolchain reads, and the one
//! rendering of a character in a message (tests/cases/syntax/characters.json, shared with the reference's
//! tests/python/syntax/test_characters.py).
use fortis_syntax::characters;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let text = input.get("text").unwrap().as_str().unwrap();
    let got = match input.get("op").unwrap().as_str().unwrap() {
        "lines" => Json::strs(characters::lines(text).into_iter().map(str::to_string).collect::<Vec<_>>()),
        "trim" => Json::str(characters::trim(text)),
        "first_refused" => characters::first_refused(text).map_or(Json::Null, |(l, c, ch)| Json::Arr(vec![Json::Int(l as i64), Json::Int(c as i64), Json::str(&characters::render(ch))])),
        "quote" => Json::str(&characters::quote(text)),
        "visible" => Json::str(&characters::visible(text)),
        "decode" => {
            let bytes: Vec<u8> = input.get("bytes").unwrap().as_arr().unwrap().iter().map(|b| b.as_i64().unwrap() as u8).collect();
            Json::str(&characters::decode(bytes).map(|_| "ok".to_string()).unwrap_or_else(|why| why))
        }
        "lex" => {
            let e = fortis_syntax::lex(text).unwrap_err();
            Json::Arr(vec![Json::str(&e.message), Json::str(&e.found)])
        }
        op => panic!("unknown op {op}"),
    };
    assert_eq!(&got, expect);
}

fortis_testkit::case_tests!("syntax/characters.json", check;
    lines_split_at_line_feed, lines_crlf_is_one_line_end, lines_final_line_feed_ends_no_line, lines_empty_text_has_none,
    lines_blank_lines_kept, lines_lone_cr_is_a_character, lines_cr_at_end_without_line_feed_kept,
    lines_separator_is_no_line_end, lines_cr_before_cr_lf,
    trim_spaces_and_tabs, trim_unicode_blanks, trim_keeps_separator_controls, trim_keeps_zero_width_space,
    refused_unit_separator, refused_on_its_line, refused_tab_allowed, refused_crlf_allowed, refused_lone_cr,
    refused_next_line, refused_line_separator, refused_paragraph_separator, refused_delete, refused_nul, refused_escape,
    refused_not_nbsp, refused_not_bidi_override, refused_first_of_several,
    quote_printable_ascii, quote_quote_and_backslash, quote_named_escapes, quote_c0_and_c1, quote_blanks_other_than_space,
    quote_invisible_format, quote_separators, quote_visible_unicode_kept, quote_combining_mark_kept,
    // every format character and default-ignorable code point (D-2035)
    quote_unicode_tags, quote_every_format_character, quote_default_ignorables, quote_visible_neighbours_kept,
    visible_escapes_what_cannot_be_seen, visible_keeps_what_can_be_seen,
    decode_utf8, decode_bad_first_byte, decode_bad_byte_on_line_two, decode_column_counts_characters,
    decode_truncated_sequence,
    lex_unit_separator, lex_quote_character, lex_nul, lex_nbsp, lex_bom_inside, lex_euro, lex_backslash, lex_semicolon,
    lex_line_separator, lex_language_tag
);
