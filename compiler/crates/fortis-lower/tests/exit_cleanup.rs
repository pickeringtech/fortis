//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, _expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let program = fixture::build(source);
    if let Some(Json::Obj(wrappers)) = input.get("wrapper_returns") {
        for (name, expected) in wrappers {
            let wrapper = program.functions.iter().find(|f| f.name.contains(&format!("intrinsic {name}@"))).unwrap();
            let expected = expected.as_arr().unwrap();
            assert_eq!(wrapper.ret.show(), expected[0].as_str().unwrap());
            assert_eq!(wrapper.has("async"), expected[1].as_bool().unwrap());
            assert!(!wrapper.has("try"), "the adapter forwards the existing outcome");
        }
    }
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    assert!(lowered.main_rs.contains("#![forbid(unsafe_code)]"));

}

fortis_testkit::case_tests!("runtime/exit_cleanup.json", check; expression_body, early_and_final_return, constructor_and_optional, dropped_by_caller_statement,
    unwind_constructor_field, unwind_call_argument, unwind_tuple_item, unwind_nested_arguments, unwind_lent_and_moved_arguments,
    unwind_variant_and_record, fresh_values_taken_apart, unwind_temporary_after_operand, unwind_operand_after_temporary,
    unwind_lent_temporary, unwind_same_level_temporary, handler_return_destroys_operand, handler_continue_destroys_temporary,
    bound_and_closure_operands, expression_body_temporary, method_expression_body_temporary, lambda_expression_body_temporary);

/// D-916: an exit from a later operand destroys the operands already evaluated first, newest first and traced,
/// before the open blocks' locals; Rust no longer drops them by itself after those locals.
mod in_flight_operands {
    use super::fixture;

    fn lower(source: &str) -> String {
        let p = fixture::build(source);
        fortis_lower::lower(&p, &fortis_lower::Options {
            runtime: "../fortis-native".into(), crate_name: "d916".into(),
            file: "d916.ft".into(), decl_files: vec![], tests: false,
        }).unwrap().main_rs
    }

    const HEAD: &str = "import fortis.host { Console }\nexport error Bad {\n code: \"demo.bad\"\n}\nclass Resource { label: String\n console: Shared[Console]\n cleanup(editable self) { self.console.print(\"cleanup ${self.label}\") } }\nclass Pair { r: Resource\n n: Int }\ntry func risky() Int { fail Bad() }\nfunc take(r: owned Resource, n: Int) Int => n\nfunc both(r: Resource, s: owned Resource, n: Int) Int => n\n";

