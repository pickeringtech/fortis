//! D-2302, D-2303 (LR 6.8, 7.9): a value with an explicit destruction moved out of an optional a null test narrowed, and
//! a local given another value after a move. Rust text only, no compilation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str) -> String {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "narrowed".into(),
        file: "narrowed.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let source = format!("class Token {{\n  n: Int\n  cleanup(editable self) {{\n    discard self.n\n  }}\n  func read(self) Int => self.n\n}}\nfunc make() Token? => Token(n: 1)\nfunc eat(t: owned Token) Int => t.read()\n{source}");
    fortis_lower::lower(&fixture::build(&source), &options).unwrap_or_else(|_| panic!("failed to lower {source}")).main_rs
}

#[test]
fn a_value_moved_on_one_path_is_taken_through_both_options() {
    let rs = lowered("func one(flag: Bool) Int {\n  let last = make()\n  if last != null {\n    if flag {\n      return eat(move last)\n    }\n    return last.read()\n  }\n  return 0\n}\n");
    assert!(rs.contains("eat(last.take().unwrap().unwrap())"), "{rs}");
    assert!(rs.contains("(last.as_ref().unwrap().as_ref().unwrap())"), "{rs}");
    // the drop on the other path is announced for the value the optional holds
    assert!(rs.contains("if __held.is_some() { rt::trace::event(\"drop Token\"); }") && rs.contains("matches!(last, Some(Some(_)))"), "{rs}");
    let rs = lowered("func bound() Int {\n  let last = make()\n  if last != null {\n    let c = move last\n    return c.read()\n  }\n  return 0\n}\n");
    assert!(rs.contains(" = last.take().unwrap().unwrap();"), "{rs}");
}

#[test]
fn a_value_moved_on_a_straight_line_is_not_destroyed_again() {
    let rs = lowered("func early() Int {\n  let last = make()\n  if last == null {\n    return 0\n  }\n  return eat(move last)\n}\n");
    let after = &rs[rs.find("eat(last.unwrap())").unwrap_or_else(|| panic!("{rs}"))..];
    assert!(!after[..after.find("\n}\n").unwrap()].contains("last.is_some()"), "{rs}");
    // given another value later, it holds one again, and the exit destroys it
    let rs = lowered("func again() Int {\n  let mut last = make()\n  if last == null {\n    return 0\n  }\n  let n = eat(move last)\n  last = make()\n  return n\n}\n");
    let after = &rs[rs.rfind("last = ").unwrap()..];
    assert!(after[..after.find("\n}\n").unwrap()].contains("last.is_some()") || after.contains("last.take()"), "{rs}");
}

#[test]
fn a_local_given_another_value_after_a_move_is_destroyed_in_its_turn() {
    // D-2303: on a straight line it is an ordinary local again
    let rs = lowered("func again() Int {\n  let z = Token(n: 9)\n  let mut t = Token(n: 1)\n  let n = eat(move t)\n  t = Token(n: 2)\n  return Int.wrappingAdd(n, z.read())\n}\n");
    let exit = &rs[rs.find("pub fn again").unwrap()..];
    let exit = &exit[..exit.find("\n}\n").unwrap()];
    assert!(exit.rfind("drop(t);").unwrap_or_else(|| panic!("{exit}")) < exit.rfind("drop(z);").unwrap(), "{exit}");
    // in a branch it may hold a value or not, so it is an `Option`
    let branch = "func branch(flag: Bool) Int {\n  let z = Token(n: 9)\n  let mut t = Token(n: 1)\n  let n = eat(move t)\n  if flag {\n    t = Token(n: 2)\n  }\n  return Int.wrappingAdd(n, z.read())\n}\n";
    let rs = lowered(branch);
    assert!(rs.contains("let mut t = Some(") && rs.contains("eat(t.take().unwrap())"), "{rs}");
    // one never moved keeps its own type
    let rs = lowered(&branch.replace("eat(move t)", "t.read()"));
    assert!(!rs.contains("let mut t = Some("), "{rs}");
}
