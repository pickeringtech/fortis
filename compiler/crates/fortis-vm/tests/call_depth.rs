//! LR 10.8 (D-1918, D-1976; X-1285, X-1299): every backend counts a task's live activations alike, `main`'s included,
//! and the 2,001st is the stack_exhaustion defect, whatever the shape of the code. The VM counts them: exactly that many
//! run, and one more is the defect; a weave's parts run inside the activation they wrap; and each thread's stack is
//! sized for the program's deepest nesting, so a call nested deep in blocks reaches the bound too (it once aborted the
//! VM's 1 GiB stack). conformance/programs/exec_call_depth_*.ft run the same chains on all three backends.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn chains(depth: usize) -> String {
    format!(
        "class Walker {{\n  step: Int\n\n  func walk(self, n: Int) Int {{\n    if n == 0 {{\n      return 0\n    }}\n    return Int.wrappingAdd(self.walk(Int.wrappingSub(n, self.step)), 1)\n  }}\n}}\n\nfunc turns(n: Int) Int {{\n  if n == 0 {{\n    return 0\n  }}\n  let next = fn(m: Int) Int => turns(m)\n  return Int.wrappingAdd(next(Int.wrappingSub(n, 1)), 1)\n}}\n\nfunc main() {{\n  let w = Walker(step: 1)\n  log.info(\"deep\", w: w.walk({depth}), t: turns({half}))\n}}\n",
        half = (depth + 1) / 2
    )
}

#[test]
fn the_minimum_is_the_vm_s_count() {
    assert_eq!(fortis_vm::machine::MAX_DEPTH, 2000);
}

#[test]
fn two_thousand_live_activations_run() {
    // `main` and 1,999 activations of a method; then `main`, 1,000 of a function and 999 of a closure, taking turns
    let out = fortis_vm::run_main(&fixture::build(&chains(1998)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 0, "{}", out.text);
}

#[test]
fn one_more_is_the_defect() {
    let out = fortis_vm::run_main(&fixture::build(&chains(1999)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 3, "{}", out.text);
    assert!(out.text.ends_with("defect:stack_exhaustion"), "{}", out.text);
}

fn blocks(levels: usize, depth: usize) -> String {
    format!(
        "func descend(n: Int) Int {{\n  if n == 0 {{\n    return 0\n  }}\n{}  return descend(Int.wrappingSub(n, 1))\n{}  return 0\n}}\n\nfunc main() {{\n  log.info(\"deep\", d: descend({depth}))\n}}\n",
        "  if true {\n".repeat(levels),
        "  }\n".repeat(levels)
    )
}

#[test]
fn a_call_nested_deep_in_blocks_reaches_the_bound() {
    // 96 nested blocks around the recursive call: 1,999 activations below `main` run, one more is the defect
    let out = fortis_vm::run_main(&fixture::build(&blocks(96, 1998)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 0, "{}", out.text);
    let out = fortis_vm::run_main(&fixture::build(&blocks(96, 1999)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 3, "{}", out.text);
    assert!(out.text.ends_with("defect:stack_exhaustion"), "{}", out.text);
}

#[test]
fn a_thread_s_stack_grows_with_the_program_s_nesting() {
    let shallow = fortis_vm::stack_for(&fixture::build(&blocks(1, 1)));
    let deep = fortis_vm::stack_for(&fixture::build(&blocks(96, 1)));
    assert!(deep > shallow, "{deep} <= {shallow}");
    // each nested block adds a statement and a block: room for 2,000 activations of each level
    assert!(deep - shallow >= 2000 * 95 * 2 * (12 << 10), "{deep} - {shallow}");
}

fn woven(depth: usize) -> String {
    format!("aspect counted() {{\n  before {{\n    discard 0\n  }}\n}}\n\n@counted\nfunc down(n: Int) Int {{\n  if n == 0 {{\n    return 0\n  }}\n  return Int.wrappingAdd(down(Int.wrappingSub(n, 1)), 1)\n}}\n\nfunc main() {{\n  log.info(\"deep\", d: down({depth}))\n}}\n")
}

#[test]
fn a_weave_s_parts_are_not_activations() {
    // the woven function is one activation, as on the interpreter: its hook and its woven body are not counted
    let out = fortis_vm::run_main(&fixture::build(&woven(1998)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 0, "{}", out.text);
    let out = fortis_vm::run_main(&fixture::build(&woven(1999)), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 3, "{}", out.text);
}

#[test]
fn an_async_call_at_the_bound_only_makes_its_future() {
    // `main` and 1,999 activations of `dive`: the last makes a future and launches it, whose task has its own 2,000
    let source = "async func dive(n: Int, levels: Int) Int {\n  if n == 0 {\n    if levels == 0 {\n      return 0\n    }\n    scope tasks {\n      let t = tasks.launch(dive(1999, Int.wrappingSub(levels, 1)))\n      let r = await t\n      return Int.wrappingAdd(r, 1)\n    }\n  }\n  let d = await dive(Int.wrappingSub(n, 1), levels)\n  return d\n}\n\nasync func main() {\n  log.info(\"deep\", d: await dive(1998, 1))\n}\n";
    let out = fortis_vm::run_main(&fixture::build(source), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 0, "{}", out.text);
    let out = fortis_vm::run_main(&fixture::build(&source.replace("dive(1999,", "dive(2000,")), "depth.ft", &[], &Default::default());
    assert_eq!(out.exit_code, 3, "{}", out.text);
}