    fn function<'a>(code: &'a str, name: &str) -> &'a str {
        let start = code.find(&format!("pub fn {name}")).unwrap_or_else(|| panic!("{name} in {code}"));
        let end = code[start..].find("\n}\n").map_or(code.len(), |e| start + e);
        &code[start..end]
    }

    #[test]
    fn a_moved_operand_is_destroyed_before_the_locals() {
        let code = lower(&format!("{HEAD}try func build(c: Shared[Console]) Int {{\n let kept = Resource(label: \"kept\", console: c.retain())\n let moved = Resource(label: \"moved\", console: c.retain())\n return both(alias kept, move moved, risky() or fail)\n}}\nrecovers func main(out: Console) {{\n let console = Shared.create(move out)\n let n = build(console.retain()) or recover 0\n}}\n"));
        let body = function(&code, "build");
        let operand = body.find("drop(__inflight").unwrap_or_else(|| panic!("{body}"));
        let local = body.find("drop(kept)").unwrap_or_else(|| panic!("{body}"));
        assert!(operand < local, "{body}");
        assert!(body[..operand].rfind("rt::trace::event(\"drop Resource\")").is_some(), "{body}");
    }

    #[test]
    fn constructor_and_nested_arguments_are_destroyed_newest_first() {
        let code = lower(&format!("{HEAD}try func build(c: Shared[Console]) Int {{\n let p = Pair(r: Resource(label: \"ctor\", console: c.retain()), n: risky() or fail)\n return take(Resource(label: \"outer\", console: c.retain()), take(Resource(label: \"inner\", console: c.retain()), risky() or fail))\n}}\nrecovers func main(out: Console) {{\n let console = Shared.create(move out)\n let n = build(console.retain()) or recover 0\n}}\n"));
        let body = function(&code, "build");
        assert_eq!(body.matches("drop(__inflight").count(), 3, "{body}");
        // in the nested exit, the inner argument (bound last) is destroyed before the outer one
        let nested = body.rfind("rt::outcome_err").unwrap();
        let drops: Vec<usize> = body[nested..].match_indices("drop(__inflight").map(|(i, _)| i).collect();
        let ids: Vec<u32> = drops.iter().map(|i| body[nested + i + 15..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap()).collect();
        assert!(ids.len() >= 2 && ids[0] > ids[1], "{ids:?} {body}");
    }

    const MAIN: &str = "recovers func main(out: Console) {\n let console = Shared.create(move out)\n let n = build(console.retain()) or recover 0\n}\n";

    /// D-918, D-920: the statement's record is one creation order. A temporary made inside the operand that leaves is
    /// destroyed first (its slot taken, traced), then the operand bound before it, then the block's locals; Rust no
    /// longer drops the slot by itself after the locals.
    #[test]
    fn a_later_temporary_is_destroyed_before_an_earlier_operand_and_the_locals() {
        let code = lower(&format!("{HEAD}func two(r: Resource, n: Int) Int => n\ntry func build(c: Shared[Console]) Int {{\n let local = Resource(label: \"local\", console: c.retain())\n let k = take(Resource(label: \"own\", console: c.retain()), two(Resource(label: \"tmp\", console: c.retain()), risky() or fail))\n return k\n}}\n{MAIN}"));
        let body = function(&code, "build");
        let exit = &body[body.find("rt::outcome_err").unwrap_or_else(|| panic!("{body}"))..];
        let slot = exit.find(".take() {").unwrap_or_else(|| panic!("{exit}"));
        let operand = exit.find("drop(__inflight").unwrap_or_else(|| panic!("{exit}"));
        let local = exit.find("drop(local)").unwrap_or_else(|| panic!("{exit}"));
        assert!(slot < operand && operand < local, "{exit}");
        assert!(exit[..slot].matches("drop Resource").count() == 0 && exit[slot..operand].contains("drop Resource"), "{exit}");
    }

    /// D-920: a temporary lent to a call whose other operand leaves is destroyed, traced, before the locals.
    #[test]
    fn a_lent_temporary_is_destroyed_before_the_locals() {
        let code = lower(&format!("{HEAD}func two(r: Resource, n: Int) Int => n\ntry func build(c: Shared[Console]) Int {{\n let local = Resource(label: \"local\", console: c.retain())\n let k = two(Resource(label: \"tmp\", console: c.retain()), risky() or fail)\n return k\n}}\n{MAIN}"));
        let body = function(&code, "build");
        let exit = &body[body.find("rt::outcome_err").unwrap_or_else(|| panic!("{body}"))..];
        let slot = exit.find(".take() {").unwrap_or_else(|| panic!("{exit}"));
        let local = exit.find("drop(local)").unwrap_or_else(|| panic!("{exit}"));
        assert!(slot < local, "{exit}");
    }

    /// D-919: a `return` in a `catch` handler leaves the statement: the operand bound before it is destroyed first.
    #[test]
    fn a_return_in_a_handler_destroys_the_operand_first() {
        let code = lower(&format!("{HEAD}try func build(c: Shared[Console]) Int {{\n let local = Resource(label: \"local\", console: c.retain())\n return take(Resource(label: \"arg\", console: c.retain()), risky() catch e {{\n  report e\n  return 6\n }})\n}}\n{MAIN}"));
        let body = function(&code, "build");
        let operand = body.find("drop(__inflight").unwrap_or_else(|| panic!("{body}"));
        let local = body.find("drop(local)").unwrap_or_else(|| panic!("{body}"));
        assert!(operand < local, "{body}");
    }

    /// D-919: a call through an interface bound, a `dynamic` value or a closure binds its operands as a direct call does.
    #[test]
    fn bound_dynamic_and_closure_calls_bind_their_operands() {
        let code = lower(&format!("{HEAD}interface Sink {{\n func put(self, r: owned Resource, n: Int) Int\n}}\nclass Bin implements Sink {{\n k: Int\n func put(self, r: owned Resource, n: Int) Int => n\n}}\ntry func viaBound[S](s: S, c: Shared[Console]) Int where S implements Sink {{\n let local = Resource(label: \"local\", console: c.retain())\n return s.put(Resource(label: \"b\", console: c.retain()), risky() or fail)\n}}\ntry func viaDynamic(s: dynamic Sink, c: Shared[Console]) Int {{\n let local = Resource(label: \"local\", console: c.retain())\n return s.put(Resource(label: \"d\", console: c.retain()), risky() or fail)\n}}\ntry func build(c: Shared[Console]) Int {{\n let local = Resource(label: \"local\", console: c.retain())\n let f = fn(r: owned Resource, n: Int) Int => n\n return f(Resource(label: \"c\", console: c.retain()), risky() or fail)\n}}\nrecovers func main(out: Console) {{\n let console = Shared.create(move out)\n let a = viaBound(Bin(k: 1), console.retain()) or recover 0\n let b = viaDynamic(Bin(k: 2), console.retain()) or recover 0\n let n = build(console.retain()) or recover 0\n}}\n"));
        for name in ["viaBound", "viaDynamic", "build"] {
            let body = function(&code, name);
            let operand = body.find("drop(__inflight").unwrap_or_else(|| panic!("{name}: {body}"));
            let local = body.find("drop(local)").unwrap_or_else(|| panic!("{name}: {body}"));
            assert!(operand < local, "{name}: {body}");
        }
    }
}
