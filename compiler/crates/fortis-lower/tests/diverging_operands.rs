//! D-1919 (LR 10.1; a variant of D-1761): `fail` as an operand (a library call's argument, an error's payload, a
//! String method's argument, a constructor's, a variant's, a method's, a function value's) leaves the function before
//! the call is made. The call is lowered as its operands before that one, evaluated in order, then that one, typed as
//! the call's own value, so no `!` operand meets a generic or unsized parameter (`print(&T)`, `Show::show(&T)`, `&str`),
//! which did not build. Rust text only; conformance/programs/exec_fail_expression_positions.ft runs it on all three.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "diverging".into(),
        file: "diverging.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

const SOURCE: &str = "import fortis.host { Console }\n\nerror Bad {\n  code: \"run.bad\"\n  payload { n: Int }\n}\n\nclass Box {\n  n: Int\n\n  func plus(self, k: Int) Int => Int.wrappingAdd(self.n, k)\n}\n\nenum Shape {\n  Square(side: Int)\n  Point\n}\n\nfunc pair(a: Int, b: Int) Int => Int.wrappingAdd(a, b)\n\nfunc noted(console: Console, n: Int) Int {\n  console.print(\"first\")\n  return n\n}\n\ntry func library(console: Console) Int {\n  console.print(fail Bad(n: 13))\n  return 0\n}\n\ntry func payload() Int {\n  fail Bad(n: fail Bad(n: 14))\n}\n\ntry func text() Int {\n  let s = \"abc\"\n  if s.contains(fail Bad(n: 15)) {\n    return 1\n  }\n  return 0\n}\n\ntry func construct() Int {\n  let b = Box(n: fail Bad(n: 17))\n  return b.n\n}\n\ntry func variant() Int {\n  let v = Shape.Square(side: fail Bad(n: 18))\n  return match v {\n    Square(side: s) => s\n    Point => 0\n  }\n}\n\ntry func method() Int {\n  let b = Box(n: 1)\n  return b.plus(fail Bad(n: 19))\n}\n\ntry func value() Int {\n  let g = fn(x: Int) Int => Int.wrappingAdd(x, 1)\n  return g(fail Bad(n: 20))\n}\n\ntry func ordered(console: Console) Int {\n  return pair(noted(console, 1), fail Bad(n: 22))\n}\n\nfunc main() {\n}\n";

/// The text of the generated function `name`, up to the next function.
fn function<'a>(rs: &'a str, name: &str) -> &'a str {
    let start = rs.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name} in {rs}"));
    let rest = &rs[start..];
    let end = rest[3..].find("\nfn ").or_else(|| rest[3..].find("\npub fn ")).map(|e| e + 3).unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn no_diverging_operand_reaches_a_call() {
    let rs = lowered(SOURCE);
    for shape in ["(&return Err", "show(&return Err", "into_dyn(return Err", "(&({ let _ = return Err"] {
        assert!(!rs.contains(shape), "`{shape}` in\n{rs}");
    }
}

#[test]
fn each_position_diverges_with_the_value_of_its_call() {
    let rs = lowered(SOURCE);
    for (name, n) in [("library", 13), ("payload", 14), ("text", 15), ("construct", 17), ("variant", 18), ("method", 19), ("value", 20)] {
        let body = function(&rs, name);
        // the failure is the diverging operand (`let _ = return Err(..)`, or a block that ends the activation's
        // locals first and returns), and the block is typed as the call's value
        let at = body.find(&format!("into_dyn({n}i64)")).unwrap_or_else(|| panic!("{name}: no failure {n} in\n{body}"));
        let operand = body[..at].rfind("let _ = ").unwrap_or_else(|| panic!("{name}: the failure is not an operand\n{body}"));
        assert!(body[operand..].contains("return Err("), "{name}: the operand does not leave the function\n{body}");
        assert!(body[at..].contains("let __never: "), "{name}: not typed as the call's value\n{body}");
    }
}

#[test]
fn the_operands_before_it_are_evaluated_first() {
    let rs = lowered(SOURCE);
    let body = function(&rs, "ordered");
    let earlier = body.find("let __operand0 = &(").unwrap_or_else(|| panic!("no earlier operand in\n{body}"));
    let diverges = body.find("let _ = return Err(").unwrap_or_else(|| panic!("no divergence in\n{body}"));
    assert!(earlier < diverges, "{body}");
    assert!(body[earlier..diverges].contains("noted("), "{body}");
}
