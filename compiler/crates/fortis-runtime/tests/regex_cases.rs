//! The regex engine against the shared tables (LR 16.2; X-1405): `tests/cases/regex/patterns.json` (each pattern's
//! refusal or its groups and size) and `matches.json` (each operation's result), which interpreter/patterns.py passes
//! too.
use fortis_diag::Json;
use fortis_runtime::regex::{self, Item};

const KEYWORDS: &[&str] = &[
    "func", "fn", "let", "mut", "const", "type", "alias", "class", "trivial", "enum", "error", "interface", "mixin",
    "implement", "implements", "with", "derive", "requires", "forbids", "excludes", "contract", "aspect", "needs",
    "before", "after", "on", "metadata", "lifetime", "from", "where", "export", "import", "as", "pure", "noalloc",
    "async", "try", "recovers", "editable", "owned", "dynamic", "linear", "trusted", "once", "copy", "move", "if",
    "else", "while", "for", "in", "loop", "break", "continue", "return", "fail", "give", "recover", "match", "when",
    "otherwise", "is", "or", "catch", "discard", "defer", "await", "scope", "true", "false", "null", "present",
    "success", "failure", "self", "Self", "capture", "record", "report", "observation", "required", "version",
    "encoding", "test", "cases", "property", "forall", "fuzz", "bench", "expect", "application", "context", "model",
    "component", "view", "explore", "inject", "provide", "action", "resource", "embed",
];

fn strings(j: &Json) -> Vec<String> {
    j.as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn ints(j: &Json) -> Vec<i64> {
    j.as_arr().unwrap().iter().map(|v| v.as_i64().unwrap()).collect()
}

fn items(segments: &[String]) -> Vec<Item> {
    let mut out = vec![];
    for (k, seg) in segments.iter().enumerate() {
        out.extend(seg.chars().map(Item::Char));
        if k + 1 < segments.len() {
            out.push(Item::Hole(k));
        }
    }
    out
}

#[test]
fn shared_pattern_cases() {
    let cases = fortis_testkit::read_cases("regex/patterns.json");
    assert!(cases.len() > 100);
    for case in cases {
        let segments = strings(case.input.get("segments").unwrap());
        let expect = &case.expect;
        match regex::check(&items(&segments), KEYWORDS) {
            Ok(a) => {
                assert!(matches!(expect.get("code"), Some(Json::Null)), "{}: accepted, expected {:?}", case.name, expect.get("code"));
                assert_eq!(a.flags, expect.get("flags").unwrap().as_str().unwrap(), "{}", case.name);
                assert_eq!(a.size as i64, expect.get("size").unwrap().as_i64().unwrap(), "{}", case.name);
                let groups = expect.get("groups").unwrap().as_arr().unwrap();
                assert_eq!(a.groups.len(), groups.len(), "{}", case.name);
                for (g, want) in a.groups.iter().zip(groups) {
                    assert_eq!(g.name, want.get("name").unwrap().as_str().unwrap(), "{}", case.name);
                    assert_eq!(Json::Bool(g.optional), want.get("optional").unwrap().clone(), "{}", case.name);
                    let digits = want.get("digits").unwrap().as_i64().map(|d| d as u64);
                    assert_eq!(g.digits, digits, "{}: {}", case.name, g.name);
                }
            }
            Err(e) => {
                assert_eq!(Some(e.code), expect.get("code").and_then(|c| c.as_str()), "{}: {e:?}", case.name);
                assert_eq!(e.offset.map(|o| o as i64), expect.get("offset").unwrap().as_i64(), "{}: {e:?}", case.name);
                assert_eq!(e.construct, expect.get("construct").unwrap().as_str().unwrap(), "{}", case.name);
                assert_eq!(e.message, expect.get("message").unwrap().as_str().unwrap(), "{}", case.name);
            }
        }
    }
}

fn slots(m: Option<Vec<i64>>) -> Json {
    m.map_or(Json::Null, |m| Json::Arr(m.into_iter().map(Json::Int).collect()))
}

#[test]
fn shared_match_cases() {
    let cases = fortis_testkit::read_cases("regex/matches.json");
    assert!(cases.len() > 80);
    for case in cases {
        let input = &case.input;
        let pattern = input.get("pattern").unwrap().as_str().unwrap();
        let holes = strings(input.get("holes").unwrap());
        let text: Vec<char> = input.get("text").unwrap().as_str().unwrap().chars().collect();
        let prog = regex::program(pattern, &holes);
        assert_eq!(prog.names, strings(case.expect.get("names").unwrap()), "{}", case.name);
        match input.get("op").unwrap().as_str().unwrap() {
            "search" => {
                let from = input.get("from").and_then(|f| f.as_i64()).unwrap_or(0) as usize;
                assert_eq!(slots(regex::search(&prog, &text, from, false)), *case.expect.get("slots").unwrap(), "{}", case.name);
            }
            "whole" => assert_eq!(slots(regex::search(&prog, &text, 0, true)), *case.expect.get("slots").unwrap(), "{}", case.name),
            "findAll" => {
                let want: Vec<Vec<i64>> = case.expect.get("matches").unwrap().as_arr().unwrap().iter().map(ints).collect();
                assert_eq!(regex::find_all(&prog, &text), want, "{}", case.name);
            }
            "split" => assert_eq!(regex::split(&prog, &text), strings(case.expect.get("pieces").unwrap()), "{}", case.name),
            "replace" => {
                let new = input.get("new").unwrap().as_str().unwrap();
                assert_eq!(regex::replace(&prog, &text, new), case.expect.get("text").unwrap().as_str().unwrap(), "{}", case.name);
            }
            op => panic!("{}: unknown op {op}", case.name),
        }
    }
}

/// Matching is linear in the text: patterns a backtracking matcher takes exponential time on, on a text 16 times
/// longer, take at most about 16 times as long (a ratio, not a time, so a loaded machine does not fail it).
#[test]
fn linear_time() {
    for pattern in ["(?:a*)*b", "(?:a|a)*b", "(?:a+)+$", "(?:.*a){12}"] {
        let prog = regex::program(pattern, &[]);
        let time = |n: usize| {
            let text: Vec<char> = std::iter::repeat('a').take(n).collect();
            let start = std::time::Instant::now();
            for _ in 0..3 {
                let _ = regex::search(&prog, &text, 0, false);
            }
            start.elapsed().as_secs_f64()
        };
        let small = time(4096).max(1e-4);
        let large = time(65536);
        assert!(large / small < 64.0, "{pattern}: {small}s for 4 KiB, {large}s for 64 KiB");
    }
}
