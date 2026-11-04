//! LR 3.2, 4, 5, 6, 8, 9 and 16: parse isolated grammar rules.
use fortis_syntax::{lex, Parser};
use fortis_testkit::Json;
fn check(input: &Json, expect: &Json) {
    let mut source = input.get("source").unwrap().as_str().unwrap().to_string();
    let mut start = input.get("start").unwrap().as_str().unwrap();
    // Generated follow sets require statement and pattern delimiters.
    if start == "statement" { source = format!("{{ {source}\n}}"); start = "block"; }
    else if start == "pattern" { source = format!("match x {{ {source} => 0 }}"); start = "expr"; }
    let toks = lex(&source).unwrap();
    let result = Parser::new(&toks).parse(start);
    if expect == &Json::Bool(true) {
        let (_, fallbacks, _) = result.unwrap();
        assert_eq!(fallbacks, 0);
    } else {
        let err = result.unwrap_err();
        assert!(!err.expected.is_empty());
        assert!(err.line >= 1);
        let next = lex("x").unwrap();
        Parser::new(&next).parse("expr").unwrap();
    }
}
fortis_testkit::case_tests!("parser/examples_failures.json", check;
    contextual_bindings,
    contextual_call,
    examples_function,
    examples_constant,
    examples_newtype,
    examples_class,
    examples_enum,
    examples_error,
    examples_interface,
    examples_mixin,
    examples_contract,
    examples_aspect,
    examples_observation,
    examples_call,
    examples_scope,
    examples_generic,
    examples_method,
    examples_no_self,
    examples_cases,
    examples_property,
    fails_any,
    fails_named,
    fails_grouped,
    fails_stored,
    fails_annotated,
    fails_conversion,
    implied_conversion,
    implied_conversion_expect,
    fails_total,
    fails_bool,
    fails_non_error,
    fails_unknown,
    fails_twice,
    fails_outside,
    fails_lambda,
    unattached,
    after_test,
    bare_statement,
    setup_declaration,
    twice,
    field,
    fails_constructor
);
