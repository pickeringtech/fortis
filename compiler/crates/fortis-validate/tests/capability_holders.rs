//! C1.capability (11.6; D-397, D-2970): I/O through the capability field of a value the function builds from an
//! authority it received (a class, a list of them, a tuple, a record, an outer class, a `match` binding, an `if` or a
//! `match` expression, a method that stores it, a lambda, a `dynamic` method, an awaited future) is I/O through that
//! authority; the same value built from an authority the function did not receive is still refused, even beside a
//! parameter that holds no authority (a string), and part by part (the outside review's follow-up).
use fortis_mir::LocalKind;

fn capability(program: &fortis_mir::Program) -> Vec<String> {
    fortis_validate::validate(program).into_iter().filter(|v| v.check == "C1.capability").map(|v| v.function).collect()
}

fn built(source: &str) -> fortis_mir::Program {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let lib = fortis_mir::build::LibIndex::load(&root);
    fortis_mir::build_source(source, "holders.ft", &lib).unwrap_or_else(|_| panic!("does not build: {source}"))
}

/// The program with the named parameter of a function conjured (a local no parameter supplies) instead of received.
fn conjured(program: &fortis_mir::Program, function: &str, param: &str) -> fortis_mir::Program {
    let mut p = program.clone();
    let f = p.functions.iter_mut().find(|f| f.label == format!("function {function}")).unwrap_or_else(|| panic!("no {function}"));
    let local = f.params.iter().find(|q| q.name == param).unwrap_or_else(|| panic!("no {param}")).local as usize;
    f.locals[local].kind = LocalKind::Let;
    p
}

fn on_a_big_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(test).unwrap().join().unwrap();
}

#[test]
fn a_value_built_from_a_received_authority_holds_it() {
    on_a_big_stack(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for (fixture, functions) in [
            ("exec_capability_field_of_constructed.ft", &["viaLocal", "viaList", "viaPush", "viaTuple", "viaRecord", "viaNested", "viaMatch",
                "viaIf", "viaMatchExpression", "viaMethod", "viaClosure", "viaDynamic"][..]),
            ("exec_capability_field_of_awaited.ft", &["viaAwait"][..]),
        ] {
            let program = built(&std::fs::read_to_string(root.join("conformance/programs").join(fixture)).unwrap());
            assert_eq!(capability(&program), Vec::<String>::new(), "{fixture}");
            // each function's authority conjured instead of received: every one of them is refused again
            for name in functions {
                assert_eq!(capability(&conjured(&program, name, "out")).len(), 1, "{fixture} {name}");
            }
        }
    });
}

#[test]
fn a_recovered_or_caught_value_holds_what_it_was_built_from() {
    on_a_big_stack(|| {
        let program = built("import fortis.host { Console }\nclass Holder {\n  label: String\n  out: Shared[Console]\n}\nerror Bad {\n  code: \"probe.bad\"\n}\ntry func risky(out: Shared[Console], broken: Bool) Holder {\n  if broken {\n    fail Bad()\n  }\n  return Holder(label: \"try\", out: out.retain())\n}\nrecovers func viaOrRecover(out: Shared[Console]) {\n  let h = risky(out, true) or recover Holder(label: \"recovered\", out: out.retain())\n  h.out.print(\"via or recover ${h.label}\")\n}\nfunc viaCatch(out: Shared[Console]) {\n  let h = risky(out, true) catch e {\n    report e\n    recover Holder(label: \"caught\", out: out.retain())\n  }\n  h.out.print(\"via catch ${h.label}\")\n}\nrecovers func main(console: Console) {\n  let out = Shared.create(move console)\n  viaOrRecover(out)\n  viaCatch(out)\n}\n");
        assert_eq!(capability(&program), Vec::<String>::new());
    });
}

#[test]
fn a_parameter_that_holds_no_authority_supplies_none() {
    on_a_big_stack(|| {
        // `label: String` beside the conjured authority: the class built from both holds the authority only where the
        // conjured value is, which no parameter supplied (the outside review's follow-up: `FakeHolder(label: copy
        // label, f: File())` passed C1.capability when every parameter counted)
        let program = built("import fortis.host { Console }\nclass Holder {\n  label: String\n  out: Shared[Console]\n}\nfunc viaLabel(out: Shared[Console], label: String) {\n  let h = Holder(label: copy label, out: out.retain())\n  h.out.print(\"via ${h.label}\")\n}\nfunc main(console: Console) {\n  let out = Shared.create(move console)\n  viaLabel(out, \"x\")\n}\n");
        assert_eq!(capability(&program), Vec::<String>::new());
        assert_eq!(capability(&conjured(&program, "viaLabel", "out")), vec!["main::function viaLabel".to_string()]);
        // part by part: a class built from a received authority and a conjured one holds only the first; I/O through the
        // second is refused
        let program = built("import fortis.host { Console }\nclass Pair {\n  a: Shared[Console]\n  b: Shared[Console]\n}\nfunc viaPair(out: Shared[Console], other: Shared[Console]) {\n  let p = Pair(a: out.retain(), b: other.retain())\n  p.a.print(\"a\")\n  p.b.print(\"b\")\n}\nfunc main(console: Console) {\n  let out = Shared.create(move console)\n  viaPair(out, out)\n}\n");
        assert_eq!(capability(&program), Vec::<String>::new());
        let violations: Vec<(String, u32)> = fortis_validate::validate(&conjured(&program, "viaPair", "other")).into_iter()
            .filter(|v| v.check == "C1.capability").map(|v| (v.function, v.line)).collect();
        assert_eq!(violations, vec![("main::function viaPair".to_string(), 9)]);
    });
}
