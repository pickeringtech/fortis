//! LR 10.8 natively (X-1299; D-1976, D-1977): every activation counts towards its task's 2,000, so every function,
//! method, closure, cleanup and test body that is an activation enters `rt::stack` (an async one with the guard that
//! belongs to its task), and a weave's parts do not; a call from one member of a cycle of async calls to another boxes
//! the future it makes (Rust refuses a future that holds itself, E0733), and a call into the cycle does not; the
//! program runs on a thread whose stack the build sizes for 2,000 activations of its largest recurring frame.
//! Rust text only; conformance/programs/exec_call_depth_*.ft run the same programs on all three backends.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lowered(source: &str, tests: bool) -> String {
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "depth".into(), file: "depth.ft".into(), decl_files: vec![], tests };
    fortis_lower::lower(&fixture::build(source), &options).unwrap_or_else(|e| panic!("failed to lower {source}: {e:?}")).main_rs
}

/// The text of the generated function `name`, up to the next function.
fn function<'a>(rs: &'a str, name: &str) -> &'a str {
    let start = rs.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name} in {rs}"));
    let rest = &rs[start..];
    let end = rest[3..].find("\n// fortis:").map(|e| e + 3).unwrap_or(rest.len());
    &rest[..end]
}

const SHAPES: &str = "import fortis.host { Console }\n\naspect counted() {\n  before {\n    discard 0\n  }\n}\n\nfunc leaf(n: Int) Int => Int.wrappingAdd(n, 1)\n\n@counted\nfunc woven(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  return Int.wrappingAdd(woven(Int.wrappingSub(n, 1)), 1)\n}\n\nasync func deepTask(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  let d = await deepTask(Int.wrappingSub(n, 1))\n  return Int.wrappingAdd(d, 1)\n}\n\nasync func even(n: Int) Bool {\n  if n == 0 {\n    return true\n  }\n  return await odd(Int.wrappingSub(n, 1))\n}\n\nasync func odd(n: Int) Bool {\n  if n == 0 {\n    return false\n  }\n  return await even(Int.wrappingSub(n, 1))\n}\n\nasync func main(console: Console) {\n  let f = fn(k: Int) Int => leaf(k)\n  console.print(\"${f(1)} ${woven(3)}\")\n  let a = await deepTask(5)\n  let e = await even(4)\n  console.print(\"${a} ${e}\")\n}\n";

#[test]
fn every_activation_enters_and_a_non_recursive_one_too() {
    let rs = lowered(SHAPES, false);
    // a function that never recurses counts: a chain's other activations are part of its 2,000
    assert!(function(&rs, "leaf").contains("rt::stack::enter();"), "{rs}");
    assert!(function(&rs, "fortis_main").contains("rt::stack::enter_async();"), "{rs}");
    // a closure's call is an activation of its own
    assert!(rs.contains("-> i64 {\n            let __depth = rt::stack::enter();") || rs.matches("rt::stack::enter();").count() >= 3, "{rs}");
}

#[test]
fn an_async_activation_s_guard_belongs_to_its_task() {
    let rs = lowered(SHAPES, false);
    for name in ["deepTask", "even", "odd"] {
        let f = function(&rs, name);
        assert!(f.contains("rt::stack::enter_async();"), "{f}");
        assert!(!f.contains("rt::stack::enter();"), "{f}");
    }
}

#[test]
fn a_weave_s_parts_are_not_activations() {
    // the woven function enters once; its hook and its woven body run inside that activation (LR 11.8)
    let rs = lowered(SHAPES, false);
    let guards = rs.matches("let __depth = rt::stack::").count();
    let functions = rs.matches("\n// fortis: ").count();
    let weave_parts = rs.matches("#body line ").count() + rs.matches("// fortis: main::aspect ").count() + rs.matches("#handlers line ").count();
    assert!(weave_parts >= 2, "{rs}");
    // every function but the weave's parts enters, and each closure does too
    assert!(guards >= functions - weave_parts, "{guards} guards, {functions} functions, {weave_parts} weave parts\n{rs}");
    for part in rs.split("\n// fortis: ").filter(|p| p.contains("#body line ") || p.starts_with("main::aspect ")) {
        let head = part.lines().take(3).collect::<Vec<_>>().join("\n");
        assert!(!head.contains("rt::stack::"), "{head}");
    }
}

