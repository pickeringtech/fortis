//! D-2284: what a parser reads grows with the source and not twofold with each level of nesting (LR 3.2 P3: where
//! alternatives overlap they are tried in order). tests/python/parsing/test_nesting_cost.py reads the same table.
use fortis_syntax::{lex, Parser};
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let part = |key: &str| input.get(key).unwrap().as_str().unwrap();
    let source = |depth: usize| format!("{}{}{}{}{}", part("before"), part("open").repeat(depth), part("inside"), part("close").repeat(depth), part("after"));
    // the choices a parse makes: at most three for each level, where reading a level again for each alternative made 2^12
    if expect == &Json::Bool(true) {
        let toks = lex(&source(12)).unwrap();
        let (_, fallbacks, ordered) = Parser::new(&toks).parse("module").unwrap();
        assert_eq!(fallbacks, 0);
        assert!(ordered <= 3 * 12 + 2, "{ordered} choices for 12 levels");
    }
    // and near the nesting quota (LR 3.1), on a thread with the stack the compiler gives itself
    let deep = source(if part("open").matches(['(', '[', '{']).count() > 1 { 80 } else { 240 });
    let parses = std::thread::Builder::new().stack_size(256 << 20).spawn(move || {
        let toks = lex(&deep).unwrap();
        Parser::new(&toks).parse("module").is_ok()
    }).unwrap().join().unwrap();
    assert_eq!(Json::Bool(parses), *expect);
}
fortis_testkit::case_tests!("parser/nesting.json", check;
    type_arguments,
    type_arguments_second,
    type_arguments_optional,
    type_arguments_refined,
    type_parentheses,
    type_tuple_first,
    type_tuple_last,
    type_record,
    return_record,
    conversion_type_arguments,
    constructor_type_arguments,
    tuple_first,
    tuple_single,
    if_statement_or_fail,
    for_header_lambda,
    for_header_move,
    aspect_argument,
    labelled_body_after_or_fail,
    type_not_closed,
    tuple_not_closed,
    type_wrong_inside,
);
