//! Platform 4.2 (v0.3 R5; PLAT-08-04; X-945): the boundary's judgement of a request's head, on the shared table
//! tests/cases/http/heads.json, which tests/python/http_kit/test_boundary.py reads too. A row's `bytes` are its
//! characters, each one byte (all below U+0100), and its `limits` lower the defaults. Two seeded properties: `read`
//! is monotone (a prefix of the bytes is undecided or decided as the whole is), and a host that asks it only when
//! `worth_reading` says so, after each chunk of a random split, reaches the same decision.
use fortis_runtime::boundary::*;
use fortis_testkit::{forall, Json, Rng};

#[test]
fn shared_response_wire() {
    use fortis_runtime::dispatch::Response;
    for row in fortis_testkit::read_cases("http/bodyless.json") {
        if row.input.get("method").unwrap().as_str() != Some("GET") { continue; }
        let status = row.input.get("status").unwrap().as_i64().unwrap() as u16;
        let mut headers = vec![("Content-Type".into(), "application/json".into()), ("Connection".into(), "close".into())];
        if matches!(status, 204 | 304) { headers.push(("cOnTeNt-LeNgTh".into(), "4".into())); }
        let raw = String::from_utf8(wire(&Response { status, headers, body: "\"hi\"".into() })).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let headers = head.split("\r\n").skip(1).map(|line| {
            let (k, v) = line.split_once(": ").unwrap();
            (k.to_ascii_lowercase(), Json::str(v))
        }).collect();
        assert_eq!(Json::obj([("status", Json::Int(status.into())), ("headers", Json::Obj(headers)), ("body", Json::str(body))]), row.expect, "{}", row.name);
    }
    for status in [100, 101, 103, 199] {
        let raw = String::from_utf8(wire(&Response { status, headers: vec![("Content-Length".into(), "4".into())], body: "body".into() })).unwrap();
        assert!(!raw.contains("Content-Length"));
        assert_eq!(raw.split_once("\r\n\r\n").unwrap().1, "");
    }
}

fn bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c as u32).expect("a row's bytes are below U+0100")).collect()
}

fn limits(input: &Json) -> Limits {
    let mut l = Limits::default();
    if let Some(o) = input.get("limits") {
        let n = |k: &str, d: usize| o.get(k).and_then(Json::as_i64).map_or(d, |v| v as usize);
        l = Limits { line: n("line", l.line), fields: n("fields", l.fields), head: n("head", l.head), body: n("body", l.body) };
    }
    l
}

fn pairs(v: &[(String, String)]) -> Json {
    Json::Arr(v.iter().map(|(a, b)| Json::Arr(vec![Json::str(a), Json::str(b)])).collect())
}

fn json(r: &Read) -> Json {
    match r {
        Read::More => Json::obj([("read", Json::str("more"))]),
        Read::Head(h, n) => Json::obj([
            ("read", Json::str("head")),
            ("method", Json::str(&h.method)),
            ("target", Json::str(&h.target)),
            ("http10", Json::Bool(h.http10)),
            ("headers", pairs(&h.headers)),
            ("length", Json::Int(h.length as i64)),
            ("close", Json::Bool(h.close)),
            ("expectContinue", Json::Bool(h.expect_continue)),
            ("taken", Json::Int(*n as i64)),
        ]),
        Read::Refused(r) => Json::obj([
            ("read", Json::str("refused")),
            ("status", Json::Int(r.status as i64)),
            ("code", Json::str(r.code)),
            ("method", Json::str(&r.method)),
            ("target", r.target.as_ref().map_or(Json::Null, Json::str)),
            ("headers", r.headers.as_ref().map_or(Json::Null, |h| pairs(h))),
        ]),
    }
}

fn check(input: &Json, expect: &Json) {
    let (b, l) = (bytes(input.get("bytes").unwrap().as_str().unwrap()), limits(input));
    let got = read(&b, &l);
    let mut want = expect.clone();
    let wire_text = match &mut want {
        Json::Obj(m) => m.remove("wire"),
        _ => None,
    };
    assert_eq!(json(&got), want);
    if let Some(w) = wire_text {
        let Read::Refused(r) = &got else { panic!("a row with `wire` is refused") };
        assert_eq!(String::from_utf8(wire(&answer(r, "rid-1"))).unwrap(), w.as_str().unwrap());
    }
    monotone(&b, &l);
}

/// Every prefix is undecided, or decided as the whole is.
fn monotone(b: &[u8], l: &Limits) {
    let whole = read(b, l);
    for k in 0..b.len() {
        let part = read(&b[..k], l);
        assert!(part == Read::More || part == whole, "the first {k} bytes of {:?} give {part:?}, the whole {whole:?}", String::from_utf8_lossy(b));
    }
}

/// What a host decides when it feeds `b` in the chunks `cuts` makes, asking `read` only when `worth_reading` says so.
fn fed(b: &[u8], cuts: &[usize], l: &Limits) -> Read {
    let mut buf = Vec::new();
    let mut unjudged = 0;
    let mut at = 0;
    for &cut in cuts.iter().chain(std::iter::once(&b.len())) {
        let cut = cut.clamp(at, b.len());
        buf.extend_from_slice(&b[at..cut]);
        unjudged += cut - at;
        at = cut;
        if worth_reading(&buf, unjudged, l) {
            unjudged = 0;
            let r = read(&buf, l);
            if r != Read::More {
                return r;
            }
        }
    }
    Read::More
}

