//! R1: resolve the prelude family, preserve grouping and never rewrite a same-spelled user function.
fn format(source: &str) -> String {
    let result = fortis_fmt::format_migrating(source, "unit.ft").unwrap().0;
    assert_eq!(fortis_fmt::format_migrating(&result, "unit.ft").unwrap().0, result);
    result
}
#[test]
fn decimal_family_uses_checked_operators() {
    for (method, op) in [("add", "+"), ("sub", "-"), ("mul", "*"), ("div", "/"), ("rem", "%")] {
        let source = format!("try func f(a: Decimal, b: Decimal) Decimal => Decimal.{method}(a, b) or fail\n");
        assert!(format(&source).contains(&format!("a {op} b or fail")));
    }
}
#[test]
fn nested_calls_keep_grouping() {
    let result = format("try func f(a: Decimal, b: Decimal, c: Decimal) Decimal => Decimal.mul(Decimal.add(a, b) or fail, c) or fail\n");
    assert!(result.contains("(a + b) * c or fail"), "{result}");
    let result = format("try func f(a: Decimal, b: Decimal, c: Decimal) Decimal => Decimal.sub(a, Decimal.sub(b, c) or fail) or fail\n");
    assert!(result.contains("a - (b - c) or fail"), "{result}");
}
#[test]
fn user_decimal_and_labelled_calls_keep_their_identity_and_order() {
    let source = "class Decimal { try func add(a: Int, b: Int) Int => a }\ntry func f() Int => Decimal.add(1, 2) or fail\n";
    assert!(format(source).contains("Decimal.add(1, 2)"));
    let result = format("try func f(a: Decimal, b: Decimal) Decimal => Decimal.sub(b: b, a: a) or fail\n");
    assert!(result.contains("Decimal.sub("), "{result}");
}