#[test]
fn a_call_within_a_cycle_of_async_calls_boxes_its_future() {
    let rs = lowered(SHAPES, false);
    assert!(function(&rs, "deepTask").contains("::std::boxed::Box::pin(deepTask("), "{rs}");
    assert!(function(&rs, "even").contains("::std::boxed::Box::pin(odd("), "{rs}");
    assert!(function(&rs, "odd").contains("::std::boxed::Box::pin(even("), "{rs}");
    // a call into the cycle from outside it is not boxed
    let main = function(&rs, "fortis_main");
    assert!(main.contains("deepTask(5") && !main.contains("Box::pin(deepTask("), "{main}");
}

#[test]
fn a_noalloc_caller_cannot_hide_the_box() {
    let source = "noalloc async func spin(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  return await spin(Int.wrappingSub(n, 1))\n}\n\nasync func main() {\n  discard await spin(3)\n}\n";
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "depth".into(), file: "depth.ft".into(), decl_files: vec![], tests: false };
    match fortis_lower::lower(&fixture::build(source), &options) {
        Ok(l) => panic!("lowered:\n{}", l.main_rs),
        Err(errors) => assert!(errors.iter().any(|e| e.function.ends_with("spin") && e.message.contains("noalloc") && e.message.contains("boxing")), "{errors:?}"),
    }
}

#[test]
fn the_program_runs_on_a_thread_sized_for_its_frames() {
    let rs = lowered(SHAPES, false);
    let main = &rs[rs.rfind("fn main() {").unwrap()..];
    assert!(main.contains("rt::stack::run("), "{main}");
    let tests = lowered("func deep(n: Int) Int => n\n\nexamples {\n  test \"t\" {\n    expect deep(1) == 1\n  }\n}\n", true);
    assert!(tests[tests.rfind("fn main() {").unwrap()..].contains("rt::stack::run("), "{tests}");
    assert!(tests.contains("rt::stack::enter();"), "a test body is an activation: {tests}");
}

fn stack_of(source: &str) -> usize {
    let rs = lowered(source, false);
    let at = rs.rfind("rt::stack::run(").unwrap() + "rt::stack::run(".len();
    rs[at..].split(',').next().unwrap().trim().parse().unwrap()
}

#[test]
fn a_larger_recurring_frame_gets_a_larger_stack() {
    let frame = |k: usize| {
        let lets: String = (0..k).map(|i| format!("  let a{i} = \"{i}:${{n}}\"\n")).collect();
        let joined: String = (0..k).map(|i| format!("${{a{i}}}")).collect();
        format!("func deep(n: Int) Int {{\n  if n <= 0 {{\n    return 0\n  }}\n{lets}  let r = deep(Int.wrappingSub(n, 1))\n  let s = \"{joined}\"\n  if s.byteCount() == 0 {{\n    return 0\n  }}\n  return Int.wrappingAdd(r, 1)\n}}\n\nfunc main() {{\n  discard deep(3)\n}}\n")
    };
    let small = stack_of(&frame(1));
    // every program gets room for 2,000 activations of at least 256 KiB
    assert!(small >= 2000 * (256 << 10), "{small}");
    // a recurring frame of 2,000 strings needs more than that, and gets it
    let big = stack_of(&frame(2000));
    assert!(big > small, "{big} <= {small}");
    // a large function that is no cycle's appears once in a chain of calls, so it adds its frame once
    let once = stack_of(&format!("{}\nfunc wide() Int {{\n{}  return 0\n}}\n", frame(1), (0..2000).map(|i| format!("  let b{i} = \"{i}\"\n")).collect::<String>()));
    assert!(once > small && once < small + (64 << 20), "{once} vs {small}");
}