const PIECES: &[&str] = &["GET", "POST", " ", "  ", "/", "/a", "?q=1", "#", "HTTP/1.1", "HTTP/1.0", "\r\n", "\n", "\r", "Host: t", "X-A:", " v ", "Content-Length: 3", "Transfer-Encoding: chunked", "\u{1}", "abcdefgh", "\r\n\r\n", ":", "\t"];

fn random_head(rng: &mut Rng) -> (Vec<u8>, Vec<usize>) {
    let mut text = String::new();
    if rng.between(0, 3) > 0 {
        text.push_str(["GET /a HTTP/1.1\r\n", "POST /b?x=1 HTTP/1.0\r\n", "GET / HTTP/1.1\r\n"][rng.between(0, 2) as usize]);
    }
    for _ in 0..rng.between(0, 24) {
        text.push_str(PIECES[rng.between(0, PIECES.len() as i64 - 1) as usize]);
    }
    if rng.between(0, 1) == 1 {
        text.push_str("\r\n\r\n");
    }
    let b = text.into_bytes();
    let mut cuts: Vec<usize> = (0..rng.between(0, 6)).map(|_| rng.between(0, b.len() as i64) as usize).collect();
    cuts.sort();
    (b, cuts)
}

const SMALL: Limits = Limits { line: 20, fields: 3, head: 60, body: 5 };

#[test]
fn read_is_monotone_on_random_heads() {
    forall(random_head, 400, None, |(b, _)| monotone(b, &SMALL));
}

#[test]
fn a_host_that_reads_when_worth_it_decides_as_the_whole_does() {
    forall(random_head, 400, None, |(b, cuts)| {
        let whole = read(b, &SMALL);
        let fed = fed(b, cuts, &SMALL);
        assert!(fed == whole, "{:?} cut at {cuts:?}: fed {fed:?}, whole {whole:?}", String::from_utf8_lossy(b));
    });
}

#[test]
fn empty_lines_are_counted_in_pairs() {
    assert_eq!(empty_lines(b"\r\n\r\nGET"), 4);
    assert_eq!(empty_lines(b"\r\n\r"), 2);
    assert_eq!(empty_lines(b"\n\r\n"), 0);
}

fortis_testkit::case_tests!("http/heads.json", check;
    a_get_is_read_whole,
    a_post_takes_its_content_length,
    a_head_not_yet_whole_wants_more,
    a_request_line_not_yet_whole_wants_more,
    a_lone_carriage_return_wants_more,
    empty_lines_before_the_request_line_are_ignored,
    http10_closes_after_the_response,
    http10_with_keep_alive_stays_open,
    connection_close_is_a_token_in_any_case,
    expect_continue_is_noted,
    pipelined_requests_are_read_one_head_at_a_time,
    the_absolute_form_names_its_path_and_query,
    the_absolute_form_without_a_path_is_the_root,
    an_absolute_form_host_with_an_underscore_is_refused,
    an_absolute_form_port_of_six_digits_is_refused,
    the_asterisk_form_is_refused,
    the_authority_form_is_refused,
    a_fragment_in_the_target_is_refused,
    a_path_may_hold_braces_quotes_and_bars,
    a_path_may_not_hold_angle_brackets,
    a_query_may_hold_braces_and_backquotes,
    a_query_may_not_hold_a_quote,
    a_target_with_raw_utf8_is_refused,
    a_version_in_lower_case_is_refused,
    http2_in_a_request_line_is_refused,
    two_spaces_in_the_request_line_are_refused,
    a_method_that_is_not_a_token_is_refused,
    binary_garbage_is_a_bad_request,
    a_bare_line_feed_ends_no_request_line,
    a_bare_line_feed_ends_no_field,
    a_bare_carriage_return_in_a_field_is_refused,
    a_folded_field_is_refused,
    a_space_before_the_colon_is_refused,
    a_field_without_a_colon_is_refused,
    a_field_without_a_name_is_refused,
    a_value_loses_its_surrounding_spaces_and_tabs,
    a_value_with_a_control_character_is_refused,
    a_value_with_a_byte_beyond_ascii_is_refused,
    transfer_encoding_needs_a_length_instead,
    transfer_encoding_with_a_length_is_still_refused,
    two_content_lengths_are_refused,
    a_content_length_list_is_refused,
    a_signed_content_length_is_refused,
    an_empty_content_length_is_refused,
    a_content_length_of_zeros_is_zero,
    leading_zeros_do_not_count_against_the_body,
    a_body_past_the_limit_is_too_large,
    a_content_length_of_many_digits_is_too_large,
    a_request_line_at_the_limit_is_read,
    a_request_line_past_the_limit_is_414,
    a_request_line_past_the_limit_is_414_before_it_ends,
    a_field_line_past_the_limit_is_431,
    a_field_line_past_the_limit_is_431_before_it_ends,
    fields_at_the_limit_are_read,
    a_field_past_the_limit_is_431,
    the_count_is_judged_before_the_syntax,
    a_head_at_the_limit_is_read,
    a_head_past_the_limit_is_431,
    a_head_past_the_limit_is_431_before_it_ends,
    an_earlier_bad_line_is_judged_before_a_later_limit
);
